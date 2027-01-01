//! Post-lowering IR pass: take the frozen check out of a loop that cannot
//! change what it checks, by running a copy of the loop without it.
//!
//! A store into an object that already exists is preceded by
//! `rt_check_mutable(obj)` (lower/consts.rs), a load of the header and a
//! branch. In a scanner's loop (`p.at = p.at + 1`) it runs every iteration
//! and, once src/middle/promote.rs has taken the field itself out of
//! memory, it is what is left of the field's cost (docs/perf-board.md, "JF2
//! measurements").
//!
//! It cannot simply move before the loop: a loop that exits before its
//! first store must not trap, and one that traps for another reason first
//! must keep that message. But its ANSWER cannot change during a loop that
//! does nothing opaque (src/middle/hoist.rs `is_opaque`): the flags it
//! reads (frozen, held, busy) are set and cleared only by `rt_freeze_enter`,
//! `rt_freeze_leave`, `rt_snapshot` and the runtime's sort and probe
//! helpers, none of which is a `SAFE_CALLS` entry or reachable from a
//! transparent function, and no other thread can reach a mutable object
//! this one holds (docs/concurrency-decision.md: a mutable object crosses
//! only by moving). So the loop is versioned: a dispatch block asks
//! `rt_is_mutable` once for each object the loop checks; when all are, the
//! copy without the checks runs, and otherwise the original, unchanged,
//! traps exactly where it always did.
//!
//! Only a loop whose values are all used inside it qualifies, so the copy
//! needs no merge after it: the lowering carries locals across blocks in
//! block parameters, so this is the usual shape, and a loop that does not
//! have it is left alone.

use crate::middle::hoist::{is_opaque, transparent_funcs};
use crate::middle::ir::{Block, BlockId, Func, Inst, IrTy, Module, Term, Value};
use crate::middle::loops::{
    def_blocks, inst_dsts, inst_uses_mut, loop_headers, natural_loop, new_value, predecessors,
    redirect, term_uses_mut, Doms,
};
use std::collections::{HashMap, HashSet};

pub fn unswitch_frozen_checks(m: &mut Module) {
    let transparent = transparent_funcs(m);
    for f in &mut m.funcs {
        unswitch_in_func(f, &transparent);
    }
}

fn unswitch_in_func(f: &mut Func, transparent: &HashSet<String>) {
    // The original of a versioned loop keeps its header's id; it still has
    // its checks, so it would qualify again.
    let mut done: HashSet<BlockId> = HashSet::new();
    loop {
        let preds = predecessors(f);
        let defs = def_blocks(f);
        let doms = Doms::new(f);
        let mut applied = false;
        for (h, latches) in loop_headers(f, &doms) {
            if latches.len() != 1 || h == f.entry || done.contains(&h) {
                continue;
            }
            let set = natural_loop(&preds, h, latches[0]);
            let Some(objs) = checked_objects(f, &set, &defs, transparent) else {
                continue;
            };
            version(f, h, &set, &preds, &objs);
            done.insert(h);
            applied = true;
            break;
        }
        if !applied {
            return;
        }
    }
}

/// The invariant objects the loop checks, if the loop qualifies.
fn checked_objects(
    f: &Func,
    set: &HashSet<BlockId>,
    defs: &HashMap<Value, BlockId>,
    transparent: &HashSet<String>,
) -> Option<Vec<Value>> {
    let inside = |b: &&Block| set.contains(&b.id);
    if f.blocks
        .iter()
        .filter(inside)
        .any(|b| b.insts.iter().any(|i| is_opaque(i, transparent)))
    {
        return None;
    }
    // A loop that holds a loop this pass already versioned is left alone:
    // versioning it too would copy both copies, and nest by nest the code
    // would double.
    if f.blocks.iter().filter(inside).any(|b| {
        b.insts
            .iter()
            .any(|i| matches!(i, Inst::Call { func, .. } if func == "rt_is_mutable"))
    }) {
        return None;
    }
    let mut objs: Vec<Value> = Vec::new();
    for b in f.blocks.iter().filter(inside) {
        for i in &b.insts {
            if let Inst::Call { func, args, .. } = i {
                if func == "rt_check_mutable"
                    && defs.get(&args[0]).is_none_or(|bl| !set.contains(bl))
                    && !objs.contains(&args[0])
                {
                    objs.push(args[0]);
                }
            }
        }
    }
    if objs.is_empty() {
        return None;
    }
    // No value defined in the loop may be read outside it.
    let mut defined: HashSet<Value> = HashSet::new();
    for b in f.blocks.iter().filter(inside) {
        defined.extend(b.params.iter().copied());
        for i in &b.insts {
            defined.extend(inst_dsts(i));
        }
    }
    for b in f.blocks.iter().filter(|b| !set.contains(&b.id)) {
        let mut leaks = false;
        let mut see = |v: &mut Value| leaks |= defined.contains(v);
        for i in &b.insts {
            inst_uses_mut(&mut i.clone(), &mut see);
        }
        term_uses_mut(&mut b.term.clone(), &mut see);
        if leaks {
            return None;
        }
    }
    Some(objs)
}

