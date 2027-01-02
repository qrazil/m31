//! Which names in a program can stand for the same object.
//!
//! Every value that refers to an object that can change is in a class. Two
//! values that may be one object are in one class: an argument and its
//! parameter, a block parameter and what each edge gives it, a result and
//! what is returned. A field of a type is a name like the others, one for
//! all objects of the type. The classes are made by joining, once for the
//! whole program, without a look at the order of things: too large at times,
//! and never too small.
//!
//! An object inside a collection, behind an interface, in a channel or with
//! a function nobody knows is in the class `ELSEWHERE`, whose members can be
//! anything.
//!
//! Two things are asked of a class: what its `int` elements can be
//! (src/middle/world.rs), and whether an object of it can be inside another
//! one, and so be locked along with it (src/middle/locks.rs).

use super::ir::{without_arena, Func, Inst, IrTy, Module, Rt, StaticObj, StaticSlot, Term, Value};
use super::probe::callback_targets;
use std::collections::HashMap;

/// The class of everything that is not followed.
const ELSEWHERE: u32 = 0;

pub struct Classes {
    up: Vec<u32>,
    /// Where the numbers of a function's values begin, and of a type's
    /// fields, and the number of each function's result.
    values: Vec<u32>,
    fields: Vec<u32>,
    results: Vec<u32>,
    /// By class: one of its names is inside another object.
    inside: Vec<bool>,
}

fn followed(t: IrTy) -> bool {
    match t {
        IrTy::Ref(Rt::Str | Rt::Chan(_)) => false,
        IrTy::Ref(_) | IrTy::Iface(_) => true,
        IrTy::I64 | IrTy::F64 | IrTy::I1 | IrTy::Simd | IrTy::Val(_) => false,
    }
}

impl Classes {
    pub fn of(m: &Module) -> Classes {
        let mut n = 1;
        let mut next = |k: usize| {
            let at = n;
            n += k as u32;
            at
        };
        let values = m.funcs.iter().map(|f| next(f.types.len())).collect();
        let fields = m.types.iter().map(|t| next(t.fields.len())).collect();
        let results = m.funcs.iter().map(|_| next(1)).collect();
        let mut c = Classes {
            up: (0..n).collect(),
            values,
            fields,
            results,
            inside: vec![false; n as usize],
        };
        let index: HashMap<&str, usize> = (m.funcs.iter().enumerate())
            .map(|(i, f)| (f.name.as_str(), i))
            .collect();
        // Called by the runtime or through a method table.
        for name in callback_targets(m) {
            if let Some(&fi) = index.get(name) {
                for p in &m.funcs[fi].params {
                    if followed(m.funcs[fi].ty_of(*p)) {
                        c.join(c.values[fi] + p.0, ELSEWHERE);
                    }
                }
                c.join(c.results[fi], ELSEWHERE);
            }
        }
        for s in &m.statics {
            if let StaticObj::Struct { tid, slots } = s {
                for (k, slot) in slots.iter().enumerate() {
                    if matches!(slot, StaticSlot::Obj(_)) {
                        c.join(c.fields[*tid as usize] + k as u32, ELSEWHERE);
                    }
                }
            }
        }
        for (fi, f) in m.funcs.iter().enumerate() {
            c.function(m, fi, f, &index);
        }
        for at in 0..n {
            let top = c.top(at);
            c.up[at as usize] = top;
        }
        c.inside[c.up[ELSEWHERE as usize] as usize] = true;
        for (t, &first) in m.types.iter().zip(&c.fields) {
            for k in 0..t.fields.len() as u32 {
                c.inside[c.up[(first + k) as usize] as usize] = true;
            }
        }
        c
    }

    fn top(&mut self, mut x: u32) -> u32 {
        while self.up[x as usize] != x {
            let above = self.up[self.up[x as usize] as usize];
            self.up[x as usize] = above;
            x = above;
        }
        x
    }

    fn join(&mut self, a: u32, b: u32) {
        let (a, b) = (self.top(a), self.top(b));
        // The smaller number stays, so `ELSEWHERE` does.
        let (low, high) = (a.min(b), a.max(b));
        self.up[high as usize] = low;
    }

