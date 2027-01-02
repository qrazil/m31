//! Which objects can be locked where, which is what `rt_check_mutable` and
//! every store into a collection test for.
//!
//! An object is locked for good if it is part of a module constant, has been
//! frozen (`rt_snapshot`), or is a piece of a list or of bytes. It is locked for a while between an
//! `rt_freeze_enter` and its `rt_freeze_leave`: a `const` block, or a call
//! with a `const` argument (src/middle/views.rs). Then it is locked for the
//! code in between and for every function that may run because of it, and
//! for nothing else: another thread cannot have the object, since an object
//! that can change crosses threads only by moving. So each function gets
//! the types of the objects that may be locked while it runs.
//!
//! A lock reaches everything inside the object. An object that is inside no
//! other one (src/middle/classes.rs) is only locked by one of its own names.

use super::classes::Classes;
use super::ir::{without_arena, Func, Inst, IrTy, Module, Value};
use super::keeps::{calls_reserved, makes_piece};
use super::probe::callback_targets;
use super::reach::{Set, Types};
use std::collections::HashMap;

/// A part of a function: for each block, from which instruction to which.
pub(super) type Part = HashMap<u32, (usize, usize)>;

pub struct Locks {
    types: Types,
    /// The types of what is locked for good, and the classes it is in.
    forever: Set,
    forever_class: Vec<bool>,
    /// The classes of what is locked for a while.
    brief_class: Vec<bool>,
    /// By function: the types of what may be locked all the time it runs,
    /// and in parts of it.
    during: Vec<Set>,
    parts: Vec<Vec<(Part, Set)>>,
}

impl Locks {
    pub fn of(m: &Module, classes: &Classes) -> Locks {
        let n = m.funcs.len();
        let mut l = Locks {
            types: Types::of(m, false),
            forever: Set::default(),
            forever_class: vec![false; classes.count()],
            brief_class: vec![false; classes.count()],
            during: vec![Set::default(); n],
            parts: vec![Vec::new(); n],
        };
        // Everything that is ever locked, for the methods the runtime calls.
        let mut all = Set::default();
        for (fi, f) in m.funcs.iter().enumerate() {
            for b in &f.blocks {
                for (k, i) in b.insts.iter().enumerate() {
                    let (obj, func) = match i {
                        Inst::KConst { dst, .. } => (*dst, "rt_snapshot"),
                        Inst::Call { func, args, .. } => match without_arena(func, args) {
                            (func, [obj, ..]) => (*obj, func),
                            _ => continue,
                        },
                        _ => continue,
                    };
                    let class = classes.value(fi, obj);
                    match func {
                        "rt_snapshot" | "rt_stack_freeze" => {
                            l.forever_class[class] = true;
                            let held = l.types.reach(f.ty_of(obj));
                            l.forever.join(&held);
                        }
                        // What it gives back is read-only. That one is of the
                        // argument's class, or in a list, and the class does
                        // not tell a piece from its source.
                        func if makes_piece(func) => {
                            l.forever_class[class] = true;
                            l.forever.join(&l.types.held(f.ty_of(obj)));
                        }
                        "rt_freeze_enter" => {
                            l.brief_class[class] = true;
                            let held = l.types.reach(f.ty_of(obj));
                            all.join(&held);
                            l.parts[fi].push((until_leave(f, b.id.0, k), held));
                        }
                        // The runtime marks the collection while it calls
                        // the program's own `cmp`, `eq` or `hash`.
                        func if calls_reserved(func) => {
                            l.brief_class[class] = true;
                            all.join(&l.types.held(f.ty_of(obj)));
                        }
                        _ => {}
                    }
                }
            }
        }
        l.spread(m, &all);
        l
    }

