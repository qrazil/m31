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
//! What a function is given by others is in src/middle/world.rs, and which
//! objects can be locked where in src/middle/locks.rs: a store to one that
//! cannot be is made without the test for it (`m`).

use crate::middle::classes::Classes;
use crate::middle::facts::{Facts, Flow, Lengths, Range};
use crate::middle::ir::{
    keep_checks, known_call, ArithOp, Func, Inst, IrTy, Module, PlainOp, Value,
};
use crate::middle::kept::{Kept, Places};
use crate::middle::locks::Locks;
use crate::middle::world::World;

/// With `places`, the checks that stay in loops are listed in `m.kept`.
pub fn prove(m: &mut Module, places: Option<&Places>) {
    let lengths = Lengths::new(m);
    let flows: Vec<Flow> = (m.funcs.iter()).map(|f| Flow::new(f, &lengths)).collect();
    let world = World::of(m, &flows);
    let locks = Locks::of(m, &world.classes);
    let mut kept = Kept::new();
    let mut found: Vec<Vec<Change>> = Vec::new();
    for (fi, flow) in flows.iter().enumerate() {
        let mut out = Vec::new();
        if world.reached(fi) {
            let facts = Facts::new(fi, flow, &world);
            let mut left = Vec::new();
            changes(fi, &facts, &world, &locks, &mut out, &mut left);
            if let Some(places) = places {
                places.list(fi, m, &left, &mut kept);
            }
        }
        found.push(out);
    }
    m.kept = kept;
    for (f, found) in m.funcs.iter_mut().zip(found) {
        for c in found {
            c.apply(f);
        }
    }
}

/// Take out each `rt_check_mutable` of an object that nothing in the program
/// locks. Before the passes over loops, which a check can hold up.
pub fn drop_lock_checks(m: &mut Module) {
    let classes = Classes::of(m);
    let locks = Locks::of(m, &classes);
    for (fi, f) in m.funcs.iter_mut().enumerate() {
        let types = &f.types;
        for b in &mut f.blocks {
            let mut k = 0;
            b.insts.retain_mut(|i| {
                k += 1;
                match i {
                    Inst::Call { func, args, .. } if func == "rt_check_mutable" => {
                        let (at, t) = ((fi, b.id.0, k - 1), types[args[0].0 as usize]);
                        locks.may_hold(&classes, at, args[0], t) || unneeded(func)
                    }
                    _ => true,
                }
            });
        }
    }
}

/// Mark an `rt_check_mutable` as removed; whether it stays as an assertion.
pub fn unneeded(func: &mut String) -> bool {
    *func = MUTABLE_KNOWN.to_string();
    keep_checks()
}

pub const MUTABLE_KNOWN: &str = "rt_check_mutable_known_m";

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
            (Inst::Arith { op, .. }, To::Plain(p)) => *op = ArithOp::Plain(p),
            (Inst::Call { func, .. }, To::Known(name)) => *func = name,
            _ => unreachable!("a change is made where it was found"),
        }
    }
}

/// A check that has to stay, and what is known of what it checks.
pub enum Left {
    Arith(ArithOp, Range, Range),
    Index(Range),
    Byte,
    Lock(Value),
}

fn changes(
    fi: usize,
    facts: &Facts,
    world: &World,
    locks: &Locks,
    out: &mut Vec<Change>,
    left: &mut Vec<((usize, usize), Left)>,
) {
    let f = &world.m.funcs[fi];
    for (bi, b) in f.blocks.iter().enumerate() {
        for (k, i) in b.insts.iter().enumerate() {
            let at = (b.id.0, k);
            let mut stays = |why: Left| left.push(((bi, k), why));
            let to = match i {
                Inst::Arith { dst, op, lhs, rhs } if f.ty_of(*dst) == IrTy::I64 => {
                    let Some(checked) = PlainOp::of(*op, false) else {
                        continue;
                    };
                    match facts.cannot_trap(*op, *lhs, *rhs, at) {
                        Some(positive) => {
                            PlainOp::of(*op, positive).or(Some(checked)).map(To::Plain)
                        }
                        None => {
                            stays(Left::Arith(
                                *op,
                                facts.range(*lhs, at),
                                facts.range(*rhs, at),
                            ));
                            None
                        }
                    }
                }
                Inst::Call { func, args, .. } if known_call(func).is_none() => {
                    let mut known = String::new();
                    if let Some((index, len)) = index_of(func) {
                        let i = args[index];
                        let below = match len {
                            Len::At(n) => facts.at_most(i, args[n], -1, at),
                            Len::Own => facts.below_len(i, args[0], at),
                        };
                        if below && facts.range(i, at).lo >= 0 {
                            known.push('i');
                        } else {
                            stays(Left::Index(facts.range(i, at)));
                        }
                    }
                    if matches!(func.as_str(), "rt_bytes_set" | "rt_bytes_set_at") {
                        let v = *args.last().expect("the byte to store");
                        if facts.range(v, at).within(Range::new(0, 255)) {
                            known.push('v');
                        } else {
                            stays(Left::Byte);
                        }
                    }
                    let sets = matches!(
                        func.as_str(),
                        "rt_index_set" | "rt_index_set_at" | "rt_bytes_set" | "rt_bytes_set_at"
                    );
                    if sets {
                        let (place, t) = ((fi, b.id.0, k), f.ty_of(args[0]));
                        if !locks.may_hold(&world.classes, place, args[0], t) {
                            known.push('m');
                        }
                    }
                    if func == "rt_check_mutable" || sets && !known.ends_with('m') {
                        stays(Left::Lock(args[0]));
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