fn version(
    f: &mut Func,
    header: BlockId,
    set: &HashSet<BlockId>,
    preds: &HashMap<BlockId, Vec<BlockId>>,
    objs: &[Value],
) {
    let mut ids: Vec<BlockId> = set.iter().copied().collect();
    ids.sort_by_key(|b| b.0);

    // Fresh blocks and values for the copy.
    let mut bmap: HashMap<BlockId, BlockId> = HashMap::new();
    for (k, &b) in ids.iter().enumerate() {
        bmap.insert(b, BlockId((f.blocks.len() + k) as u32));
    }
    let mut vmap: HashMap<Value, Value> = HashMap::new();
    for &b in &ids {
        let blk = f.blocks[b.0 as usize].clone();
        for p in blk.params {
            let t = f.ty_of(p);
            vmap.insert(p, new_value(f, t));
        }
        for i in &blk.insts {
            for d in inst_dsts(i) {
                let t = f.ty_of(d);
                vmap.insert(d, new_value(f, t));
            }
        }
    }
    let map_v = |v: &mut Value| {
        if let Some(n) = vmap.get(v) {
            *v = *n;
        }
    };
    for &b in &ids {
        let src = f.blocks[b.0 as usize].clone();
        let mut insts = Vec::with_capacity(src.insts.len());
        for mut i in src.insts {
            if matches!(&i, Inst::Call { func, args, .. }
                if func == "rt_check_mutable" && objs.contains(&args[0]))
            {
                continue;
            }
            rename_dsts(&mut i, &vmap);
            inst_uses_mut(&mut i, map_v);
            insts.push(i);
        }
        let mut term = src.term;
        term_uses_mut(&mut term, map_v);
        for s in crate::middle::loops::successors(&term) {
            if let Some(&n) = bmap.get(&s) {
                redirect(&mut term, s, n);
            }
        }
        f.blocks.push(Block {
            id: bmap[&b],
            params: src.params.iter().map(|p| vmap[p]).collect(),
            insts,
            term,
        });
    }

    // The dispatch: every checked object mutable -> the copy.
    let tys: Vec<IrTy> = f.blocks[header.0 as usize]
        .params
        .iter()
        .map(|p| f.ty_of(*p))
        .collect();
    let fast = bmap[&header];
    let first = BlockId(f.blocks.len() as u32);
    for (k, &o) in objs.iter().enumerate() {
        let id = BlockId(first.0 + k as u32);
        let params: Vec<Value> = tys.iter().map(|t| new_value(f, *t)).collect();
        let ok = new_value(f, IrTy::I1);
        let next = if k + 1 == objs.len() {
            fast
        } else {
            BlockId(id.0 + 1)
        };
        f.blocks.push(Block {
            id,
            params: params.clone(),
            insts: vec![Inst::Call {
                dst: Some(ok),
                func: "rt_is_mutable".to_string(),
                args: vec![o],
            }],
            term: Term::Brif {
                cond: ok,
                then: next,
                then_args: params.clone(),
                els: header,
                els_args: params,
            },
        });
    }
    if let Some(ext) = preds.get(&header) {
        for &p in ext {
            if !set.contains(&p) {
                redirect(&mut f.blocks[p.0 as usize].term, header, first);
            }
        }
    }
}

fn rename_dsts(i: &mut Inst, vmap: &HashMap<Value, Value>) {
    use Inst::*;
    let m = |v: &mut Value| *v = vmap[v];
    match i {
        IConst { dst, .. }
        | FConst { dst, .. }
        | BConst { dst, .. }
        | SConst { dst, .. }
        | KConst { dst, .. }
        | Arith { dst, .. }
        | ICmp { dst, .. }
        | Not { dst, .. }
        | BitCount { dst, .. }
        | Simd { dst, .. }
        | Alloc { dst, .. }
        | EnumPack { dst, .. }
        | EnumTag { dst, .. }
        | EnumPayload { dst, .. }
        | EnumClone { dst, .. }
        | ToIface { dst, .. }
        | LoadField { dst, .. } => m(dst),
        Call { dst, .. } | CallIface { dst, .. } => {
            if let Some(d) = dst {
                m(d)
            }
        }
        ParseInto { ok, dst, .. } => {
            m(ok);
            m(dst);
        }
        EnumTake { .. }
        | StoreField { .. }
        | Spawn { .. }
        | RcInc { .. }
        | RcDec { .. }
        | StackEnd { .. }
        | Site { .. } => {}
    }
}
