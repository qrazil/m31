//! Post-lowering IR pass: remove the checks that the program itself rules
//! out -- the Go `prove` pass's idea (compiler_opt_audit.md item G).
//!
//! What is known of a function's numbers is in src/middle/facts.rs. This
//! pass asks it, for each check, whether its condition can be false:
//!
//!   - **bounds**: an index below the length and not negative. The access
//!     keeps its name with `_known_` and the letter `i` behind it
//!     (`ir::known_call`), and the emitter tells the runtime's accessor not
//!     to look. The same goes for a byte's value (`v`).
//!   - **overflow**: a `+`, `-`, `*`, `/` or `%` whose result fits and whose
//!     divisor is not zero, and a shift by 0 to 63, becomes the plain C
//!     operator (`ir::ArithOp::Plain`). Plain and **signed**: a loop counter
//!     that is a wrapping unsigned sum is one gcc can no longer reason about
//!     as a counter that never overflows, which cost sha1 11 %
//!     (docs/perf-board.md, "JF2 measurements").
//!
//! Every check that could fire still fires, at the same place. A build with
//! `M31C_KEEP_CHECKS=assert` in the compiler's environment keeps the removed
//! ones too, and ends the program with an internal error if one would have
//! been needed (runtime/rt.h, RT_PROVEN).
//!
//! An `int` field is known by what the program stores to it: `World` below
//! is computed upwards from a field's first value, zero, until no store of
//! the program writes anything new.

use crate::middle::facts::{Facts, Flow, Known, Lengths, Range, World};
use crate::middle::ir::{known_call, Func, Inst, IrTy, Module, PlainOp, Rt, StaticObj, StaticSlot};

pub fn prove(m: &mut Module) {
    let lengths = Lengths::new(m);
    let flows: Vec<Flow> = (m.funcs.iter()).map(|f| Flow::new(f, &lengths)).collect();
    let world = world(m, &flows);
    let found: Vec<Vec<Change>> = (m.funcs.iter().zip(&flows))
        .map(|(f, flow)| changes(f, &Facts::new(f, flow, &world)))
        .collect();
    for (f, found) in m.funcs.iter_mut().zip(found) {
        for c in found {
            c.apply(f);
        }
    }
}

/// How often what is known of a field may grow by what is really stored.
const PLAIN_ROUNDS: u32 = 3;

/// What the whole program stores where (see the file comment).
fn world<'m>(m: &'m Module, flows: &[Flow]) -> World<'m> {
    let word = |w: i64| Known {
        val: Range::new(w, w),
        len: Range::LEN,
    };
    let mut w = World {
        m,
        fields: (m.types.iter())
            .map(|t| vec![word(0); t.fields.len()])
            .collect(),
    };
    for s in &m.statics {
        if let StaticObj::Struct { tid, slots } = s {
            for (slot, known) in slots.iter().zip(&mut w.fields[*tid as usize]) {
                *known = known.join(match slot {
                    StaticSlot::Word(x) => word(*x),
                    _ => Known::ANY,
                });
            }
        }
    }
    // Who has to be looked at again when a field changes.
    let mut readers: Vec<Vec<Vec<usize>>> = (m.types.iter())
        .map(|t| vec![Vec::new(); t.fields.len()])
        .collect();
    let mut writes = vec![false; m.funcs.len()];
    for (fi, f) in m.funcs.iter().enumerate() {
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            match i {
                Inst::LoadField { dst, tid, idx, .. } if tracked(f.ty_of(*dst)) => {
                    readers[*tid as usize][*idx as usize].push(fi);
                }
                Inst::StoreField { val, .. } if tracked(f.ty_of(*val)) => writes[fi] = true,
                _ => {}
            }
        }
    }
    let mut dirty = writes.clone();
    let mut round = 0;
    while dirty.contains(&true) {
        for fi in 0..m.funcs.len() {
            if !std::mem::take(&mut dirty[fi]) {
                continue;
            }
            let f = &m.funcs[fi];
            let mut stored = Vec::new();
            {
                let facts = Facts::new(f, &flows[fi], &w);
                for b in &f.blocks {
                    for (k, i) in b.insts.iter().enumerate() {
                        if let Inst::StoreField { tid, idx, val, .. } = i {
                            if tracked(f.ty_of(*val)) {
                                stored.push((*tid, *idx, facts.known(*val, (b.id.0, k))));
                            }
                        }
                    }
                }
            }
            for (tid, idx, new) in stored {
                let known = &mut w.fields[tid as usize][idx as usize];
                let all = grow(*known, new, round);
                if all != *known {
                    *known = all;
                    for r in &readers[tid as usize][idx as usize] {
                        dirty[*r] |= writes[*r];
                    }
                }
            }
        }
        round += 1;
    }
    w
}

