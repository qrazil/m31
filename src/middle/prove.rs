//! Post-lowering IR pass: remove the bounds checks that the program's own
//! comparisons already prove can never fire -- the Go
//! `prove` pass's idea on a small scale (compiler_opt_audit.md item G).
//!
//! Two kinds of fact, both read off SSA values, which never change:
//!
//!   - **guards**: a block reached only through one arm of a `brif` on
//!     `icmp a, b` knows that comparison's answer, and so does every block
//!     it dominates. The lowering's `&&` merges a `false` into a block
//!     parameter; a `brif` on such a parameter knows, on its true arm,
//!     what every edge that can deliver `true` knew.
//!   - **non-negative**: a value that can only ever hold 0 or more -- a
//!     constant, a length, a byte, a sum or product of such values (an
//!     overflow traps rather than wrapping, so a checked result that exists
//!     is in range), a block parameter every edge feeds such a value, and a
//!     load of an `int` field every store of the whole program writes such
//!     a value to. Computed as the largest consistent set, which is sound
//!     for these rules because each value is computed from values computed
//!     before it: a loop counter that starts at 0 and only ever grows by 1
//!     is non-negative on every iteration by induction.
//!
//! What they remove:
//!
//!   - `rt_str_byte_at_ptr(p, n, i)` / `rt_str_byte_at(s, i)` where `i` is
//!     non-negative and a guard says `i < m` for an `m` that is `s`'s
//!     length (`rt_len` of the same `str`: a `str` never changes, so two
//!     reads of its length are one number) becomes
//!     `rt_str_byte_at_raw(p, i)`, a plain load.
//!
//! It does NOT turn a proven `+ 1` into a wrapping add, though the same
//! guards prove it cannot overflow. Measured (docs/perf-board.md, "JF2
//! measurements"): once src/middle/promote.rs has the field in a register,
//! gcc already drops that check itself -- the scan loop's machine code was
//! identical either way -- while the wrapping form cost sha1 11%, because a
//! loop counter that is a wrapping unsigned sum is one gcc can no longer
//! reason about as a signed counter that never overflows.
//!
//! Every check that could fire still fires, at the same place: a check is
//! only removed where its condition is false on every execution.

use crate::middle::ir::{
    ArithOp, BlockId, Cmp, Func, Inst, IrTy, Module, StaticObj, StaticSlot, Term, Value,
};
use crate::middle::loops::{new_value, predecessors, Doms};
use std::collections::{HashMap, HashSet};

pub fn prove(m: &mut Module) {
    let fields = nonneg_fields(m);
    for f in &mut m.funcs {
        prove_in_func(f, &fields);
    }
}

/// `int` fields that hold a non-negative value at all times: every
/// `StoreField` of the program to one stores a value `nonneg_values` (with
/// its block's guards) proves non-negative, and no static instance holds a
/// negative one. Largest fixpoint, like the per-value rule.
fn nonneg_fields(m: &Module) -> HashSet<(u32, u32)> {
    let mut fields: HashSet<(u32, u32)> = HashSet::new();
    for (tid, t) in m.types.iter().enumerate() {
        for (idx, (_, ty)) in t.fields.iter().enumerate() {
            if *ty == IrTy::I64 {
                fields.insert((tid as u32, idx as u32));
            }
        }
    }
    for s in &m.statics {
        if let StaticObj::Struct { tid, slots } = s {
            for (idx, slot) in slots.iter().enumerate() {
                if !matches!(slot, StaticSlot::Word(w) if *w >= 0) {
                    fields.remove(&(*tid, idx as u32));
                }
            }
        }
    }
    loop {
        let mut bad: Vec<(u32, u32)> = Vec::new();
        for f in &m.funcs {
            let nn = nonneg_values(f, &fields);
            let facts = Facts::new(f);
            for b in &f.blocks {
                for i in &b.insts {
                    if let Inst::StoreField { tid, idx, val, .. } = i {
                        let key = (*tid, *idx);
                        if fields.contains(&key) && !facts.nonneg(b.id, *val, &nn, f) {
                            bad.push(key);
                        }
                    }
                }
            }
        }
        if bad.is_empty() {
            return fields;
        }
        for k in bad {
            fields.remove(&k);
        }
    }
}

