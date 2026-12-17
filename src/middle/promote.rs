//! Post-lowering IR pass: keep a loop-carried field in a register
//! (scalar replacement) -- compiler_opt_audit.md item B.
//!
//! A scanner keeps its position in an object: `while (p.at < n) { ..
//! p.at = p.at + 1; }`. Emitted as written, every iteration loads `p->at`,
//! checks the frozen flag, and stores it back, and the C compiler cannot
//! keep it in a register: the field is an `int64_t` like a `str`'s length
//! and a `List`'s elements, so as far as it can tell the store may be the
//! write that changes any of them, and every load after it is repeated.
//! The audit's probe measured the scan loop at 1.8x faster with the field
//! in a local.
//!
//! This IR is SSA, so the pass can do what the C compiler cannot. A field
//! `obj.f` qualifies for a loop when:
//!
//!   - the loop has one back edge and nothing opaque in it
//!     (src/middle/hoist.rs `is_opaque`: no call into code that could read
//!     or write a field, no refcount decrement that could run a destructor,
//!     no dispatch, no spawn) -- so the only instructions in it that can
//!     read or write any field are its own `LoadField`/`StoreField`;
//!   - `obj` is defined outside the loop, so it is the same object on every
//!     iteration (SSA: one definition, ever);
//!   - every `LoadField`/`StoreField` of that field in the loop names that
//!     same `obj` -- a second name for the field could be the same object,
//!     and this pass does no alias analysis, so it does not try;
//!   - a field the loop stores to holds a scalar (`int`, `float`, `bool`):
//!     a reference stored would need its retain and release moved with it.
//!     A field the loop only reads may hold anything: reading it once
//!     before the loop reads what every iteration would have read, and the
//!     object keeps it alive, since nothing in the loop can store to it.
//!
//! The rewrite is SSA construction for one variable. The field's value at
//! the top of the header and of every loop block with more than one
//! predecessor becomes a block parameter; a block with one predecessor
//! inherits the value its predecessor ended with. A load becomes that
//! value, a store sets it. A preheader loads the field once. If the loop
//! stores to the field, a `dirty` flag travels beside the value, and every
//! edge out of the loop goes through a new block that stores the value back
//! when the flag is set -- only then: a loop that never ran its store must
//! not write, because the object could be frozen (or a read-only static)
//! and its store's frozen check never ran.
//!
//! Trap order is unchanged. Every store's frozen check is its own
//! instruction (`rt_check_mutable`, lower/consts.rs) and stays exactly
//! where it was, so a store to a frozen object traps on the same iteration
//! as before. Between that check and the write-back nothing can observe the
//! field: no instruction in the loop reads it except the loads this pass
//! replaced, and a trap ends the process at once (runtime/rt.c, `rt_trap`:
//! no destructor, no atexit). Another thread cannot see the object either:
//! a mutable object crosses a thread boundary only by moving
//! (docs/concurrency-decision.md).

use crate::middle::hoist::{is_opaque, transparent_funcs};
use crate::middle::ir::{Block, BlockId, Func, Inst, IrTy, Module, Term, Value};
use crate::middle::loops::{
    def_blocks, drop_trivial_params, loop_headers, natural_loop, new_value, predecessors, redirect,
    rename_uses, reverse_postorder, successors, Doms,
};
use std::collections::{HashMap, HashSet};

pub fn promote_loop_fields(m: &mut Module) {
    let transparent = transparent_funcs(m);
    let types: Vec<Vec<IrTy>> = m
        .types
        .iter()
        .map(|t| t.fields.iter().map(|(_, ty)| *ty).collect())
        .collect();
    for f in &mut m.funcs {
        promote_in_func(f, &transparent, &types);
    }
}

fn promote_in_func(f: &mut Func, transparent: &HashSet<String>, types: &[Vec<IrTy>]) {
    // One field of one loop per round, then everything is recomputed: the
    // rewrite adds blocks and parameters, and a preheader can land inside
    // an enclosing loop.
    loop {
        let preds = predecessors(f);
        let defs = def_blocks(f);
        let doms = Doms::new(f);
        let mut applied = false;
        for (h, latches) in loop_headers(f, &doms) {
            if latches.len() != 1 || h == f.entry {
                continue;
            }
            let set = natural_loop(&preds, h, latches[0]);
            if let Some(c) = candidate(f, &set, &defs, transparent, types) {
                rewrite(f, h, &set, &preds, &doms, c);
                applied = true;
                break;
            }
        }
        if !applied {
            return;
        }
    }
}

#[derive(Clone, Copy)]
struct Cand {
    obj: Value,
    tid: u32,
    idx: u32,
    ty: IrTy,
    stored: bool,
}

