//! Control-flow facts the loop passes share: successors and predecessors,
//! reverse postorder, dominators, back edges and natural loops, where each
//! `Value` is defined, and a visitor over every `Value` an instruction or a
//! terminator reads.
//!
//! A back edge is an edge `b -> h` where `h` dominates `b`. The first loop
//! pass (src/middle/hoist.rs) used to call any edge to a block with a
//! smaller or equal id a back edge, which was right for the lowering's own
//! block order but wrong as soon as a pass appends a preheader: the new
//! block's id is the largest, and its jump to the header looked like a
//! second latch. Dominance does not depend on ids.

use crate::middle::ir::{BlockId, Func, Inst, Term, Value};
use std::collections::{HashMap, HashSet};

pub fn successors(t: &Term) -> Vec<BlockId> {
    match t {
        Term::Jump { to, .. } => vec![*to],
        Term::Brif { then, els, .. } => vec![*then, *els],
        Term::Ret { .. } => vec![],
    }
}

pub fn predecessors(f: &Func) -> HashMap<BlockId, Vec<BlockId>> {
    let mut m: HashMap<BlockId, Vec<BlockId>> = HashMap::new();
    for b in &f.blocks {
        for t in successors(&b.term) {
            m.entry(t).or_default().push(b.id);
        }
    }
    m
}

/// The blocks reachable from the entry, in reverse postorder.
pub fn reverse_postorder(f: &Func) -> Vec<BlockId> {
    let mut seen = HashSet::new();
    let mut post = Vec::new();
    // Iterative DFS: (block, index of the next successor to visit).
    let mut stack: Vec<(BlockId, usize)> = vec![(f.entry, 0)];
    seen.insert(f.entry);
    while let Some(top) = stack.last_mut() {
        let (b, next) = *top;
        let succs = successors(&f.blocks[b.0 as usize].term);
        if next < succs.len() {
            top.1 += 1;
            let s = succs[next];
            if seen.insert(s) {
                stack.push((s, 0));
            }
        } else {
            post.push(b);
            stack.pop();
        }
    }
    post.reverse();
    post
}

/// Immediate dominators of the reachable blocks (Cooper, Harvey and
/// Kennedy's iterative algorithm). The entry maps to itself; an unreachable
/// block has no entry.
pub struct Doms {
    idom: HashMap<BlockId, BlockId>,
}

impl Doms {
    pub fn new(f: &Func) -> Doms {
        let rpo = reverse_postorder(f);
        let order: HashMap<BlockId, usize> = rpo.iter().enumerate().map(|(i, b)| (*b, i)).collect();
        let preds = predecessors(f);
        let mut idom: HashMap<BlockId, BlockId> = HashMap::new();
        idom.insert(f.entry, f.entry);
        let mut changed = true;
        while changed {
            changed = false;
            for &b in rpo.iter().skip(1) {
                let mut new: Option<BlockId> = None;
                for &p in preds.get(&b).map(|v| v.as_slice()).unwrap_or(&[]) {
                    if !idom.contains_key(&p) {
                        continue;
                    }
                    new = Some(match new {
                        None => p,
                        Some(n) => {
                            let (mut a, mut c) = (p, n);
                            while a != c {
                                while order[&a] > order[&c] {
                                    a = idom[&a];
                                }
                                while order[&c] > order[&a] {
                                    c = idom[&c];
                                }
                            }
                            a
                        }
                    });
                }
                if let Some(n) = new {
                    if idom.get(&b) != Some(&n) {
                        idom.insert(b, n);
                        changed = true;
                    }
                }
            }
        }
        Doms { idom }
    }

    /// The immediate dominator of a reachable block other than the entry.
    pub fn idom(&self, b: BlockId) -> Option<BlockId> {
        self.idom.get(&b).copied().filter(|p| *p != b)
    }

    pub fn reachable(&self, b: BlockId) -> bool {
        self.idom.contains_key(&b)
    }

    /// Whether `a` dominates `b`. False when `b` is unreachable.
    pub fn dominates(&self, a: BlockId, b: BlockId) -> bool {
        let mut x = b;
        loop {
            if x == a {
                return true;
            }
            match self.idom.get(&x) {
                Some(&p) if p != x => x = p,
                _ => return false,
            }
        }
    }
}