/// The values of `f` that are never negative, given the fields that are
/// not (see the file comment).
fn nonneg_values(f: &Func, fields: &HashSet<(u32, u32)>) -> HashSet<Value> {
    // Every incoming argument of every block parameter.
    let mut incoming: HashMap<Value, Vec<Value>> = HashMap::new();
    for b in &f.blocks {
        let mut edge = |to: BlockId, args: &[Value]| {
            let params = &f.blocks[to.0 as usize].params;
            for (p, a) in params.iter().zip(args) {
                incoming.entry(*p).or_default().push(*a);
            }
        };
        match &b.term {
            Term::Jump { to, args } => edge(*to, args),
            Term::Brif {
                then,
                then_args,
                els,
                els_args,
                ..
            } => {
                edge(*then, then_args);
                edge(*els, els_args);
            }
            Term::Ret { .. } => {}
        }
    }
    // Start from every `int` value that is not a parameter of the entry
    // block, and remove what its definition does not justify until nothing
    // changes.
    let mut set: HashSet<Value> = HashSet::new();
    let mut defs: HashMap<Value, &Inst> = HashMap::new();
    for b in &f.blocks {
        if b.id != f.entry {
            for &p in &b.params {
                if f.ty_of(p) == IrTy::I64 && incoming.contains_key(&p) {
                    set.insert(p);
                }
            }
        }
        for i in &b.insts {
            for d in crate::middle::loops::inst_dsts(i) {
                if f.ty_of(d) == IrTy::I64 {
                    set.insert(d);
                    defs.insert(d, i);
                }
            }
        }
    }
    loop {
        let justified = |v: &Value, set: &HashSet<Value>| -> bool {
            if let Some(args) = incoming.get(v) {
                if !defs.contains_key(v) {
                    return args.iter().all(|a| set.contains(a));
                }
            }
            match defs.get(v) {
                Some(Inst::IConst { val, .. }) => *val >= 0,
                Some(Inst::Arith { op, lhs, rhs, .. }) => match op {
                    ArithOp::Add | ArithOp::Mul => set.contains(lhs) && set.contains(rhs),
                    ArithOp::And => set.contains(lhs) || set.contains(rhs),
                    _ => false,
                },
                Some(Inst::BitCount { .. }) => true,
                Some(Inst::LoadField { tid, idx, .. }) => fields.contains(&(*tid, *idx)),
                Some(Inst::Call { func, .. }) => matches!(
                    func.as_str(),
                    "rt_len"
                        | "rt_len_of"
                        | "rt_bytes_len"
                        | "rt_map_len"
                        | "rt_str_byte_at"
                        | "rt_str_byte_at_ptr"
                        | "rt_str_byte_at_raw"
                        | "rt_bytes_get"
                        | "rt_bytes_get_at"
                ),
                _ => false,
            }
        };
        let drop: Vec<Value> = set
            .iter()
            .copied()
            .filter(|v| !justified(v, &set))
            .collect();
        if drop.is_empty() {
            return set;
        }
        for v in drop {
            set.remove(&v);
        }
    }
}

/// `a <op> b` holds, normalised to `Lt`, `Le`, `Eq` or `Ne`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Fact {
    cmp: Cmp,
    a: Value,
    b: Value,
}

fn fact(cmp: Cmp, a: Value, b: Value, holds: bool) -> Fact {
    let cmp = if holds {
        cmp
    } else {
        match cmp {
            Cmp::Eq => Cmp::Ne,
            Cmp::Ne => Cmp::Eq,
            Cmp::Lt => Cmp::Ge,
            Cmp::Le => Cmp::Gt,
            Cmp::Gt => Cmp::Le,
            Cmp::Ge => Cmp::Lt,
        }
    };
    match cmp {
        Cmp::Gt => Fact {
            cmp: Cmp::Lt,
            a: b,
            b: a,
        },
        Cmp::Ge => Fact {
            cmp: Cmp::Le,
            a: b,
            b: a,
        },
        c => Fact { cmp: c, a, b },
    }
}

/// The guards of every block (see the file comment).
struct Facts {
    at: HashMap<BlockId, HashSet<Fact>>,
    consts: HashMap<Value, i64>,
    lens: HashMap<Value, Value>,
}

