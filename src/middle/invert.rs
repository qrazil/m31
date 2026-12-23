//! Post-lowering IR pass: guard a loop with a copy of its test, so a loop
//! that does not run costs no more than its test.
//!
//! The loop passes after this one (src/middle/unswitch.rs,
//! src/middle/promote.rs, src/middle/hoist.rs) put work in a preheader on
//! the edge into the loop: a mutability check per object, a load per field
//! kept in a register, a data pointer and a length. That pays for itself
//! when the loop runs many times and is pure cost when it runs not at all.
//! zlib's `Bits.take` is the case that showed it: called once per bit of
//! every Huffman code, its refill loop mostly runs zero times, and loading
//! four fields ahead of a loop that is then skipped made zlib 2% slower.
//!
//! The rewrite: when the loop's header only computes its test (loads,
//! arithmetic, comparisons, lengths), a new block G evaluates a copy of
//! the header with the entry edge's arguments and branches either into the
//! header or straight to where the header's own exit goes. The entry edge
//! now comes from G's taken branch, so every preheader lands after the
//! test. The header still evaluates its test on the first iteration, which
//! is the same pure computation done twice in a row; the C compiler merges
//! the two. A trap in the copy (an overflowing add in the test) is the trap
//! the header would have raised at once, with nothing in between.
//!
//! When it applies: one back edge, one entry edge, a plain jump; a header
//! whose instructions are all in `pure`, ending in a branch with one side
//! in the loop and one outside; and no value the header defines is read
//! outside the loop (the exit block gains G as a predecessor, so the header
//! no longer dominates it).

use crate::middle::ir::{Block, BlockId, Func, Inst, Module, Term, Value};
use crate::middle::loops::{
    inst_dsts, inst_uses_mut, loop_headers, natural_loop, new_value, predecessors, term_uses_mut,
    Doms,
};
use std::collections::{HashMap, HashSet};

/// Runtime calls that only read a length: safe to evaluate twice.
const PURE_CALLS: &[&str] = &["rt_len", "rt_len_of", "rt_bytes_len"];

pub fn guard_loops(m: &mut Module) {
    for f in &mut m.funcs {
        // One loop per round, then everything is recomputed: the new block
        // can sit inside an enclosing loop.
        while guard_one(f) {}
    }
}

fn pure(i: &Inst) -> bool {
    match i {
        Inst::IConst { .. }
        | Inst::FConst { .. }
        | Inst::BConst { .. }
        | Inst::SConst { .. }
        | Inst::KConst { .. }
        | Inst::Arith { .. }
        | Inst::ICmp { .. }
        | Inst::Not { .. }
        | Inst::BitCount { .. }
        | Inst::Simd { .. }
        | Inst::LoadField { .. }
        | Inst::Site { .. } => true,
        Inst::Call {
            dst: Some(_), func, ..
        } => PURE_CALLS.contains(&func.as_str()),
        _ => false,
    }
}

fn guard_one(f: &mut Func) -> bool {
    let preds = predecessors(f);
    let doms = Doms::new(f);
    for (h, latches) in loop_headers(f, &doms) {
        if latches.len() != 1 || h == f.entry {
            continue;
        }
        let set = natural_loop(&preds, h, latches[0]);
        let outside: Vec<BlockId> = preds[&h]
            .iter()
            .filter(|p| !set.contains(p))
            .copied()
            .collect();
        if outside.len() != 1 {
            continue;
        }
        let p = outside[0];
        let entry_args = match &f.blocks[p.0 as usize].term {
            Term::Jump { to, args } if *to == h => args.clone(),
            _ => continue,
        };
        let hb = &f.blocks[h.0 as usize];
        let (then_in, els_in) = match &hb.term {
            Term::Brif { then, els, .. } => (set.contains(then), set.contains(els)),
            _ => continue,
        };
        if then_in == els_in || !hb.insts.iter().all(pure) {
            continue;
        }
        if header_value_escapes(f, h, &set) {
            continue;
        }
        apply(f, p, h, entry_args, then_in);
        return true;
    }
    false
}

/// Whether a value the header defines is read outside the loop.
fn header_value_escapes(f: &Func, h: BlockId, set: &HashSet<BlockId>) -> bool {
    let hb = &f.blocks[h.0 as usize];
    let mut defined: HashSet<Value> = hb.params.iter().copied().collect();
    for i in &hb.insts {
        defined.extend(inst_dsts(i));
    }
    let mut escapes = false;
    for b in &f.blocks {
        if set.contains(&b.id) {
            continue;
        }
        let mut check = |v: &mut Value| escapes |= defined.contains(v);
        for i in &b.insts {
            inst_uses_mut(&mut i.clone(), &mut check);
        }
        term_uses_mut(&mut b.term.clone(), &mut check);
    }
    escapes
}

fn apply(f: &mut Func, p: BlockId, h: BlockId, entry_args: Vec<Value>, then_in: bool) {
    let hb = f.blocks[h.0 as usize].clone();
    let mut map: HashMap<Value, Value> = hb
        .params
        .iter()
        .copied()
        .zip(entry_args.iter().copied())
        .collect();
    let mut insts = Vec::with_capacity(hb.insts.len());
    for i in &hb.insts {
        let mut c = i.clone();
        inst_uses_mut(&mut c, |v| {
            if let Some(n) = map.get(v) {
                *v = *n;
            }
        });
        for d in inst_dsts(i) {
            let n = new_value(f, f.ty_of(d));
            map.insert(d, n);
        }
        set_dst(&mut c, &map);
        insts.push(c);
    }
    let mut term = hb.term.clone();
    term_uses_mut(&mut term, |v| {
        if let Some(n) = map.get(v) {
            *v = *n;
        }
    });
    // The side that entered the loop enters it at the header now, with the
    // entry edge's arguments.
    if let Term::Brif {
        then,
        then_args,
        els,
        els_args,
        ..
    } = &mut term
    {
        if then_in {
            *then = h;
            *then_args = entry_args;
        } else {
            *els = h;
            *els_args = entry_args;
        }
    }
    let g = BlockId(f.blocks.len() as u32);
    f.blocks.push(Block {
        id: g,
        params: vec![],
        insts,
        term,
    });
    f.blocks[p.0 as usize].term = Term::Jump {
        to: g,
        args: vec![],
    };
}

/// Give a cloned instruction the new destination `map` names for its old one.
fn set_dst(i: &mut Inst, map: &HashMap<Value, Value>) {
    use Inst::*;
    let d = match i {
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
        | LoadField { dst, .. } => dst,
        Call { dst: Some(dst), .. } => dst,
        _ => return,
    };
    if let Some(n) = map.get(d) {
        *d = *n;
    }
}
