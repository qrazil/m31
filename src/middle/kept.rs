//! The checks that stay inside loops, for `m31c --verbose`: where each is,
//! why the compiler could not do without it, and what would change that.
//!
//! `ir::Module::sources` is true only until the passes over loops begin, and
//! what is left is known only after them. So the places are written down
//! first, by the names of the values, which the passes leave as they are. A
//! check without a place is one in a copy of a loop (src/middle/unswitch.rs)
//! whose original is listed.

use super::facts::Range;
use super::ir::{ArithOp, Func, Inst, Module, Value};
use super::loops::{loop_headers, natural_loop, predecessors, Doms};
use super::prove::Left;
use crate::front::diag::Span;
use std::collections::{BTreeSet, HashMap};

/// A check in a loop: the module, the line, and what there is to say.
pub type Kept = BTreeSet<(String, u32, String)>;

/// What tells one check of a function from another.
#[derive(PartialEq, Eq, Hash)]
enum Key {
    /// The value it makes.
    Made(Value),
    /// The index and the value of a store.
    Stored(Value, Value),
    /// The object tested.
    Tested(Value),
}

fn key(i: &Inst) -> Option<Key> {
    match i {
        Inst::Arith { dst, .. } => Some(Key::Made(*dst)),
        Inst::Call { dst: Some(d), .. } => Some(Key::Made(*d)),
        Inst::Call { func, args, .. } => match func.as_str() {
            "rt_index_set" | "rt_bytes_set" => Some(Key::Stored(args[1], args[2])),
            "rt_index_set_at" | "rt_bytes_set_at" => Some(Key::Stored(args[3], args[4])),
            "rt_check_mutable" => Some(Key::Tested(args[0])),
            _ => None,
        },
        _ => None,
    }
}

pub struct Places(HashMap<(usize, Key), Span>);

impl Places {
    pub fn of(m: &Module) -> Places {
        let mut places = HashMap::new();
        for (fi, (f, source)) in m.funcs.iter().zip(&m.sources).enumerate() {
            for (b, spans) in f.blocks.iter().zip(&source.insts) {
                for (i, span) in b.insts.iter().zip(spans) {
                    if let Some(k) = key(i) {
                        places.entry((fi, k)).or_insert(*span);
                    }
                }
            }
        }
        Places(places)
    }

    /// Add the checks of function `fi` that are in a loop.
    pub fn list(&self, fi: usize, m: &Module, left: &[((usize, usize), Left)], out: &mut Kept) {
        let f = &m.funcs[fi];
        let looped = in_loops(f);
        for ((b, k), why) in left.iter().filter(|((b, _), _)| looped[*b]) {
            let i = &f.blocks[*b].insts[*k];
            let Some(span) = key(i).and_then(|k| self.0.get(&(fi, k))) else {
                continue;
            };
            let text = match why {
                Left::Arith(op, l, r) => arith(*op, *l, *r),
                Left::Index(i) => index(*i),
                Left::Byte => "the value is checked to be a byte in a loop: it could be \
                               outside 0..255; mask it with `& 255`"
                    .to_string(),
                // The loop has a copy without this check, for an object that
                // is not locked.
                Left::Lock(obj) if asked(f, *obj) => continue,
                Left::Lock(_) => "the object is tested for a `const` lock in a loop: it, or \
                                  one like it, may be in use as `const` while this runs; \
                                  change it after that, or change a `clone()`"
                    .to_string(),
            };
            out.insert((m.sources[fi].module.clone(), span.line, text));
        }
    }
}

/// Whether src/middle/unswitch.rs made a copy of a loop that changes `obj`.
fn asked(f: &Func, obj: Value) -> bool {
    f.blocks.iter().flat_map(|b| &b.insts).any(
        |i| matches!(i, Inst::Call { func, args, .. } if func == "rt_is_mutable" && args[0] == obj),
    )
}

fn index(i: Range) -> String {
    let (reason, fix) = if i.lo < 0 {
        ("it could be negative", "test that it is `>= 0`")
    } else {
        (
            "nothing shows that it is below the length",
            "compare it with `.size()` of the same collection, in the loop or just before it",
        )
    };
    format!("the index is checked in a loop: {reason}; {fix}")
}

fn arith(op: ArithOp, l: Range, r: Range) -> String {
    let sign = match op {
        ArithOp::Add => "+",
        ArithOp::Sub => "-",
        ArithOp::Mul => "*",
        ArithOp::Div => "/",
        ArithOp::Rem => "%",
        ArithOp::Shl => "<<",
        ArithOp::Shr => ">>",
        _ => unreachable!("{op:?} has no check"),
    };
    match op {
        ArithOp::Shl | ArithOp::Shr => format!(
            "the count of `{sign}` is checked in a loop: it could be outside 0..63; mask it \
             with `& 63`"
        ),
        ArithOp::Div | ArithOp::Rem => format!(
            "the divisor of `{sign}` is checked in a loop: it could be zero, or -1 for the \
             least `int`; test that it is `> 0`"
        ),
        _ => {
            let side = match (l == Range::ALL, r == Range::ALL) {
                (true, true) => "both sides could be any number",
                (true, false) => "the left side could be any number",
                (false, true) => "the right side could be any number",
                (false, false) => "the sides can be too large together",
            };
            format!(
                "`{sign}` is checked for overflow in a loop: {side}; compare it with a \
                 limit, or mask it, where it is set"
            )
        }
    }
}

/// Whether each block of `f` is in a loop.
fn in_loops(f: &Func) -> Vec<bool> {
    let doms = Doms::new(f);
    let preds = predecessors(f);
    let mut out = vec![false; f.blocks.len()];
    for (h, latches) in loop_headers(f, &doms) {
        for l in latches {
            for b in natural_loop(&preds, h, l) {
                out[b.0 as usize] = true;
            }
        }
    }
    out
}
