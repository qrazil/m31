//! Which types are released in an order that can be seen.
//!
//! When an object goes, what it held goes with it. If no destructor can run
//! on the way, nobody can tell in which order, so such an object frees its
//! parts directly, one function calling the next (src/back/emit_c/types.rs,
//! `free_T`). A type with a destructor, or one that may hold such a type at
//! any depth, is **ordered**: it goes through the queue in runtime/rt.c,
//! which keeps the order of destructors the same everywhere
//! (docs/reference.md §4.4, corpus/core/980).
//! It has nothing to do with OrderedMap, which keeps the insertion order of
//! its keys and is ordered in this sense only if a key or value type is.
//!
//! An interface value may hold every type the program converts to that
//! interface. A module constant is never released, so the tables the
//! compiler lays out for one do not count.

use super::ir::{Inst, IrTy, Module, Rt};

/// With arenas there is one more way to run a destructor: the last reference
/// to ANY object of an arena ends the arena. So an `Arena` counts as holding
/// every type that is built in one, and each of those types as holding an
/// `Arena`. A piece of text in an arena is such an object too, which is why
/// `str` and `bytes` have a place here, behind the types.
pub fn mark(m: &mut Module) {
    let (strs, bytes) = (m.types.len(), m.types.len() + 1);
    let type_of = |t: IrTy| match t {
        IrTy::Ref(Rt::Str) => Some(strs),
        IrTy::Ref(Rt::Bytes) => Some(bytes),
        t => t.type_id().map(|i| i as usize),
    };
    // Against the links, from what is held to what may hold it.
    let mut held_by: Vec<Vec<usize>> = vec![Vec::new(); m.types.len() + 2];
    for (i, t) in m.types.iter().enumerate() {
        let payloads = t.variants.iter().flat_map(|v| &v.payload);
        for ty in t.fields.iter().map(|(_, ty)| ty).chain(payloads) {
            if let Some(part) = type_of(*ty) {
                held_by[part].push(i);
            }
        }
    }
    for f in &m.funcs {
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let Inst::ToIface { dst, src } = inst {
                if let (Some(part), Some(iface)) = (type_of(f.ty_of(*src)), type_of(f.ty_of(*dst)))
                {
                    held_by[part].push(iface);
                }
            }
        }
    }
    if let Some(arena) = m.types.iter().position(|t| t.is_arena()) {
        for part in m.arena_types.iter().filter_map(|t| type_of(*t)) {
            held_by[part].push(arena);
            held_by[arena].push(part);
        }
    }
    let mut ordered = vec![false; held_by.len()];
    let mut todo: Vec<usize> = (0..m.types.len())
        .filter(|&i| m.types[i].destructor.is_some())
        .collect();
    while let Some(i) = todo.pop() {
        if !std::mem::replace(&mut ordered[i], true) {
            todo.append(&mut held_by[i]);
        }
    }
    for (t, ordered) in m.types.iter_mut().zip(ordered) {
        t.ordered = ordered;
    }
}
