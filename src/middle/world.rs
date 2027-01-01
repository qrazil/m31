//! What a function may take for granted about the rest of the program.
//!
//! Numbers and lengths are followed through everything that connects one
//! function to another, each of which has a slot here: a parameter, which
//! can be what any call gives it; a result; a field of a type, for all
//! objects of the type together; and the `int` elements of a class of
//! collections (src/middle/classes.rs).
//!
//! The slots are filled upwards, from nothing: the program starts, and each
//! function that is called is looked at with what is known so far of what it
//! is given, and again when more becomes possible. In the end every store,
//! call and return of the program has been seen with everything that can
//! reach it, so what a slot holds is all there can be.
//!
//! The program is complete here, which is what makes this possible. What the
//! runtime calls by itself -- a method behind an interface, a destructor, a
//! `cmp`, the start of a thread -- is taken to be given anything.

use crate::middle::classes::{fresh, Classes};
use crate::middle::facts::{Facts, Flow, Known, Range};
use crate::middle::ir::{
    without_arena, Inst, IrTy, Module, Rt, StaticObj, StaticSlot, Term, Value,
};
use crate::middle::probe::callback_targets;
use std::collections::{HashMap, VecDeque};

pub struct World<'m> {
    pub m: &'m Module,
    pub classes: Classes,
    index: HashMap<&'m str, usize>,
    /// Where the slots of a function's parameters begin, behind which is its
    /// result, and those of a type's fields; a class's elements come first.
    funcs: Vec<usize>,
    fields: Vec<usize>,
    slots: Vec<Known>,
    /// Whether anything calls the function.
    reached: Vec<bool>,
}

/// How often a slot may grow by what is really there.
const PLAIN_ROUNDS: u8 = 3;

/// Where a slot's ends go after that, so that it comes to an end.
const STEPS: [i64; 8] = [
    i64::MIN,
    -1,
    0,
    63,
    255,
    0xFFFF_FFFF,
    crate::middle::facts::MAX_LEN,
    i64::MAX,
];

