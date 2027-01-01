//! A piece of a `List` or of `bytes` is read-only (docs/reference.md §3.9b).
//! The runtime traps on a change; where the program shows that what it
//! changes is always a piece, it is refused here, and told to `clone`.
//!
//! An SSA value is one object for its whole life, so the answer needs no
//! flow: the result of `slice`, `substr` or `trim` is a piece, and so is a
//! block parameter that every edge gives one. A value that only may be a
//! piece is left to the runtime.

use std::collections::HashMap;

use super::ir::{without_arena, Func, Inst, Module, Term, Value};
use super::keeps::{changes_first, makes_piece, prim_writes};
use crate::front::diag::Diag;

pub fn check(m: &Module) -> Result<(), Diag> {
    for (f, source) in m.funcs.iter().zip(&m.sources) {
        let pieces = pieces(f);
        if pieces.is_empty() {
            continue;
        }
        for (b, spans) in f.blocks.iter().zip(&source.insts) {
            for (i, span) in b.insts.iter().zip(spans) {
                let Inst::Call { func, args, .. } = i else {
                    continue;
                };
                let (func, args) = without_arena(func, args);
                let changed = |k: usize| {
                    k == 0 && changes_first(func)
                        || m.prim_targets.contains(func)
                            && prim_writes(func).is_some_and(|w| w.contains(&k))
                };
                let made = (args.iter().enumerate())
                    .filter(|(k, _)| changed(*k))
                    .find_map(|(_, a)| pieces.get(a));
                if let Some(made) = made {
                    return Err(Diag::new(
                        *span,
                        format!(
                            "this changes a piece, which is read-only: `{made}` copies nothing \
                             and refers to what it was cut from; `clone(..)` around the \
                             `{made}` makes a copy that can be changed"
                        ),
                    )
                    .in_module(&source.module));
                }
            }
        }
    }
    Ok(())
}

/// The values of `f` that are a piece on every way to them, and the method
/// that one was made with.
fn pieces(f: &Func) -> HashMap<Value, &'static str> {
    let mut out = HashMap::new();
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Inst::Call {
            dst: Some(d),
            func,
            args,
        } = i
        {
            let made = match without_arena(func, args).0 {
                "rt_list_slice" => "slice",
                "rt_bytes_substr" => "substr",
                "rt_bytes_trim" => "trim",
                // A list of pieces, itself an ordinary one.
                func => {
                    debug_assert!(!makes_piece(func) || func == "rt_bytes_split");
                    continue;
                }
            };
            out.insert(*d, made);
        }
    }
    if out.is_empty() {
        return out;
    }
    // What each edge gives each block parameter.
    let mut given: HashMap<Value, Vec<Value>> = HashMap::new();
    for b in &f.blocks {
        let edges = match &b.term {
            Term::Jump { to, args } => vec![(to, args)],
            Term::Brif {
                then,
                then_args,
                els,
                els_args,
                ..
            } => vec![(then, then_args), (els, els_args)],
            Term::Ret { .. } => Vec::new(),
        };
        for (to, args) in edges {
            for (p, a) in f.block(*to).params.iter().zip(args) {
                given.entry(*p).or_default().push(*a);
            }
        }
    }
    // A loop hands a parameter back to itself, which says nothing.
    loop {
        let mut open = given.iter().filter(|(p, _)| !out.contains_key(p));
        let found = open.find_map(|(p, all)| {
            let mut made = None;
            for a in all.iter().filter(|a| *a != p) {
                made = Some(*out.get(a)?);
            }
            Some((*p, made?))
        });
        let Some((p, made)) = found else {
            return out;
        };
        out.insert(p, made);
    }
}