fn candidate(
    f: &Func,
    set: &HashSet<BlockId>,
    defs: &HashMap<Value, BlockId>,
    transparent: &HashSet<String>,
    types: &[Vec<IrTy>],
) -> Option<Cand> {
    let blocks: Vec<&Block> = f.blocks.iter().filter(|b| set.contains(&b.id)).collect();
    if blocks
        .iter()
        .any(|b| b.insts.iter().any(|i| is_opaque(i, transparent)))
    {
        return None;
    }
    // Every (tid, idx) the loop touches, with the objects it names and
    // whether it stores.
    let mut seen: Vec<((u32, u32), Vec<Value>, bool)> = Vec::new();
    for b in &blocks {
        for i in &b.insts {
            let (obj, tid, idx, st) = match i {
                Inst::LoadField { obj, tid, idx, .. } => (*obj, *tid, *idx, false),
                Inst::StoreField { obj, tid, idx, .. } => (*obj, *tid, *idx, true),
                _ => continue,
            };
            match seen.iter_mut().find(|e| e.0 == (tid, idx)) {
                Some(e) => {
                    if !e.1.contains(&obj) {
                        e.1.push(obj);
                    }
                    e.2 |= st;
                }
                None => seen.push(((tid, idx), vec![obj], st)),
            }
        }
    }
    for ((tid, idx), objs, stored) in seen {
        if objs.len() != 1 {
            continue;
        }
        let obj = objs[0];
        if defs.get(&obj).is_some_and(|bl| set.contains(bl)) {
            continue;
        }
        let ty = types[tid as usize][idx as usize];
        if stored && !matches!(ty, IrTy::I64 | IrTy::F64 | IrTy::I1) {
            continue;
        }
        return Some(Cand {
            obj,
            tid,
            idx,
            ty,
            stored,
        });
    }
    None
}