impl<'m> World<'m> {
    pub fn of(m: &'m Module, flows: &[Flow]) -> World<'m> {
        let classes = Classes::of(m);
        let mut n = classes.count();
        let mut next = |k: usize| {
            n += k;
            n - k
        };
        let funcs = (m.funcs.iter()).map(|f| next(f.params.len() + 1)).collect();
        let fields = m.types.iter().map(|t| next(t.fields.len())).collect();
        let mut w = World {
            m,
            classes,
            index: (m.funcs.iter().enumerate())
                .map(|(i, f)| (f.name.as_str(), i))
                .collect(),
            funcs,
            fields,
            slots: vec![Known::NOTHING; n],
            reached: vec![false; m.funcs.len()],
        };
        w.start();
        w.fill(flows);
        w
    }

    /// What is there before the program runs.
    fn start(&mut self) {
        // A new object's fields are zero until it is filled.
        for (t, &at) in self.m.types.iter().zip(&self.fields) {
            self.slots[at..at + t.fields.len()].fill(word(0));
        }
        for s in &self.m.statics {
            if let StaticObj::Struct { tid, slots } = s {
                let at = self.fields[*tid as usize];
                for (slot, known) in slots.iter().zip(&mut self.slots[at..]) {
                    *known = known.join(match slot {
                        StaticSlot::Word(x) => word(*x),
                        _ => Known::ANY,
                    });
                }
            }
        }
        let elsewhere = (0..self.classes.count()).filter(|c| self.classes.is_elsewhere(*c));
        for c in elsewhere {
            self.slots[c] = Known::ANY;
        }
        for (fi, f) in self.m.funcs.iter().enumerate() {
            for i in f.blocks.iter().flat_map(|b| &b.insts) {
                let Inst::KConst { dst, idx } = i else {
                    continue;
                };
                let (StaticObj::Array { slots, .. } | StaticObj::List { slots, .. }) =
                    &self.m.statics[*idx as usize]
                else {
                    continue;
                };
                let class = self.classes.value(fi, *dst);
                for s in slots {
                    if let StaticSlot::Word(x) = s {
                        self.slots[class] = self.slots[class].join(word(*x));
                    }
                }
            }
        }
    }

    fn fill(&mut self, flows: &[Flow]) {
        let m = self.m;
        let readers = self.readers();
        let mut grown = vec![0u8; self.slots.len()];
        let mut todo: VecDeque<usize> = VecDeque::new();
        let mut waits = vec![false; m.funcs.len()];
        let given = callback_targets(m);
        for (fi, f) in m.funcs.iter().enumerate() {
            if f.name == "$main" || given.contains(f.name.as_str()) {
                let at = self.funcs[fi];
                self.slots[at..at + f.params.len()].fill(Known::ANY);
                self.reached[fi] = true;
                waits[fi] = true;
                todo.push_back(fi);
            }
        }
        let mut out = Vec::new();
        while let Some(fi) = todo.pop_front() {
            waits[fi] = false;
            let mut wake = |fi: usize| {
                if !std::mem::replace(&mut waits[fi], true) {
                    todo.push_back(fi);
                }
            };
            out.clear();
            self.gives(fi, &Facts::new(fi, &flows[fi], self), &mut out);
            out.sort_unstable_by_key(|(slot, _)| *slot);
            for same in out.chunk_by(|a, b| a.0 == b.0) {
                let slot = same[0].0;
                let new = (same.iter()).fold(Known::NOTHING, |all, (_, k)| all.join(*k));
                let old = self.slots[slot];
                let all = grow(old, new, grown[slot]);
                if all != old {
                    grown[slot] = grown[slot].saturating_add(1);
                    self.slots[slot] = all;
                    for &r in &readers[slot] {
                        if self.reached[r as usize] {
                            wake(r as usize);
                        }
                    }
                }
            }
            for i in m.funcs[fi].blocks.iter().flat_map(|b| &b.insts) {
                if let Inst::Call { func, .. } = i {
                    if let Some(&g) = self.index.get(func.as_str()) {
                        if !std::mem::replace(&mut self.reached[g], true) {
                            wake(g);
                        }
                    }
                }
            }
        }
    }

    /// For each slot, the functions that read it.
    fn readers(&self) -> Vec<Vec<u32>> {
        let mut out: Vec<Vec<u32>> = vec![Vec::new(); self.slots.len()];
        for (fi, f) in self.m.funcs.iter().enumerate() {
            let mut reads = |slot: usize| {
                if out[slot].last() != Some(&(fi as u32)) {
                    out[slot].push(fi as u32);
                }
            };
            (self.funcs[fi]..self.funcs[fi] + f.params.len()).for_each(&mut reads);
            for i in f.blocks.iter().flat_map(|b| &b.insts) {
                match i {
                    Inst::LoadField { dst, tid, idx, .. } if tracked(f.ty_of(*dst)) => {
                        reads(self.field_slot(*tid, *idx));
                    }
                    Inst::Call { dst, func, args } => match self.index.get(func.as_str()) {
                        Some(&g) if dst.is_some() => reads(self.result_slot(g)),
                        Some(_) => {}
                        None => {
                            let (_, args) = without_arena(func, args);
                            for a in args {
                                if numbers(self.m, f.ty_of(*a)) {
                                    reads(self.classes.value(fi, *a));
                                }
                            }
                        }
                    },
                    _ => {}
                }
            }
        }
        out
    }

    /// Everything function `fi` passes on to others: the slot and what.
    fn gives(&self, fi: usize, facts: &Facts, out: &mut Vec<(usize, Known)>) {
        let f = &self.m.funcs[fi];
        for b in &f.blocks {
            for (k, i) in b.insts.iter().enumerate() {
                let at = (b.id.0, k);
                match i {
                    Inst::StoreField { tid, idx, val, .. } if tracked(f.ty_of(*val)) => {
                        out.push((self.field_slot(*tid, *idx), facts.known(*val, at)));
                    }
                    Inst::Call { dst, func, args } => match self.index.get(func.as_str()) {
                        Some(&g) => {
                            for (k, a) in args.iter().enumerate() {
                                if tracked(f.ty_of(*a)) {
                                    out.push((self.funcs[g] + k, facts.known(*a, at)));
                                }
                            }
                        }
                        None => {
                            let (func, args) = without_arena(func, args);
                            let put = match func {
                                "rt_index_set" | "rt_list_insert" | "rt_array_put" => {
                                    Some((args[0], args[2]))
                                }
                                "rt_index_set_at" => Some((args[0], args[4])),
                                "rt_list_push" => Some((args[0], args[1])),
                                "rt_array_new" | "rt_list_repeat" => dst.map(|d| (d, args[1])),
                                _ => None,
                            };
                            if let Some((to, v)) = put {
                                if f.ty_of(v) == IrTy::I64 {
                                    let class = self.classes.value(fi, to);
                                    out.push((class, facts.known(v, at)));
                                }
                            }
                            // A new collection with what another one holds.
                            if let Some(d) = dst {
                                let copy = fresh(func)
                                    && numbers(self.m, f.ty_of(*d))
                                    && !matches!(func, "rt_array_new" | "rt_list_repeat");
                                let from = args.first().filter(|a| numbers(self.m, f.ty_of(**a)));
                                if let (true, Some(a)) = (copy, from) {
                                    let held = self.slots[self.classes.value(fi, *a)];
                                    out.push((self.classes.value(fi, *d), held));
                                }
                            }
                        }
                    },
                    _ => {}
                }
            }
            if let Term::Ret { val: Some(v) } = &b.term {
                if tracked(f.ty_of(*v)) {
                    out.push((self.result_slot(fi), facts.known(*v, (b.id.0, usize::MAX))));
                }
            }
        }
    }

    fn field_slot(&self, tid: u32, idx: u32) -> usize {
        self.fields[tid as usize] + idx as usize
    }

    fn result_slot(&self, fi: usize) -> usize {
        self.funcs[fi] + self.m.funcs[fi].params.len()
    }

    pub fn field(&self, tid: u32, idx: u32) -> Known {
        self.slots[self.field_slot(tid, idx)]
    }

    pub fn param(&self, fi: usize, k: usize) -> Known {
        self.slots[self.funcs[fi] + k]
    }

    /// What a call of `func` gives back, if it is the program's.
    pub fn result(&self, func: &str) -> Option<Known> {
        let g = *self.index.get(func)?;
        Some(if tracked(self.m.funcs[g].ret?) {
            self.slots[self.result_slot(g)]
        } else {
            Known::ANY
        })
    }

    /// The `int` elements of the collection that `v` of function `fi` is.
    pub fn elements(&self, fi: usize, v: Value) -> Range {
        self.slots[self.classes.value(fi, v)].val
    }

    pub fn reached(&self, fi: usize) -> bool {
        self.reached[fi]
    }
}

fn word(w: i64) -> Known {
    Known {
        val: Range::new(w, w),
        len: Range::LEN,
    }
}

/// Whether there is something to know of a value of this type.
fn tracked(t: IrTy) -> bool {
    matches!(t, IrTy::I64 | IrTy::Ref(Rt::Array(_) | Rt::Str))
}

/// Whether this is a collection of `int`.
fn numbers(m: &Module, t: IrTy) -> bool {
    match t {
        IrTy::Ref(Rt::Array(i) | Rt::List(i)) => m.types[i as usize].fields[0].1 == IrTy::I64,
        _ => false,
    }
}

/// `old` and `new` together, in larger steps after some rounds.
fn grow(old: Known, new: Known, grown: u8) -> Known {
    let all = old.join(new);
    if all == old || grown < PLAIN_ROUNDS {
        return all;
    }
    let wide = |old: Range, all: Range| {
        let (mut lo, mut hi) = (all.lo, all.hi);
        if lo < old.lo {
            lo = *STEPS.iter().rfind(|s| **s <= lo).expect("the least int");
        }
        if hi > old.hi {
            hi = *STEPS.iter().find(|s| **s >= hi).expect("the largest int");
        }
        Range::new(lo, hi)
    };
    Known {
        val: wide(old.val, all.val),
        len: wide(old.len, all.len).meet(Range::LEN),
    }
}