fn tracked(t: IrTy) -> bool {
    matches!(t, IrTy::I64 | IrTy::Ref(Rt::Array(_) | Rt::Str))
}

/// `old` and `new` together; after some rounds, all there is beyond the end
/// that moved, zero excepted, so that the rounds come to an end.
fn grow(old: Known, new: Known, round: u32) -> Known {
    let all = old.join(new);
    if all == old || round < PLAIN_ROUNDS {
        return all;
    }
    let wide = |old: Range, all: Range| {
        let lo = match all.lo {
            lo if lo == old.lo => lo,
            0.. => 0,
            _ => i64::MIN,
        };
        let hi = if all.hi == old.hi { all.hi } else { i64::MAX };
        Range::new(lo, hi)
    };
    Known {
        val: wide(old.val, all.val),
        len: wide(old.len, all.len).meet(Range::LEN),
    }
}

/// An instruction that needs less of a check than it makes.
struct Change {
    at: (usize, usize),
    to: To,
}

enum To {
    Plain(PlainOp),
    Known(String),
}

impl Change {
    fn apply(self, f: &mut Func) {
        match (&mut f.blocks[self.at.0].insts[self.at.1], self.to) {
            (Inst::Arith { op, .. }, To::Plain(p)) => *op = crate::middle::ir::ArithOp::Plain(p),
            (Inst::Call { func, .. }, To::Known(name)) => *func = name,
            _ => unreachable!("a change is made where it was found"),
        }
    }
}

fn changes(f: &Func, facts: &Facts) -> Vec<Change> {
    let mut out = Vec::new();
    for (bi, b) in f.blocks.iter().enumerate() {
        for (k, i) in b.insts.iter().enumerate() {
            let at = (b.id.0, k);
            let to = match i {
                Inst::Arith { dst, op, lhs, rhs } if f.ty_of(*dst) == IrTy::I64 => facts
                    .cannot_trap(*op, *lhs, *rhs, at)
                    .and_then(|positive| PlainOp::of(*op, positive))
                    .map(To::Plain),
                Inst::Call { func, args, .. } => {
                    let mut known = String::new();
                    if let Some((index, len)) = index_of(func) {
                        let i = args[index];
                        let below = match len {
                            Len::At(n) => facts.at_most(i, args[n], -1, at),
                            Len::Own => facts.below_len(i, args[0], at),
                        };
                        if below && facts.range(i, at).lo >= 0 {
                            known.push('i');
                        }
                    }
                    if matches!(func.as_str(), "rt_bytes_set" | "rt_bytes_set_at") {
                        let v = *args.last().expect("the byte to store");
                        if facts.range(v, at).within(Range::new(0, 255)) {
                            known.push('v');
                        }
                    }
                    (!known.is_empty()).then(|| To::Known(format!("{func}_known_{known}")))
                }
                _ => None,
            };
            if let Some(to) = to {
                out.push(Change { at: (bi, k), to });
            }
        }
    }
    out
}

/// Where an access has the length it checks against.
enum Len {
    /// In an argument.
    At(usize),
    /// In the object, the first argument.
    Own,
}

/// Which argument of an access is the index.
fn index_of(func: &str) -> Option<(usize, Len)> {
    debug_assert!(known_call(func).is_none(), "{func} is proven already");
    Some(match func {
        "rt_index_get" | "rt_index_set" | "rt_bytes_get" | "rt_bytes_set" | "rt_str_byte_at" => {
            (1, Len::Own)
        }
        "rt_index_get_at" | "rt_bytes_get_at" | "rt_str_byte_at_ptr" => (2, Len::At(1)),
        "rt_index_set_at" | "rt_bytes_set_at" => (3, Len::At(2)),
        _ => return None,
    })
}