/// Every loop header with its latches: an edge `b -> h` from a reachable
/// block `b` that `h` dominates. Sorted by header id.
pub fn loop_headers(f: &Func, doms: &Doms) -> Vec<(BlockId, Vec<BlockId>)> {
    let mut headers: HashMap<BlockId, Vec<BlockId>> = HashMap::new();
    for b in &f.blocks {
        if !doms.reachable(b.id) {
            continue;
        }
        for t in successors(&b.term) {
            if doms.dominates(t, b.id) {
                headers.entry(t).or_default().push(b.id);
            }
        }
    }
    let mut v: Vec<(BlockId, Vec<BlockId>)> = headers.into_iter().collect();
    v.sort_by_key(|(h, _)| h.0);
    v
}

/// Every block that can reach `latch` without going through `header` --
/// the standard natural-loop definition for a single back edge
/// `latch -> header` -- plus `header` and `latch` themselves. An
/// unreachable predecessor is included like any other: the passes rewrite
/// every edge into a loop block, reachable or not.
pub fn natural_loop(
    preds: &HashMap<BlockId, Vec<BlockId>>,
    header: BlockId,
    latch: BlockId,
) -> HashSet<BlockId> {
    let mut set = HashSet::new();
    set.insert(header);
    set.insert(latch);
    let mut stack = vec![latch];
    while let Some(n) = stack.pop() {
        if n == header {
            continue;
        }
        if let Some(ps) = preds.get(&n) {
            for &p in ps {
                if set.insert(p) {
                    stack.push(p);
                }
            }
        }
    }
    set
}

/// The block that defines every `Value` in `f`: an instruction's result, or
/// a block parameter. A function parameter lives on the entry block's
/// parameter list, so it falls out of the same map with no special case.
pub fn def_blocks(f: &Func) -> HashMap<Value, BlockId> {
    let mut m = HashMap::new();
    for b in &f.blocks {
        for &p in &b.params {
            m.insert(p, b.id);
        }
        for i in &b.insts {
            for d in inst_dsts(i) {
                m.insert(d, b.id);
            }
        }
    }
    m
}

pub fn inst_dsts(i: &Inst) -> Vec<Value> {
    use Inst::*;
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
        | LoadField { dst, .. } => vec![*dst],
        Call { dst, .. } | CallIface { dst, .. } => dst.iter().copied().collect(),
        ParseInto { ok, dst, .. } => vec![*ok, *dst],
        EnumTake { .. }
        | StoreField { .. }
        | Spawn { .. }
        | RcInc { .. }
        | RcDec { .. }
        | StackEnd { .. }
        | Site { .. } => {
            vec![]
        }
    }
}

/// Every `Value` the instruction reads, mutably.
pub fn inst_uses_mut(i: &mut Inst, mut g: impl FnMut(&mut Value)) {
    use Inst::*;
    match i {
        IConst { .. }
        | FConst { .. }
        | BConst { .. }
        | SConst { .. }
        | KConst { .. }
        | Site { .. } => {}
        Alloc { place, .. } => place.handle_mut().into_iter().for_each(g),
        Arith { lhs, rhs, .. } | ICmp { lhs, rhs, .. } => {
            g(lhs);
            g(rhs);
        }
        Not { src, .. } | BitCount { src, .. } | ToIface { src, .. } | ParseInto { src, .. } => {
            g(src)
        }
        Call { args, .. } | CallIface { args, .. } | Spawn { args, .. } | Simd { args, .. } => {
            args.iter_mut().for_each(g)
        }
        EnumClone { src, place, .. } => {
            g(src);
            place.handle_mut().into_iter().for_each(g);
        }
        EnumPack { args, place, .. } => args.iter_mut().chain(place.handle_mut()).for_each(g),
        EnumTag { obj, .. }
        | EnumPayload { obj, .. }
        | EnumTake { obj, .. }
        | LoadField { obj, .. } => g(obj),
        StoreField { obj, val, .. } => {
            g(obj);
            g(val);
        }
        RcInc { val } | RcDec { val } => g(val),
        StackEnd { vals, .. } => vals.iter_mut().for_each(g),
    }
}