    /// Hand each function's locks on to what it calls.
    fn spread(&mut self, m: &Module, all: &Set) {
        let index: HashMap<&str, usize> = (m.funcs.iter().enumerate())
            .map(|(i, f)| (f.name.as_str(), i))
            .collect();
        let mut behind: Vec<Vec<usize>> = vec![Vec::new(); m.iface_slots.len()];
        for t in &m.types {
            for (s, name) in t.vtable.iter().enumerate() {
                behind[s].extend(name.as_ref().and_then(|n| index.get(n.as_str())));
            }
        }
        let called = |i: &Inst| -> Vec<usize> {
            match i {
                Inst::Call { func, .. } | Inst::Spawn { func, .. } => {
                    index.get(func.as_str()).copied().into_iter().collect()
                }
                Inst::CallIface { slot, .. } => behind[*slot as usize].clone(),
                _ => Vec::new(),
            }
        };
        let methods: Vec<usize> = behind.iter().flatten().copied().collect();
        let mut todo = Vec::new();
        // Destructors and comparisons may run at any time. A method behind
        // an interface is in the list too, and its calls are all known.
        for name in callback_targets(m) {
            if let Some(&g) = index.get(name).filter(|g| !methods.contains(g)) {
                if self.during[g].join(all) {
                    todo.push(g);
                }
            }
        }
        let calls: Vec<Vec<usize>> = (m.funcs.iter())
            .map(|f| {
                let insts = f.blocks.iter().flat_map(|b| &b.insts);
                let mut to: Vec<usize> = insts.flat_map(called).collect();
                to.sort_unstable();
                to.dedup();
                to
            })
            .collect();
        for (f, parts) in m.funcs.iter().zip(&self.parts) {
            for (part, held) in parts {
                for (b, (from, to)) in part {
                    let insts = &f.blocks[*b as usize].insts;
                    for g in insts[*from..*to].iter().flat_map(called) {
                        if self.during[g].join(held) {
                            todo.push(g);
                        }
                    }
                }
            }
        }
        while let Some(f) = todo.pop() {
            let held = self.during[f].clone();
            for &g in &calls[f] {
                if self.during[g].join(&held) {
                    todo.push(g);
                }
            }
        }
    }

    /// Whether the object of type `t` that value `v` of function `fi`
    /// stands for may be locked at instruction `k` of block `b`.
    pub fn may_hold(
        &self,
        classes: &Classes,
        (fi, b, k): (usize, u32, usize),
        v: Value,
        t: IrTy,
    ) -> bool {
        let class = classes.value(fi, v);
        let inside = classes.is_inside(class);
        let held = self.types.held(t);
        // For an object inside another one only its type is known.
        if inside && self.types.meet(&held, &self.forever) || !inside && self.forever_class[class] {
            return true;
        }
        if !inside && !self.brief_class[class] {
            return false;
        }
        let here = |part: &Part| {
            part.get(&b)
                .is_some_and(|(from, to)| (*from..*to).contains(&k))
        };
        self.types.meet(&held, &self.during[fi])
            || (self.parts[fi].iter())
                .any(|(part, locked)| here(part) && self.types.meet(&held, locked))
    }
}

/// Everything that can run after the `rt_freeze_enter` at `k` of block `b`
/// and before the `rt_freeze_leave` that ends it, or the same between
/// `rt_map_enter` and `rt_map_leave`.
pub(super) fn until_leave(f: &Func, b: u32, k: usize) -> Part {
    let insts = |b: u32| &f.blocks[b as usize].insts;
    let Inst::Call { dst: took, .. } = &insts(b)[k] else {
        unreachable!("the lock is a call");
    };
    let end = |b: u32, from: usize| {
        let leave = |i: &Inst| {
            matches!(i, Inst::Call { func, args, .. }
                if matches!(func.as_str(), "rt_freeze_leave" | "rt_map_leave") && args.get(1).copied() == *took)
        };
        insts(b)[from..].iter().position(leave).map(|n| from + n)
    };
    let mut part = Part::new();
    let mut todo = vec![(b, k + 1)];
    while let Some((b, from)) = todo.pop() {
        if part.get(&b).is_some_and(|(seen, _)| *seen <= from) {
            continue;
        }
        let stop = end(b, from);
        let to = stop.unwrap_or(insts(b).len());
        let all = part.entry(b).or_insert((from, to));
        *all = (from.min(all.0), to.max(all.1));
        if stop.is_none() {
            let next = super::loops::successors(&f.blocks[b as usize].term);
            todo.extend(next.iter().map(|b| (b.0, 0)));
        }
    }
    part
}