    fn function(&mut self, m: &Module, fi: usize, f: &Func, index: &HashMap<&str, usize>) {
        let base = self.values[fi];
        let at = |v: Value| base + v.0;
        let is = |v: &Value| followed(f.ty_of(*v));
        for b in &f.blocks {
            for i in &b.insts {
                match i {
                    Inst::LoadField { dst, tid, idx, .. } if is(dst) => {
                        self.join(at(*dst), self.fields[*tid as usize] + idx);
                    }
                    Inst::StoreField { tid, idx, val, .. } if is(val) => {
                        self.join(at(*val), self.fields[*tid as usize] + idx);
                    }
                    Inst::KConst { .. }
                    | Inst::LoadField { .. }
                    | Inst::StoreField { .. }
                    | Inst::RcInc { .. }
                    | Inst::RcDec { .. }
                    | Inst::StackEnd { .. }
                    | Inst::EnumTag { .. }
                    | Inst::EnumTake { .. }
                    | Inst::Alloc { .. } => {}
                    Inst::Spawn { func, args } => {
                        let g = index[func.as_str()];
                        for (a, p) in args.iter().zip(&m.funcs[g].params) {
                            if is(a) {
                                self.join(at(*a), self.values[g] + p.0);
                            }
                        }
                    }
                    Inst::Call { dst, func, args } => match index.get(func.as_str()) {
                        Some(&g) => {
                            for (a, p) in args.iter().zip(&m.funcs[g].params) {
                                if is(a) {
                                    self.join(at(*a), self.values[g] + p.0);
                                }
                            }
                            if let Some(d) = dst.filter(is) {
                                self.join(at(d), self.results[g]);
                            }
                        }
                        None => self.runtime(f, &at, (*dst, func, args)),
                    },
                    // An object as an argument, a payload or an interface
                    // value, or one that comes back out.
                    other => {
                        for d in super::loops::inst_dsts(other) {
                            let made =
                                matches!(other, Inst::EnumPack { .. } | Inst::EnumClone { .. });
                            if is(&d) && !made {
                                self.join(at(d), ELSEWHERE);
                            }
                        }
                        super::loops::inst_uses_mut(&mut other.clone(), |u| {
                            if is(u) {
                                self.join(at(*u), ELSEWHERE);
                            }
                        });
                    }
                }
            }
            let mut edge = |to: super::ir::BlockId, args: &[Value]| {
                for (p, a) in f.blocks[to.0 as usize].params.iter().zip(args) {
                    if is(a) {
                        self.join(at(*p), at(*a));
                    }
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
                Term::Ret { val: Some(v) } if is(v) => self.join(at(*v), self.results[fi]),
                Term::Ret { .. } => {}
            }
        }
    }

    fn runtime(
        &mut self,
        f: &Func,
        at: &dyn Fn(Value) -> u32,
        (dst, func, args): (Option<Value>, &str, &[Value]),
    ) {
        let is = |v: &Value| followed(f.ty_of(*v));
        let (func, args) = without_arena(func, args);
        if let Some(d) = dst.filter(is) {
            match func {
                "rt_view" | "rt_snapshot" => self.join(at(d), at(args[0])),
                // A piece has no elements but its source's, and is locked
                // together with it. The parts of a `split` are in a list.
                "rt_list_slice" | "rt_bytes_substr" | "rt_bytes_trim" => {
                    self.join(at(d), at(args[0]))
                }
                _ if fresh(func) => {}
                _ => self.join(at(d), ELSEWHERE),
            }
        }
        let first = KEEPS_FIRST.contains(&func);
        for (k, a) in args.iter().enumerate() {
            if is(a) && !(k == 0 && first) {
                self.join(at(*a), ELSEWHERE);
            }
        }
    }

    /// The class of value `v` of function `fi`.
    pub fn value(&self, fi: usize, v: Value) -> usize {
        self.up[(self.values[fi] + v.0) as usize] as usize
    }

    pub fn is_elsewhere(&self, class: usize) -> bool {
        class == ELSEWHERE as usize
    }

    /// Whether an object of the class may be inside another one.
    pub fn is_inside(&self, class: usize) -> bool {
        self.inside[class]
    }

    pub fn count(&self) -> usize {
        self.up.len()
    }
}

/// Whether what a runtime function gives back is a new object.
pub fn fresh(func: &str) -> bool {
    matches!(
        func,
        "rt_array_new"
            | "rt_array_blank"
            | "rt_list_new"
            | "rt_list_repeat"
            | "rt_clone"
            | "rt_seq_clone"
            | "rt_seq_slice"
            | "rt_map_new"
            | "rt_map_clone"
            | "rt_bytes_new"
            | "rt_bytes_fill"
            | "rt_bytes_clone"
            | "rt_bytes_repeat"
            | "rt_bytes_join"
            | "rt_bytes_case"
            | "rt_str_to_bytes"
    )
}

/// The functions of the runtime that only look at or change their first
/// argument: they do not keep it, and put nothing in but their other
/// arguments. (A piece does keep it, and is in its class.) What an `int` one
/// puts in, src/middle/world.rs has to know (`gives`). With any other function
/// the object is `ELSEWHERE`, and can be anything from there on.
pub const KEEPS_FIRST: &[&str] = &[
    "rt_arena_hold",
    "rt_arena_unhold",
    "rt_array_put",
    "rt_bytes_case",
    "rt_bytes_clear",
    "rt_bytes_clone",
    "rt_bytes_data_addr",
    "rt_bytes_drop_front",
    "rt_bytes_ends_with",
    "rt_bytes_eq",
    "rt_bytes_extend",
    "rt_bytes_extend_str",
    "rt_bytes_find",
    "rt_bytes_get",
    "rt_bytes_get_at",
    "rt_bytes_hex",
    "rt_bytes_join",
    "rt_bytes_len",
    "rt_bytes_pop",
    "rt_bytes_push",
    "rt_bytes_repeat",
    "rt_bytes_room",
    "rt_bytes_set",
    "rt_bytes_set_at",
    "rt_bytes_starts_with",
    "rt_bytes_substr",
    "rt_bytes_to_text",
    "rt_bytes_trim",
    "rt_bytes_truncate",
    "rt_bytes_utf8",
    "rt_check_mutable",
    "rt_check_mutable_known_m",
    "rt_check_unique",
    "rt_clone",
    "rt_entry_at",
    "rt_flat_at",
    "rt_flat_clear",
    "rt_flat_done",
    "rt_flat_len",
    "rt_flat_pop",
    "rt_flat_push",
    "rt_flat_put",
    "rt_flat_reserve",
    "rt_flat_reverse",
    "rt_flat_set",
    "rt_flat_slice",
    "rt_flat_sort",
    "rt_flat_truncate",
    "rt_flat_use",
    "rt_freeze_enter",
    "rt_freeze_leave",
    "rt_has_slot",
    "rt_hw_forever",
    "rt_hw_receive",
    "rt_hw_send",
    "rt_index_get",
    "rt_index_get_at",
    "rt_index_set",
    "rt_index_set_at",
    "rt_is_mutable",
    "rt_key_at",
    "rt_len",
    "rt_len_of",
    "rt_list_clear",
    "rt_list_insert",
    "rt_list_pop",
    "rt_list_push",
    "rt_list_remove_at",
    "rt_list_room",
    "rt_list_slice",
    "rt_map_clear",
    "rt_map_clone",
    "rt_map_end",
    "rt_map_enter",
    "rt_map_find",
    "rt_map_has",
    "rt_map_key_at",
    "rt_map_keys",
    "rt_map_leave",
    "rt_map_len",
    "rt_map_next",
    "rt_map_remove",
    "rt_map_set",
    "rt_map_slots",
    "rt_map_val_at",
    "rt_map_values",
    "rt_put_text",
    "rt_put_word",
    "rt_seq_clone",
    "rt_seq_contains",
    "rt_seq_data_addr",
    "rt_seq_index_of",
    "rt_seq_reverse",
    "rt_seq_slice",
    "rt_snapshot",
    "rt_sort_float",
    "rt_sort_int",
    "rt_sort_obj",
    "rt_sort_str",
    "rt_stack_drop",
    "rt_stack_freeze",
    "rt_stack_room",
    "rt_view",
];