/// Every `Value` the terminator reads, mutably.
pub fn term_uses_mut(t: &mut Term, mut g: impl FnMut(&mut Value)) {
    match t {
        Term::Jump { args, .. } => args.iter_mut().for_each(g),
        Term::Brif {
            cond,
            then_args,
            els_args,
            ..
        } => {
            g(cond);
            then_args.iter_mut().for_each(&mut g);
            els_args.iter_mut().for_each(g);
        }
        Term::Ret { val } => {
            if let Some(v) = val {
                g(v)
            }
        }
    }
}

/// Replace every read of a key of `map` with its value, following chains
/// (`a -> b`, `b -> c` reads `c`).
pub fn rename_uses(f: &mut Func, map: &HashMap<Value, Value>) {
    if map.is_empty() {
        return;
    }
    let resolve = |v: &mut Value| {
        let mut x = *v;
        while let Some(&y) = map.get(&x) {
            x = y;
        }
        *v = x;
    };
    for b in &mut f.blocks {
        for i in &mut b.insts {
            inst_uses_mut(i, resolve);
        }
        term_uses_mut(&mut b.term, resolve);
    }
}

/// Point every edge of `t` that goes to `from` at `to` instead.
pub fn redirect(t: &mut Term, from: BlockId, to: BlockId) {
    match t {
        Term::Jump { to: tgt, .. } if *tgt == from => *tgt = to,
        Term::Brif { then, els, .. } => {
            if *then == from {
                *then = to;
            }
            if *els == from {
                *els = to;
            }
        }
        _ => {}
    }
}

/// A fresh `Value` of type `t`.
pub fn new_value(f: &mut Func, t: crate::middle::ir::IrTy) -> Value {
    let v = Value(f.types.len() as u32);
    f.types.push(t);
    v
}

/// Remove each block parameter in `only` that every edge into its block
/// feeds the same value (or the parameter itself, round a loop): every read
/// of it becomes that value. Repeats until nothing changes, since removing
/// one can make another trivial. SSA construction makes such parameters at
/// every merge a value merely passes through; the facts src/middle/prove.rs
/// reads are about values, and a parameter that is only a second name for
/// one would hide them.
pub fn drop_trivial_params(f: &mut Func, only: &HashSet<Value>) {
    loop {
        let mut found: Option<(BlockId, usize, Value, Value)> = None;
        'search: for b in &f.blocks {
            if b.id == f.entry {
                continue;
            }
            for (pos, &p) in b.params.iter().enumerate() {
                if !only.contains(&p) {
                    continue;
                }
                let mut same: Option<Value> = None;
                let mut ok = true;
                let mut any = false;
                for src in &f.blocks {
                    for args in edge_arg_lists(&src.term, b.id) {
                        any = true;
                        let a = args[pos];
                        if a == p {
                            continue;
                        }
                        match same {
                            None => same = Some(a),
                            Some(x) if x == a => {}
                            _ => ok = false,
                        }
                    }
                }
                if ok && any {
                    if let Some(x) = same {
                        found = Some((b.id, pos, p, x));
                        break 'search;
                    }
                }
            }
        }
        let Some((bid, pos, p, x)) = found else {
            return;
        };
        f.blocks[bid.0 as usize].params.remove(pos);
        for src in &mut f.blocks {
            match &mut src.term {
                Term::Jump { to, args } if *to == bid => {
                    args.remove(pos);
                }
                Term::Brif {
                    then,
                    then_args,
                    els,
                    els_args,
                    ..
                } => {
                    if *then == bid {
                        then_args.remove(pos);
                    }
                    if *els == bid {
                        els_args.remove(pos);
                    }
                }
                _ => {}
            }
        }
        let mut m = HashMap::new();
        m.insert(p, x);
        rename_uses(f, &m);
    }
}

/// The argument lists of every edge of `t` into `to`.
pub fn edge_arg_lists(t: &Term, to: BlockId) -> Vec<&Vec<Value>> {
    match t {
        Term::Jump { to: x, args } if *x == to => vec![args],
        Term::Brif {
            then,
            then_args,
            els,
            els_args,
            ..
        } => {
            let mut v = Vec::new();
            if *then == to {
                v.push(then_args);
            }
            if *els == to {
                v.push(els_args);
            }
            v
        }
        _ => vec![],
    }
}