impl Facts {
    fn new(f: &Func) -> Facts {
        let doms = Doms::new(f);
        let preds = predecessors(f);
        let mut cmps: HashMap<Value, (Cmp, Value, Value)> = HashMap::new();
        let mut bools: HashMap<Value, bool> = HashMap::new();
        let mut consts: HashMap<Value, i64> = HashMap::new();
        let mut lens: HashMap<Value, Value> = HashMap::new();
        for b in &f.blocks {
            for i in &b.insts {
                match i {
                    Inst::ICmp { dst, cmp, lhs, rhs } if f.ty_of(*lhs) == IrTy::I64 => {
                        cmps.insert(*dst, (*cmp, *lhs, *rhs));
                    }
                    Inst::BConst { dst, val } => {
                        bools.insert(*dst, *val);
                    }
                    Inst::IConst { dst, val } => {
                        consts.insert(*dst, *val);
                    }
                    Inst::Call {
                        dst: Some(d),
                        func,
                        args,
                    } if func == "rt_len" => {
                        lens.insert(*d, args[0]);
                    }
                    _ => {}
                }
            }
        }
        // The facts an edge `from -> to` (arm `then`) adds, when `to` has no
        // other predecessor.
        let edge_facts = |from: BlockId,
                          cond: Value,
                          holds: bool,
                          end_of: &dyn Fn(BlockId) -> HashSet<Fact>|
         -> HashSet<Fact> {
            let mut out = HashSet::new();
            if let Some(&(c, a, b)) = cmps.get(&cond) {
                out.insert(fact(c, a, b, holds));
                return out;
            }
            // `x && y` lowered: the true arm of a branch on a merge
            // parameter knows what every edge that can feed it `true` knew.
            // Only a parameter of the branching block itself, so nothing runs
            // between the edge that delivered it and the branch; and only
            // edges that are not back edges into it, whose facts could be
            // about an earlier instance of a value the block redefines.
            if holds {
                if let Some((m, pos)) = param_of(f, cond).filter(|(m, _)| *m == from) {
                    let mut acc: Option<HashSet<Fact>> = None;
                    for &p in preds.get(&m).map(|v| v.as_slice()).unwrap_or(&[]) {
                        if doms.dominates(m, p) {
                            acc = Some(HashSet::new());
                            continue;
                        }
                        for arg in edge_args_to(&f.blocks[p.0 as usize].term, m) {
                            let a = arg[pos];
                            if bools.get(&a) == Some(&false) {
                                continue;
                            }
                            let mut here = end_of(p);
                            if let Some(&(c, x, y)) = cmps.get(&a) {
                                here.insert(fact(c, x, y, true));
                            }
                            acc = Some(match acc {
                                None => here,
                                Some(s) => s.intersection(&here).copied().collect(),
                            });
                        }
                    }
                    return acc.unwrap_or_default();
                }
            }
            out
        };
        let mut at: HashMap<BlockId, HashSet<Fact>> = HashMap::new();
        // Dominator-tree order (reverse postorder) so a block's dominators,
        // and the predecessors of the blocks the `&&` rule looks at, are
        // done first wherever they can be.
        for b in crate::middle::loops::reverse_postorder(f) {
            let mut s: HashSet<Fact> = HashSet::new();
            // Inherit the immediate dominator's facts: walk up to it.
            if let Some(d) = idom_of(&doms, f, b) {
                if let Some(ds) = at.get(&d) {
                    s.extend(ds.iter().copied());
                }
            }
            let ps = preds.get(&b).cloned().unwrap_or_default();
            if ps.len() == 1 {
                let p = ps[0];
                if let Term::Brif {
                    cond, then, els, ..
                } = &f.blocks[p.0 as usize].term
                {
                    if then != els {
                        let end_of = |x: BlockId| at.get(&x).cloned().unwrap_or_default();
                        s.extend(edge_facts(p, *cond, *then == b, &end_of));
                    }
                }
            }
            at.insert(b, s);
        }
        Facts { at, consts, lens }
    }

    fn is_const(&self, v: Value, pred: impl Fn(i64) -> bool) -> bool {
        self.consts.get(&v).is_some_and(|c| pred(*c))
    }

