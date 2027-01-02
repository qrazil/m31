//! What a loop over a map has to guard against, once the whole program is
//! known (src/middle/lower/map_loops.rs has the loop itself).
//!
//! If nothing that runs in the loop can write to a map of the same type, no
//! entry moves and none goes: then the runtime need not know of the loop, and
//! the variables need no references of their own, since the map has them.
//! Otherwise `rt_map_enter` and `rt_map_leave` stay, and `rt_map_hold` and
//! `rt_map_drop` become counts.
//!
//! **When unsure, they stay.** What an instruction may write is asked of the
//! types (src/middle/views.rs, `Written`), destructors and everything that is
//! called included.

use super::ir::{Inst, Module, Value};
use super::locks::until_leave;
use super::reach::Types;
use super::views::Written;
use std::collections::{HashMap, HashSet};

/// Before any other pass asks who holds what.
pub fn settle(m: &mut Module) {
    let entered = |i: &Inst| match i {
        Inst::Call {
            dst: Some(took),
            func,
            args,
        } if func == "rt_map_enter" => Some((*took, args[0])),
        _ => None,
    };
    let any = |f: &super::ir::Func| {
        let mut insts = f.blocks.iter().flat_map(|b| &b.insts);
        insts.any(|i| entered(i).is_some())
    };
    if !m.funcs.iter().any(any) {
        return;
    }
    let types = Types::of(m, false);
    let index: HashMap<&str, usize> = (m.funcs.iter().enumerate())
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    let written = Written::of(m, &types, &index);
    // By function, the loops in which no map of the type can change.
    let mut calm: Vec<(usize, HashSet<Value>)> = Vec::new();
    for (fi, f) in m.funcs.iter().enumerate().filter(|(_, f)| any(f)) {
        let mut here = HashSet::new();
        for b in &f.blocks {
            for (k, i) in b.insts.iter().enumerate() {
                let Some((took, map)) = entered(i) else {
                    continue;
                };
                let own = types.held(f.ty_of(map));
                let changed = until_leave(f, b.id.0, k).iter().any(|(b, (from, to))| {
                    let insts = &f.blocks[*b as usize].insts[*from..*to];
                    let writes = |i| types.meet(&written.by(m, &types, f, i, &index), &own);
                    insts.iter().any(writes)
                });
                if !changed {
                    here.insert(took);
                }
            }
        }
        calm.push((fi, here));
    }
    for (fi, calm) in calm {
        settle_func(m, fi, &calm);
    }
}

fn settle_func(m: &mut Module, fi: usize, calm: &HashSet<Value>) {
    let blocks = &mut m.funcs[fi].blocks;
    // A variable handed to another thread takes its reference along.
    let moved: HashSet<Value> = (blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|i| match i {
            Inst::Call { func, args, .. } if func == "rt_map_moved" => Some(args[0]),
            _ => None,
        })
        .collect();
    for (b, spans) in blocks.iter_mut().zip(&mut m.sources[fi].insts) {
        let insts = std::mem::take(&mut b.insts).into_iter();
        let old = insts.zip(std::mem::take(spans));
        for (i, span) in old {
            let new = match &i {
                Inst::Call { dst, func, args } => match func.as_str() {
                    "rt_map_hold" | "rt_map_drop" => {
                        let val = args[0];
                        let counts = !calm.contains(&args[1]) || moved.contains(&val);
                        counts.then_some(match func.as_str() {
                            "rt_map_hold" => Inst::RcInc { val },
                            _ => Inst::RcDec { val },
                        })
                    }
                    "rt_map_moved" => None,
                    "rt_map_leave" if calm.contains(&args[1]) => None,
                    "rt_map_enter" if dst.is_some_and(|took| calm.contains(&took)) => None,
                    _ => Some(i),
                },
                _ => Some(i),
            };
            if let Some(i) = new {
                b.insts.push(i);
                spans.push(span);
            }
        }
    }
}