fn rewrite(
    f: &mut Func,
    header: BlockId,
    set: &HashSet<BlockId>,
    preds: &HashMap<BlockId, Vec<BlockId>>,
    doms: &Doms,
    c: Cand,
) {
    // In-loop predecessors of each loop block.
    let inner_preds = |b: BlockId| -> Vec<BlockId> {
        preds
            .get(&b)
            .map(|ps| ps.iter().copied().filter(|p| set.contains(p)).collect())
            .unwrap_or_default()
    };

    // Which blocks take the value as a parameter: the header, and any block
    // without exactly one in-loop predecessor. Then an order in which every
    // other block comes after its one predecessor: reachable blocks in
    // reverse postorder, then the rest, giving a parameter to any block
    // whose predecessor would otherwise come later (an unreachable cycle).
    let mut takes: HashSet<BlockId> = HashSet::new();
    for &b in set {
        if b == header || inner_preds(b).len() != 1 {
            takes.insert(b);
        }
    }
    let mut order: Vec<BlockId> = reverse_postorder(f)
        .into_iter()
        .filter(|b| set.contains(b))
        .collect();
    let mut rest: Vec<BlockId> = set
        .iter()
        .copied()
        .filter(|b| !doms.reachable(*b))
        .collect();
    rest.sort_by_key(|b| b.0);
    order.extend(rest);
    {
        let mut done: HashSet<BlockId> = HashSet::new();
        for &b in &order {
            if !takes.contains(&b) && !done.contains(&inner_preds(b)[0]) {
                takes.insert(b);
            }
            done.insert(b);
        }
    }

    // The header's original parameter types, for the preheader.
    let header_tys: Vec<IrTy> = f.blocks[header.0 as usize]
        .params
        .iter()
        .map(|p| f.ty_of(*p))
        .collect();

    // New parameters.
    let mut cur_in: HashMap<BlockId, Value> = HashMap::new();
    let mut dirty_in: HashMap<BlockId, Value> = HashMap::new();
    let mut ordered_takes: Vec<BlockId> = takes.iter().copied().collect();
    ordered_takes.sort_by_key(|b| b.0);
    for b in ordered_takes {
        let v = new_value(f, c.ty);
        f.blocks[b.0 as usize].params.push(v);
        cur_in.insert(b, v);
        if c.stored {
            let d = new_value(f, IrTy::I1);
            f.blocks[b.0 as usize].params.push(d);
            dirty_in.insert(b, d);
        }
    }

    // Walk the loop blocks: loads become the current value, stores set it.
    let mut subst: HashMap<Value, Value> = HashMap::new();
    let mut cur_out: HashMap<BlockId, (Value, Option<Value>)> = HashMap::new();
    let mut exits: Vec<(BlockId, usize, Value, Option<Value>)> = Vec::new();
    for &b in &order {
        let (mut cur, mut dirty) = if takes.contains(&b) {
            (cur_in[&b], dirty_in.get(&b).copied())
        } else {
            cur_out[&inner_preds(b)[0]]
        };
        let insts = std::mem::take(&mut f.blocks[b.0 as usize].insts);
        let mut out = Vec::with_capacity(insts.len());
        for i in insts {
            match i {
                Inst::LoadField { dst, obj, tid, idx }
                    if obj == c.obj && tid == c.tid && idx == c.idx =>
                {
                    subst.insert(dst, cur);
                }
                Inst::StoreField { obj, tid, idx, val }
                    if obj == c.obj && tid == c.tid && idx == c.idx =>
                {
                    cur = val;
                    let d = new_value(f, IrTy::I1);
                    out.push(Inst::BConst { dst: d, val: true });
                    dirty = Some(d);
                }
                other => out.push(other),
            }
        }
        f.blocks[b.0 as usize].insts = out;
        cur_out.insert(b, (cur, dirty));

        // Edges: into the loop carry the value; out of it, a write-back.
        let succs = successors(&f.blocks[b.0 as usize].term);
        for (k, s) in succs.into_iter().enumerate() {
            if set.contains(&s) {
                if takes.contains(&s) {
                    let args = edge_args(&mut f.blocks[b.0 as usize].term, k);
                    args.push(cur);
                    if let Some(d) = dirty {
                        args.push(d);
                    }
                }
            } else if c.stored {
                exits.push((b, k, cur, dirty));
            }
        }
    }

    // Write-back on every edge out of the loop, when the loop stored.
    for (b, k, cur, dirty) in exits {
        let target = successors(&f.blocks[b.0 as usize].term)[k];
        let tys: Vec<IrTy> = f.blocks[target.0 as usize]
            .params
            .iter()
            .map(|p| f.ty_of(*p))
            .collect();
        let e_params: Vec<Value> = tys.iter().map(|t| new_value(f, *t)).collect();
        let w_params: Vec<Value> = tys.iter().map(|t| new_value(f, *t)).collect();
        let e_id = BlockId(f.blocks.len() as u32);
        let w_id = BlockId(e_id.0 + 1);
        f.blocks.push(Block {
            id: e_id,
            params: e_params.clone(),
            insts: Vec::new(),
            term: Term::Brif {
                cond: dirty.expect("a storing loop carries its flag"),
                then: w_id,
                then_args: e_params.clone(),
                els: target,
                els_args: e_params,
            },
        });
        f.blocks.push(Block {
            id: w_id,
            params: w_params.clone(),
            insts: vec![Inst::StoreField {
                obj: c.obj,
                tid: c.tid,
                idx: c.idx,
                val: cur,
            }],
            term: Term::Jump {
                to: target,
                args: w_params,
            },
        });
        set_edge_target(&mut f.blocks[b.0 as usize].term, k, e_id);
    }

    // The preheader: the loop's original entries now land here.
    let ph_params: Vec<Value> = header_tys.iter().map(|t| new_value(f, *t)).collect();
    let init = new_value(f, c.ty);
    let mut ph_insts = vec![Inst::LoadField {
        dst: init,
        obj: c.obj,
        tid: c.tid,
        idx: c.idx,
    }];
    let mut args = ph_params.clone();
    args.push(init);
    if c.stored {
        let clean = new_value(f, IrTy::I1);
        ph_insts.push(Inst::BConst {
            dst: clean,
            val: false,
        });
        args.push(clean);
    }
    let ph_id = BlockId(f.blocks.len() as u32);
    f.blocks.push(Block {
        id: ph_id,
        params: ph_params,
        insts: ph_insts,
        term: Term::Jump { to: header, args },
    });
    if let Some(ext) = preds.get(&header) {
        for &p in ext {
            if !set.contains(&p) {
                redirect(&mut f.blocks[p.0 as usize].term, header, ph_id);
            }
        }
    }

    rename_uses(f, &subst);
    let made: HashSet<Value> = cur_in.values().chain(dirty_in.values()).copied().collect();
    drop_trivial_params(f, &made);
}

/// The argument list of the `k`th edge of `t` (0: `to`/`then`, 1: `els`).
fn edge_args(t: &mut Term, k: usize) -> &mut Vec<Value> {
    match (t, k) {
        (Term::Jump { args, .. }, 0) => args,
        (Term::Brif { then_args, .. }, 0) => then_args,
        (Term::Brif { els_args, .. }, 1) => els_args,
        _ => unreachable!("no such edge"),
    }
}

fn set_edge_target(t: &mut Term, k: usize, to: BlockId) {
    match (t, k) {
        (Term::Jump { to: tgt, .. }, 0) => *tgt = to,
        (Term::Brif { then, .. }, 0) => *then = to,
        (Term::Brif { els, .. }, 1) => *els = to,
        _ => unreachable!("no such edge"),
    }
}