    /// `v >= 0` at block `b`.
    fn nonneg(&self, b: BlockId, v: Value, nn: &HashSet<Value>, f: &Func) -> bool {
        if nn.contains(&v) || f.ty_of(v) != IrTy::I64 {
            return nn.contains(&v);
        }
        self.at.get(&b).is_some_and(|s| {
            s.iter().any(|x| {
                x.b == v
                    && ((x.cmp == Cmp::Le && (nn.contains(&x.a) || self.is_const(x.a, |c| c >= 0)))
                        || (x.cmp == Cmp::Lt
                            && (nn.contains(&x.a) || self.is_const(x.a, |c| c >= -1))))
            })
        })
    }

    /// Whether `a` and `b` are the same `str`'s length.
    fn same_len(&self, a: Value, b: Value) -> bool {
        a == b || matches!((self.lens.get(&a), self.lens.get(&b)), (Some(x), Some(y)) if x == y)
    }

    /// `i < len` at block `b`, for a `len` that is a `str`'s length.
    fn below(&self, b: BlockId, i: Value, len: Value) -> bool {
        self.at.get(&b).is_some_and(|s| {
            s.iter()
                .any(|x| x.cmp == Cmp::Lt && x.a == i && self.same_len(x.b, len))
        })
    }
}

fn idom_of(doms: &Doms, f: &Func, b: BlockId) -> Option<BlockId> {
    if b == f.entry {
        return None;
    }
    doms.idom(b)
}

/// The block whose parameter `v` is, and its position.
fn param_of(f: &Func, v: Value) -> Option<(BlockId, usize)> {
    f.blocks
        .iter()
        .find_map(|b| b.params.iter().position(|p| *p == v).map(|i| (b.id, i)))
}

/// The argument lists of every edge of `t` into `to`.
fn edge_args_to(t: &Term, to: BlockId) -> Vec<Vec<Value>> {
    match t {
        Term::Jump { to: x, args } if *x == to => vec![args.clone()],
        Term::Brif {
            then,
            then_args,
            els,
            els_args,
            ..
        } => {
            let mut v = Vec::new();
            if *then == to {
                v.push(then_args.clone());
            }
            if *els == to {
                v.push(els_args.clone());
            }
            v
        }
        _ => vec![],
    }
}

fn prove_in_func(f: &mut Func, fields: &HashSet<(u32, u32)>) {
    let nn = nonneg_values(f, fields);
    let facts = Facts::new(f);
    for bi in 0..f.blocks.len() {
        let b = f.blocks[bi].id;
        let insts = std::mem::take(&mut f.blocks[bi].insts);
        let mut out = Vec::with_capacity(insts.len());
        for mut i in insts {
            match &mut i {
                Inst::Call {
                    dst: Some(d),
                    func,
                    args,
                } if func == "rt_str_byte_at_ptr" => {
                    let (p, n, ix) = (args[0], args[1], args[2]);
                    if facts.nonneg(b, ix, &nn, f) && facts.below(b, ix, n) {
                        i = Inst::Call {
                            dst: Some(*d),
                            func: "rt_str_byte_at_raw".to_string(),
                            args: vec![p, ix],
                        };
                    }
                }
                Inst::Call {
                    dst: Some(d),
                    func,
                    args,
                } if func == "rt_str_byte_at" => {
                    let (s, ix) = (args[0], args[1]);
                    let len_of_s = facts.at.get(&b).is_some_and(|fs| {
                        fs.iter().any(|x| {
                            x.cmp == Cmp::Lt && x.a == ix && facts.lens.get(&x.b) == Some(&s)
                        })
                    });
                    if len_of_s && facts.nonneg(b, ix, &nn, f) {
                        let d = *d;
                        let p = new_value(f, IrTy::I64);
                        out.push(Inst::Call {
                            dst: Some(p),
                            func: "rt_str_data_addr".to_string(),
                            args: vec![s],
                        });
                        i = Inst::Call {
                            dst: Some(d),
                            func: "rt_str_byte_at_raw".to_string(),
                            args: vec![p, ix],
                        };
                    }
                }
                _ => {}
            }
            out.push(i);
        }
        f.blocks[bi].insts = out;
    }
}
