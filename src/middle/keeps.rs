//! "May the callee keep this?" -- for every parameter and every value of a
//! lowered program, whether the object may still be referred to once the
//! function that holds it has returned.
//!
//! One answer, used in several places: the loop check asks it about
//! callbacks (src/middle/lower/loops.rs), and `stack(..)` and `FlatList` ask
//! it about the objects they hand out. **When unsure, the answer is "may be
//! kept"**: a wrong yes refuses a program, a wrong no is a use after the end.
//!
//! It runs on the IR as the lowering leaves it, BEFORE the loop passes of
//! `lower_program`: those read a collection through a raw address, and a
//! value loaded from one could not be traced to the collection any more.
//! (`rt_seq_data_addr` is unknown here, so the answer after them would be
//! "may be kept" for every such collection: useless, not wrong.)
//!
//! Method: one set of bits per value, and one edge per place where what
//! happens to one value happens to another (a field read from an object, a
//! value stored in an object, an argument and the callee's parameter). Bits
//! are only ever added, so following the edges until nothing changes ends,
//! recursion included. Order inside a function is ignored.
//!
//! The same walk also says whether an object may be CHANGED, which is the
//! other half of what `const` promises (src/middle/views.rs). `Keeps::views`
//! asks both questions about the references that matter there only: text, a
//! number and a `const type` never change, so anybody may keep one.
//! `Keeps::stack` asks how long an object lives, about the types `stack(..)`
//! builds only (src/middle/stack.rs).

use std::collections::HashMap;

use super::ir::{
    arena_call, plain_call, room_call, without_arena, Func, Inst, IrTy, Module, NativeParam, Place,
    Term, TypeDef, Value, IN_ROOM,
};
use super::reach::{Set, Types};

/// What may happen to one object, as seen from the function that holds it.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Fate(u16);

const KEPT: u16 = 1;
const KEPT_IN: u16 = 2;
const RET: u16 = 4;
const RET_IN: u16 = 8;
const STORED: u16 = 16;
const STORED_IN: u16 = 32;
const CHANGED: u16 = 64;
const CHANGED_IN: u16 = 128;
const CALLED: u16 = 256;
const DROPPED: u16 = 512;
const ALL: u16 = 1023;

#[allow(dead_code)] // `FlatList` needs the rest
impl Fate {
    /// The object itself may be referred to after the function returned, by
    /// something other than the function's result: stored in an object the
    /// function did not make, sent, spawned with, given to C.
    pub fn kept(self) -> bool {
        self.0 & KEPT != 0
    }

    /// The same for anything reached through the object (implied by `kept`).
    /// A `stack(..)` that builds nested objects has to ask this one: a callee
    /// that stores `p.child` keeps the child and not `p`.
    pub fn kept_inside(self) -> bool {
        self.0 & KEPT_IN != 0
    }

    /// The function's result may be this object, or hold it.
    pub fn returned(self) -> bool {
        self.0 & RET != 0
    }

    /// The result may be, or hold, something reached through this object.
    pub fn returned_inside(self) -> bool {
        self.0 & RET_IN != 0
    }

    /// Some object that can be changed later may refer to it, even one that
    /// does not outlive the function (implied by `kept`). Being captured by
    /// a lambda, or wrapped in an enum, counts only when that lambda or enum
    /// is stored itself: neither can be changed, so neither can be made to
    /// point at something younger.
    pub fn stored(self) -> bool {
        self.0 & STORED != 0
    }

    /// The object itself may be changed: a field, an element, its length.
    pub fn changed(self) -> bool {
        self.0 & CHANGED != 0
    }

    /// Something reached through the object may be changed.
    pub fn changed_inside(self) -> bool {
        self.0 & CHANGED_IN != 0
    }

    /// A lambda reached through the object may be called that changes what
    /// it captured. Kept apart from `changed_inside`, because the variables
    /// the same lambda only reads are not changed by it.
    pub fn changed_by_call(self) -> bool {
        self.0 & CALLED != 0
    }

    /// Something reached through the object may be released, and a
    /// destructor change something it refers to.
    pub fn changed_by_drop(self) -> bool {
        self.0 & DROPPED != 0
    }

    /// The same for anything reached through the object.
    pub fn stored_inside(self) -> bool {
        self.0 & STORED_IN != 0
    }

    fn close(b: u16) -> u16 {
        let mut b = b;
        if b & KEPT != 0 {
            b |= KEPT_IN | STORED;
        }
        if b & KEPT_IN != 0 {
            b |= STORED_IN;
        }
        if b & RET != 0 {
            b |= RET_IN;
        }
        if b & STORED != 0 {
            b |= STORED_IN;
        }
        b
    }
}

impl std::fmt::Debug for Fate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = [
            (KEPT, "kept"),
            (KEPT_IN, "kept inside"),
            (RET, "returned"),
            (RET_IN, "returned inside"),
            (STORED, "stored"),
            (STORED_IN, "stored inside"),
            (CHANGED, "changed"),
            (CHANGED_IN, "changed inside"),
            (CALLED, "changed by a call"),
            (DROPPED, "changed by a release"),
        ];
        let on: Vec<&str> = names
            .iter()
            .filter(|(b, _)| self.0 & b != 0)
            .map(|(_, n)| *n)
            .collect();
        write!(f, "[{}]", on.join(", "))
    }
}

/// How the bits of one value reach another.
#[derive(Clone, Copy)]
enum Via {
    /// The same object under another name.
    Same,
    /// The first was read out of the second: what happens to it happens to
    /// something inside the second.
    ReadFrom,
    /// The first is a new collection with what the second holds: changing
    /// its length or its order changes nothing else.
    CopyOf,
    /// The second was put into the first.
    PutIn,
    /// The second was put into the first, or is the first.
    MayBe,
    /// The second was captured by the first, a lambda. What the lambda does
    /// to it is known exactly: see `CaptureUse`.
    Captured,
    /// The first is a captured variable, read out of the second inside the
    /// lambda's body.
    ReadCapture,
    /// The first is that variable, the second stands for the capture in
    /// every lambda made at the same place.
    CaptureUse,
    /// The first is a destructor's receiver, the second something whose
    /// release may run it.
    Drops,
    /// The first is a callee's parameter, the second the argument. What the
    /// callee returns is the caller's business: see `Graph::returns`.
    Argument,
}

impl Via {
    fn carry(self, b: u16) -> u16 {
        let pair = |b: u16, to: u16| {
            let mut out = 0;
            for p in [KEPT, RET, STORED] {
                if b & (p | p << 1) != 0 {
                    out |= p * to;
                }
            }
            out
        };
        let when = |on: bool, out: u16| if on { out } else { 0 };
        let (own, inside) = (b & CHANGED != 0, b & CHANGED_IN != 0);
        let hidden = b & (CALLED | DROPPED);
        match self {
            Via::Same => b,
            Via::ReadFrom => pair(b, 2) | when(own || inside, CHANGED_IN) | hidden,
            Via::CopyOf => pair(b, 2) | when(inside, CHANGED_IN) | hidden,
            Via::PutIn => pair(b, 1) | when(inside, CHANGED | CHANGED_IN) | hidden,
            Via::MayBe => {
                let whole = when(inside, CHANGED | CHANGED_IN);
                pair(b, 1) | when(own, CHANGED) | whole | hidden
            }
            Via::Captured => pair(b, 1) | when(inside, CHANGED | CHANGED_IN) | (b & DROPPED),
            Via::ReadCapture => pair(b, 2) | when(own || inside, CALLED) | hidden,
            Via::CaptureUse => b & (CHANGED | CHANGED_IN | CALLED | DROPPED),
            Via::Drops => when(b & (CHANGED_IN | CALLED | DROPPED) != 0, DROPPED),
            Via::Argument => b & !(RET | RET_IN),
        }
    }
}

/// Whether a value of this shape is, or can hold, a reference to an object.
/// Every shape is named, so a new one cannot be left out unnoticed.
fn holds_object(t: IrTy) -> bool {
    match t {
        IrTy::Ref(_) | IrTy::Iface(_) | IrTy::Val(_) => true,
        IrTy::I64 | IrTy::F64 | IrTy::I1 | IrTy::Simd => false,
    }
}

/// What a runtime function does with the references it is given.
enum Runtime {
    /// Looks at them during the call. A reference it gives back may be, or
    /// point into, one of them (a text that is a piece of another).
    Reads,
    /// Gives back something that was inside the first.
    Takes,
    /// Gives back a new collection holding what the first holds.
    Copies,
    /// Gives back a new collection holding the arguments themselves.
    Fills,
    /// Puts the arguments from this position on into the first.
    Puts(usize),
    /// Moves what the last argument holds into the first, a flat collection. The
    /// argument itself stays where it is and is never used again.
    Moves,
    /// Not known.
    Keeps,
}

/// By the name the IR uses. An operation on interface values has the same
/// name here as on any other; the emitter picks the C function that moves
/// two words, `rt_list_push2` (src/back/emit_c/inst.rs, `runtime_name`), and
/// adds the element's type behind the arguments, so no position moves.
fn runtime(func: &str) -> Runtime {
    match func {
        // A channel is never `Made::Here`: what is sent is kept.
        "rt_list_push" | "rt_map_set" | "rt_chan_send" => Runtime::Puts(1),
        "rt_list_insert" | "rt_array_put" | "rt_index_set" => Runtime::Puts(2),
        "rt_flat_push" | "rt_flat_put" | "rt_flat_set" => Runtime::Moves,
        "rt_index_get" | "rt_list_pop" | "rt_list_remove_at" | "rt_chan_recv"
        | "rt_flat_at" | "rt_flat_pop" | "rt_entry_at" | "rt_key_at" | "rt_map_key_at"
        | "rt_map_val_at" => Runtime::Takes,
        "rt_seq_clone" | "rt_map_clone" | "rt_clone" | "rt_map_keys" | "rt_map_values"
        | "rt_flat_slice" => Runtime::Copies,
        "rt_array_new" | "rt_list_repeat" => Runtime::Fills,
        // A piece holds what it was cut from (rt.h, StrPiece and RtPieces).
        "rt_str_substr" | "rt_str_split" | "rt_str_trim" => Runtime::Fills,
        _ if makes_piece(func) => Runtime::Fills,
        // Copies deeply, or freezes in place and gives back the same object.
        // `rt_view` gives the same object back, and stands only where nothing
        // changes, keeps or returns it (src/middle/views.rs, `view_locals`).
        "rt_snapshot" | "rt_view" | super::prove::MUTABLE_KNOWN => Runtime::Reads,
        // The list of objects `rt_freeze_enter` gives back ends with the
        // block, on every way out of it.
        "rt_freeze_enter" | "rt_freeze_leave" | "rt_check_mutable" | "rt_is_mutable"
        | "rt_check_unique" | "rt_hw_forever" | "rt_hw_send" | "rt_hw_receive" | "rt_panic"
        | "rt_print_str" | "rt_len" | "rt_len_of" | "rt_list_new" | "rt_array_blank"
        | "rt_list_clear" | "rt_map_new" | "rt_map_find" | "rt_map_has" | "rt_map_remove" | "rt_map_len"
        | "rt_map_clear" | "rt_seq_slice" | "rt_seq_reverse" | "rt_seq_contains"
        | "rt_seq_index_of" | "rt_sort_int" | "rt_sort_float" | "rt_sort_str" | "rt_sort_obj"
        | "rt_chan_new" | "rt_chan_close" | "rt_concat" | "rt_arena_new" | "rt_arena_hold"
        | "rt_arena_unhold" | "rt_stack_drop" | "rt_stack_freeze" | "rt_stack_room"
        | "rt_flat_array" | "rt_flat_reverse" | "rt_flat_new" | "rt_flat_len" | "rt_flat_clear"
        | "rt_flat_truncate" | "rt_flat_reserve" | "rt_flat_sort" | "rt_flat_use"
        | "rt_flat_done" | "rt_map_end" | "rt_map_next" | "rt_map_enter" | "rt_map_leave"
        // Only until src/middle/map_loops.rs has been over the program.
        | "rt_map_hold" | "rt_map_drop" | "rt_map_moved" => Runtime::Reads,
        // Text and bytes, one by one: a raw address (`rt_str_data_addr`)
        // says nothing about the object it came from, and is not here.
        "rt_list_put"
        | "rt_list_room"
        | "rt_map_slots"
        | "rt_has_slot"
        | "rt_put_word"
        | "rt_put_text"
        | "rt_bytes_room"
        | "rt_bytes_to_text"
        | "rt_str_byte_at"
        | "rt_str_case"
        | "rt_str_clone"
        | "rt_str_ends_with"
        | "rt_str_eq"
        | "rt_str_find"
        | "rt_str_find_from"
        | "rt_str_join"
        | "rt_str_parse_int"
        | "rt_str_repeat"
        | "rt_str_starts_with"
        | "rt_str_to_bytes"
        | "rt_str_word_at"
        | "rt_bytes_case"
        | "rt_bytes_clear"
        | "rt_bytes_clone"
        | "rt_bytes_drop_front"
        | "rt_bytes_ends_with"
        | "rt_bytes_eq"
        | "rt_bytes_extend"
        | "rt_bytes_extend_str"
        | "rt_bytes_fill"
        | "rt_bytes_find"
        | "rt_bytes_get"
        | "rt_bytes_hex"
        | "rt_bytes_join"
        | "rt_bytes_len"
        | "rt_bytes_new"
        | "rt_bytes_pop"
        | "rt_bytes_push"
        | "rt_bytes_repeat"
        | "rt_bytes_set"
        | "rt_bytes_starts_with"
        | "rt_bytes_truncate"
        | "rt_bytes_utf8" => Runtime::Reads,
        _ => Runtime::Keeps,
    }
}

/// Whether a runtime function gives back a piece of its first argument, or a
/// list of them, and the argument is something that can change.
pub fn makes_piece(func: &str) -> bool {
    matches!(
        func,
        "rt_list_slice" | "rt_bytes_substr" | "rt_bytes_trim" | "rt_bytes_split"
    )
}

/// A `prim` that is work of the runtime on collections and text, and not a
/// call that leaves it.
pub fn is_own(func: &str) -> bool {
    matches!(
        func,
        "rt_list_put"
            | "rt_list_room"
            | "rt_list_take"
            | "rt_map_take"
            | "rt_map_slots"
            | "rt_has_slot"
            | "rt_entry_at"
            | "rt_key_at"
            | "rt_put_word"
            | "rt_put_text"
            | "rt_bytes_room"
            | "rt_bytes_to_text"
    )
}

/// Whether nothing is known of a function that is not the program's.
pub fn unknown(func: &str) -> bool {
    matches!(runtime(func), Runtime::Keeps)
}

/// Whether a runtime function gives back only what its first argument holds,
/// or a new collection of that: never the argument itself.
pub fn gives_parts(func: &str) -> bool {
    matches!(runtime(func), Runtime::Takes | Runtime::Copies)
}

/// Whether a runtime function only looks at its argument `k` during the call:
/// it makes no reference to that object that stays anywhere.
pub fn only_looks(func: &str, k: usize) -> bool {
    match runtime(func) {
        Runtime::Reads => !matches!(func, "rt_snapshot" | "rt_check_unique" | "rt_hw_send"),
        Runtime::Takes | Runtime::Copies => true,
        Runtime::Puts(n) => k < n,
        Runtime::Moves => k == 0,
        Runtime::Fills | Runtime::Keeps => false,
    }
}

/// Whether a runtime function changes its first argument.
pub fn changes_first(func: &str) -> bool {
    matches!(
        func,
        "rt_list_push"
            | "rt_list_insert"
            | "rt_list_pop"
            | "rt_list_remove_at"
            | "rt_list_clear"
            | "rt_array_put"
            | "rt_index_set"
            | "rt_map_set"
            | "rt_map_remove"
            | "rt_map_clear"
            | "rt_seq_reverse"
            | "rt_sort_int"
            | "rt_sort_float"
            | "rt_sort_str"
            | "rt_sort_obj"
            | "rt_flat_push"
            | "rt_flat_put"
            | "rt_flat_reverse"
            | "rt_flat_pop"
            | "rt_flat_set"
            | "rt_flat_clear"
            | "rt_flat_truncate"
            | "rt_flat_reserve"
            | "rt_flat_sort"
            | "rt_bytes_clear"
            | "rt_bytes_drop_front"
            | "rt_bytes_extend"
            | "rt_bytes_extend_str"
            | "rt_bytes_pop"
            | "rt_bytes_push"
            | "rt_bytes_set"
            | "rt_bytes_truncate"
            | "rt_bytes_room"
            | "rt_bytes_to_text"
            | "rt_list_put"
            | "rt_list_room"
            | "rt_put_word"
            | "rt_put_text"
    )
}

/// The arguments a `prim` of the standard library writes into: those its C
/// function gives to `rt_check_mutable` or fills through another function
/// that does. It keeps none of them. `None`: not in this list, so it may do
/// anything.
pub fn prim_writes(func: &str) -> Option<&'static [usize]> {
    Some(match func {
        "rt_write" | "rt_bind" | "rt_connect" | "rt_proc_start" | "rt_proc_start_fds"
        | "rt_proc_start_pty" => &[],
        "rt_args" | "rt_clock" | "rt_env_map" | "rt_getcwd" | "rt_pipe" => &[0],
        "rt_entropy" | "rt_env" | "rt_fstat" | "rt_listdir" | "rt_read" | "rt_readlink"
        | "rt_tcget" | "rt_winsize" => &[1],
        "rt_read_chunk" | "rt_stat" | "rt_poll" => &[2],
        "rt_pty_open" => &[0, 1],
        "rt_accept" => &[1, 2],
        "rt_sockname" => &[2, 3],
        "rt_resolve" => &[3, 4],
        _ => return None,
    })
}

/// Runtime functions that may call a type's own `cmp`, `hash` or `eq`. The
/// two searches and the map's clone do not today; counting them costs little.
pub(super) fn calls_reserved(func: &str) -> bool {
    matches!(
        func,
        "rt_map_set"
            | "rt_map_find"
            | "rt_map_has"
            | "rt_map_remove"
            | "rt_map_clone"
            | "rt_seq_contains"
            | "rt_seq_index_of"
            | "rt_sort_obj"
            | "rt_flat_sort"
    )
}

/// What a value is, where storing into it is concerned.
#[derive(Clone, Copy, PartialEq)]
pub enum Made {
    /// Not made here: a parameter, something loaded, a call's result.
    Elsewhere,
    /// Made in this function, and can be changed.
    Here,
    /// A lambda made in this function: filled once.
    Lambda,
}

#[derive(Default)]
struct Graph {
    bits: Vec<u16>,
    out: Vec<Vec<(u32, Via)>>,
    /// Per parameter: (argument, the call's result, and what the result is
    /// to the argument when the parameter itself is returned, and when
    /// something inside it is). If the parameter is returned, what happens
    /// to the result happens to the argument.
    returns: Vec<Vec<(u32, u32, Via, Via)>>,
    todo: Vec<u32>,
}

impl Graph {
    fn grow(&mut self, n: usize) -> usize {
        let base = self.bits.len();
        self.bits.resize(base + n, 0);
        self.out.resize_with(base + n, Vec::new);
        self.returns.resize_with(base + n, Vec::new);
        base
    }

    fn add(&mut self, n: usize, b: u16) {
        let b = Fate::close(self.bits[n] | b);
        if b != self.bits[n] {
            self.bits[n] = b;
            self.todo.push(n as u32);
        }
    }

    fn edge(&mut self, from: usize, to: usize, via: Via) {
        self.out[from].push((to as u32, via));
        self.add(to, via.carry(self.bits[from]));
    }

    fn call(&mut self, param: usize, arg: usize, dst: Option<(usize, Via, Via)>) {
        self.edge(param, arg, Via::Argument);
        if let Some((d, whole, part)) = dst {
            self.returns[param].push((arg as u32, d as u32, whole, part));
        }
    }

    fn settle(&mut self) {
        // Which returned bits of a parameter its calls have been told about.
        let mut told = vec![0u16; self.bits.len()];
        while let Some(n) = self.todo.pop() {
            let n = n as usize;
            let b = self.bits[n];
            for i in 0..self.out[n].len() {
                let (to, via) = self.out[n][i];
                self.add(to as usize, via.carry(b));
            }
            let ret = b & (RET | RET_IN);
            if ret != told[n] {
                told[n] = ret;
                for i in 0..self.returns[n].len() {
                    let (arg, dst, whole, part) = self.returns[n][i];
                    if ret & RET != 0 {
                        self.edge(dst as usize, arg as usize, whole);
                    }
                    self.edge(dst as usize, arg as usize, part);
                }
            }
        }
    }
}

/// Which question a walk answers.
#[derive(Clone, Copy)]
enum Ask<'a> {
    Life,
    Views(&'a Types),
    Stack(&'a Types, &'a Set),
}

pub struct Keeps {
    funcs: HashMap<String, usize>,
    /// First node of each function; node = base + value number.
    base: Vec<usize>,
    params: Vec<Vec<Value>>,
    bits: Vec<u16>,
    /// First node of each dispatch slot; node = first + argument number.
    slots: Vec<usize>,
    /// Per function: some caller may store what it returns.
    result_stored: Vec<bool>,
}

impl Keeps {
    /// For the life of an object: every reference counts.
    pub fn of(m: &Module) -> Keeps {
        Keeps::run(m, Ask::Life, &[])
    }

    /// For `const`: only references through which something can change. A
    /// dispatch slot in `unknown` may do anything with the argument named:
    /// what an interface method that does not say `const` may do in a
    /// program that is not written yet.
    pub fn views(m: &Module, types: &Types, unknown: &[(usize, usize)]) -> Keeps {
        Keeps::run(m, Ask::Views(types), unknown)
    }

    /// For the life of an object of one of the types in `built`: only what
    /// can be one or lead to one counts, and an object in an arena outlives
    /// the function like one that was made elsewhere.
    pub fn stack(m: &Module, types: &Types, built: &Set) -> Keeps {
        Keeps::run(m, Ask::Stack(types, built), &[])
    }

    fn run(m: &Module, ask: Ask, unknown: &[(usize, usize)]) -> Keeps {
        let holds = |t: IrTy| match ask {
            Ask::Life => holds_object(t),
            Ask::Views(types) => types.can_change(t),
            Ask::Stack(types, built) => types.meet(&types.reach(t), built),
        };
        let types = match ask {
            Ask::Life => None,
            Ask::Views(types) | Ask::Stack(types, _) => Some(types),
        };
        let views = matches!(ask, Ask::Views(_));
        let stack = matches!(ask, Ask::Stack(..));
        // What a call's result is to an argument the callee gives back.
        let given = |result: IrTy, arg: IrTy| {
            let Some(types) = types else {
                return (Via::MayBe, Via::ReadFrom);
            };
            let (r, a) = (types.held(result), types.held(arg));
            (
                if types.meet(&r, &a) {
                    Via::MayBe
                } else {
                    Via::PutIn
                },
                if types.meet(&r, &types.below(arg)) {
                    Via::ReadFrom
                } else {
                    Via::CopyOf
                },
            )
        };
        let funcs: HashMap<String, usize> = m
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.clone(), i))
            .collect();
        let mut g = Graph::default();
        let base: Vec<usize> = m.funcs.iter().map(|f| g.grow(f.types.len())).collect();
        let param = |f: usize, i: usize| -> Option<usize> {
            m.funcs[f].params.get(i).map(|v| base[f] + v.0 as usize)
        };

        // One node per parameter of each dispatch slot, standing for that
        // parameter of every method in the slot: all implementations count.
        let arity = |s: usize| m.iface_slots[s].params.len() + 1;
        let slots: Vec<usize> = (0..m.iface_slots.len()).map(|s| g.grow(arity(s))).collect();
        let mut behind: Vec<Vec<usize>> = vec![Vec::new(); slots.len()];
        for &(s, i) in unknown {
            g.add(slots[s] + i, ALL);
        }
        // One for each variable a lambda captures, in every lambda made at
        // the same place.
        let captures: Vec<Option<usize>> = m
            .types
            .iter()
            .map(|t| is_lambda(t).then(|| g.grow(t.fields.len())))
            .collect();
        // One for each type whose release may run a destructor.
        let mut dropped: HashMap<IrTy, Option<usize>> = HashMap::new();
        let destructors: Vec<(usize, usize)> = m
            .types
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let d = funcs.get(t.destructor.as_ref()?)?;
                Some((i, param(*d, 0)?))
            })
            .collect();
        // And one for the parameters of every method the runtime may call.
        let reserved = g.grow(1);
        for t in &m.types {
            for (s, f) in t.vtable.iter().enumerate() {
                let Some(f) = f else { continue };
                match funcs.get(f) {
                    Some(&f) => {
                        behind[s].push(f);
                        for i in 0..arity(s) {
                            if let Some(p) = param(f, i) {
                                g.edge(p, slots[s] + i, Via::Same);
                            }
                        }
                    }
                    None => (0..arity(s)).for_each(|i| g.add(slots[s] + i, ALL)),
                }
            }
            for f in [&t.cmp, &t.hash, &t.eq].into_iter().flatten() {
                match funcs.get(f) {
                    Some(&f) => (0..2)
                        .filter_map(|i| param(f, i))
                        .for_each(|p| g.edge(p, reserved, Via::Same)),
                    None => g.add(reserved, ALL),
                }
            }
        }

        // (callee, caller, the result's node)
        let mut results: Vec<(usize, usize, usize)> = Vec::new();
        for (fi, f) in m.funcs.iter().enumerate() {
            let b = base[fi];
            let at = |v: Value| b + v.0 as usize;
            let mut made = made_here(m, f);
            if stack {
                made_in_arenas(f).for_each(|v| made[v.0 as usize] = Made::Elsewhere);
            }
            let is_ref = |v: &Value| holds(f.ty_of(*v));
            let put = |g: &mut Graph, obj: Value, v: Value| {
                if !is_ref(&v) {
                    return;
                }
                match made[obj.0 as usize] {
                    Made::Elsewhere => g.add(at(v), KEPT),
                    Made::Here => {
                        g.add(at(v), STORED);
                        g.edge(at(obj), at(v), Via::PutIn);
                    }
                    Made::Lambda => g.edge(at(obj), at(v), Via::Captured),
                }
            };
            // How the result of a call is `a`, its argument, or holds it. Of
            // what was built in the caller's place nothing is unknown.
            let give_back = |i: &Inst, d: Value, a: Value| {
                let (whole, part) = given(f.ty_of(d), f.ty_of(a));
                let same = super::stack::builds(i, a) && f.ty_of(d) == f.ty_of(a);
                (if same { Via::Same } else { whole }, part)
            };
            // `v` is released, or something in it is.
            let mut release = |g: &mut Graph, v: Value| {
                let Some(types) = types.filter(|_| views) else {
                    return;
                };
                let t = f.ty_of(v);
                let node = *dropped.entry(t).or_insert_with(|| {
                    let runs = types.released(t);
                    let mut ds = destructors.iter().filter(|(i, _)| runs.has(*i)).peekable();
                    ds.peek()?;
                    let node = g.grow(1);
                    ds.for_each(|(_, p)| g.edge(*p, node, Via::Drops));
                    Some(node)
                });
                if let Some(node) = node {
                    g.edge(node, at(v), Via::Same);
                }
            };
            for bl in &f.blocks {
                for inst in &bl.insts {
                    // Built in the caller's place: it is that object.
                    if let Some((dst, room)) = made_in_room(inst) {
                        g.edge(at(dst), at(room), Via::Same);
                    }
                    match inst {
                        Inst::Alloc { dst, tid, .. } => {
                            // The destructor is given the object at its end.
                            if let Some(d) = &m.types[*tid as usize].destructor {
                                match funcs.get(d).and_then(|&d| param(d, 0)) {
                                    Some(p) => g.edge(p, at(*dst), Via::Argument),
                                    None => g.add(at(*dst), ALL),
                                }
                            }
                        }
                        Inst::StoreField { obj, val, tid, idx } => {
                            put(&mut g, *obj, *val);
                            if made[obj.0 as usize] == Made::Elsewhere {
                                g.add(at(*obj), CHANGED);
                            }
                            if let Some(c) = captures[*tid as usize].filter(|_| is_ref(val)) {
                                g.edge(c + *idx as usize, at(*val), Via::Same);
                            }
                        }
                        Inst::LoadField { dst, obj, tid, idx }
                            if captures[*tid as usize].is_some() =>
                        {
                            if is_ref(dst) {
                                let c = captures[*tid as usize].expect("checked") + *idx as usize;
                                g.edge(at(*dst), at(*obj), Via::ReadCapture);
                                g.edge(at(*dst), c, Via::CaptureUse);
                            }
                        }
                        Inst::LoadField { dst, obj, .. } | Inst::EnumPayload { dst, obj, .. } => {
                            if is_ref(dst) {
                                g.edge(at(*dst), at(*obj), Via::ReadFrom);
                            }
                        }
                        // The same object, with its methods beside it.
                        Inst::ToIface { dst, src } => g.edge(at(*dst), at(*src), Via::Same),
                        Inst::EnumClone { dst, src, .. } => {
                            g.edge(at(*dst), at(*src), Via::ReadFrom)
                        }
                        // An enum's payload never changes, so it holds as a
                        // lambda does.
                        Inst::EnumPack { dst, args, .. } => {
                            let lasts = made[dst.0 as usize] == Made::Elsewhere
                                && stack
                                && made_in_arena(inst).is_some();
                            for a in args.iter().filter(|a| is_ref(a)) {
                                if lasts {
                                    g.add(at(*a), KEPT);
                                }
                                g.edge(at(*dst), at(*a), Via::PutIn);
                            }
                        }
                        Inst::Spawn { args, .. } => {
                            args.iter().for_each(|a| g.add(at(*a), KEPT));
                        }
                        Inst::CallIface {
                            dst, slot, args, ..
                        } => {
                            let s = *slot as usize;
                            let dst = dst.filter(is_ref);
                            for (i, a) in args.iter().enumerate().filter(|(_, a)| is_ref(a)) {
                                let to = dst.map(|d| {
                                    let (whole, part) = give_back(inst, d, *a);
                                    (at(d), whole, part)
                                });
                                g.call(slots[s] + i, at(*a), to);
                            }
                            if let Some(d) = dst.map(at) {
                                results.extend(behind[s].iter().map(|&c| (c, fi, d)));
                            }
                        }
                        Inst::Call { dst, func, args } => {
                            let to = dst.filter(is_ref);
                            let dst = to.map(at);
                            if let Some(&c) = funcs.get(func) {
                                for (i, a) in args.iter().enumerate().filter(|(_, a)| is_ref(a)) {
                                    let to = to.map(|d| {
                                        let (whole, part) = give_back(inst, d, *a);
                                        (at(d), whole, part)
                                    });
                                    match param(c, i) {
                                        Some(p) => g.call(p, at(*a), to),
                                        None => g.add(at(*a), ALL),
                                    }
                                }
                                if let Some(d) = dst {
                                    results.push((c, fi, d));
                                }
                                continue;
                            }
                            // The arena a call builds in is only read.
                            let (func, args) = without_arena(func, args);
                            let refs: Vec<Value> = args.iter().copied().filter(is_ref).collect();
                            if changes_first(func) {
                                if made[args[0].0 as usize] == Made::Elsewhere {
                                    g.add(at(args[0]), CHANGED);
                                    // Items are objects, and get new content.
                                    if matches!(
                                        func,
                                        "rt_flat_set" | "rt_flat_sort" | "rt_flat_reverse"
                                    ) {
                                        g.add(at(args[0]), CHANGED_IN);
                                    }
                                }
                                release(&mut g, args[0]);
                            }
                            // A `prim` whose effect is known keeps nothing.
                            // Asked for `const` only: how long a C function
                            // holds a pointer is another question.
                            let writes: Option<Vec<usize>> = match m.natives.get(func) {
                                _ if !views => None,
                                Some(n) => Some(
                                    (0..n.params.len())
                                        .filter(|i| {
                                            matches!(
                                                n.params[*i],
                                                NativeParam::Span { writes: true, .. }
                                            )
                                        })
                                        .collect(),
                                ),
                                None if m.prim_targets.contains(func) => {
                                    prim_writes(func).map(<[usize]>::to_vec)
                                }
                                None => None,
                            };
                            if let Some(writes) = writes {
                                writes.iter().for_each(|i| g.add(at(args[*i]), CHANGED));
                                continue;
                            }
                            if calls_reserved(func) {
                                for a in &refs {
                                    g.edge(reserved, at(*a), Via::Argument);
                                }
                            }
                            let give = |g: &mut Graph, via: Via| {
                                if let Some(d) = dst {
                                    refs.iter().for_each(|a| g.edge(d, at(*a), via));
                                }
                            };
                            match runtime(func) {
                                // It copies what somebody else refers to,
                                // which nobody knows of an object in a frame.
                                Runtime::Reads if stack && func == "rt_snapshot" => {
                                    refs.iter().for_each(|a| g.add(at(*a), KEPT));
                                }
                                Runtime::Reads if !views => give(&mut g, Via::PutIn),
                                // Of these only a slice gives back something
                                // its argument still leads to: a snapshot of
                                // what others hold is a copy.
                                Runtime::Reads if func == "rt_seq_slice" => {
                                    give(&mut g, Via::CopyOf)
                                }
                                Runtime::Reads => {}
                                Runtime::Takes => give(&mut g, Via::ReadFrom),
                                Runtime::Copies => give(&mut g, Via::CopyOf),
                                Runtime::Fills => {
                                    refs.iter().for_each(|a| g.add(at(*a), STORED));
                                    give(&mut g, Via::PutIn);
                                }
                                Runtime::Moves => {
                                    let (list, item) = (args[0], args[args.len() - 1]);
                                    if !is_ref(&item) {
                                        continue;
                                    }
                                    if made[list.0 as usize] == Made::Elsewhere {
                                        g.add(at(item), KEPT_IN);
                                    } else {
                                        g.add(at(item), STORED_IN);
                                        g.edge(at(list), at(item), Via::CopyOf);
                                    }
                                }
                                Runtime::Puts(n) => {
                                    args[n..].iter().for_each(|a| put(&mut g, args[0], *a))
                                }
                                Runtime::Keeps => {
                                    refs.iter()
                                        .for_each(|a| g.add(at(*a), KEPT | CHANGED | CHANGED_IN));
                                    give(&mut g, Via::PutIn);
                                }
                            }
                        }
                        Inst::RcDec { val } => release(&mut g, *val),
                        // Nothing here makes a new reference to an object.
                        Inst::IConst { .. }
                        | Inst::FConst { .. }
                        | Inst::BConst { .. }
                        | Inst::SConst { .. }
                        | Inst::KConst { .. }
                        | Inst::Arith { .. }
                        | Inst::ICmp { .. }
                        | Inst::Not { .. }
                        | Inst::BitCount { .. }
                        | Inst::Simd { .. }
                        | Inst::ParseInto { .. }
                        | Inst::EnumTag { .. }
                        | Inst::EnumTake { .. }
                        | Inst::RcInc { .. }
                        | Inst::StackEnd { .. }
                        | Inst::Site { .. } => {}
                    }
                }
                let mut jump = |to, args: &[Value]| {
                    for (p, a) in f.block(to).params.iter().zip(args) {
                        if is_ref(a) {
                            g.edge(at(*p), at(*a), Via::Same);
                        }
                    }
                };
                match &bl.term {
                    Term::Jump { to, args } => jump(*to, args),
                    Term::Brif {
                        then,
                        then_args,
                        els,
                        els_args,
                        ..
                    } => {
                        jump(*then, then_args);
                        jump(*els, els_args);
                    }
                    Term::Ret { val: Some(v) } if is_ref(v) => g.add(at(*v), RET),
                    Term::Ret { .. } => {}
                }
            }
        }
        g.settle();

        let mut result_stored = vec![false; m.funcs.len()];
        loop {
            let mut grew = false;
            for &(callee, caller, d) in &results {
                let b = g.bits[d];
                if !result_stored[callee]
                    && (b & (STORED | STORED_IN) != 0
                        || (b & (RET | RET_IN) != 0 && result_stored[caller]))
                {
                    result_stored[callee] = true;
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        Keeps {
            funcs,
            base,
            params: m.funcs.iter().map(|f| f.params.clone()).collect(),
            bits: g.bits,
            slots,
            result_stored,
        }
    }

    /// What `func` may do with its parameter `i` (a method's receiver is 0).
    /// A function that is not in the program may do anything.
    pub fn param(&self, func: &str, i: usize) -> Fate {
        match self.funcs.get(func) {
            Some(&f) if i < self.params[f].len() => self.at(f, self.params[f][i]),
            _ => Fate(ALL),
        }
    }

    /// What the methods behind dispatch slot `s` may do with argument `i`.
    pub fn slot(&self, s: usize, i: usize) -> Fate {
        Fate(self.bits[self.slots[s] + i])
    }

    /// What may happen to a value of function number `func` of the module:
    /// by the function itself and by everything it passes the value to.
    pub fn at(&self, func: usize, v: Value) -> Fate {
        Fate(self.bits[self.base[func] + v.0 as usize])
    }

    /// Whether an object made by function number `func` may end up in
    /// another object anywhere, its callers included.
    pub fn stored_anywhere(&self, func: usize, v: Value) -> bool {
        let f = self.at(func, v);
        f.stored() || (f.returned() && self.result_stored[func])
    }
}

/// The synthesised type of a lambda (src/middle/lower/lambda.rs): its fields
/// are what it captured, written once where it is made.
pub fn is_lambda(t: &TypeDef) -> bool {
    t.name.starts_with("__lam$")
}

/// Which values of `f` are objects this function makes.
pub fn made_here(m: &Module, f: &Func) -> Vec<Made> {
    let mut made = vec![Made::Elsewhere; f.types.len()];
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        match inst {
            Inst::Alloc { dst, tid, .. } => {
                made[dst.0 as usize] = if is_lambda(&m.types[*tid as usize]) {
                    Made::Lambda
                } else {
                    Made::Here
                }
            }
            Inst::Call {
                dst: Some(d), func, ..
            } if matches!(
                plain_call(func),
                "rt_list_new"
                    | "rt_flat_new"
                    | "rt_flat_array"
                    | "rt_flat_slice"
                    | "rt_list_repeat"
                    | "rt_array_new"
                    | "rt_array_blank"
                    | "rt_map_new"
                    | "rt_map_clone"
                    | "rt_seq_clone"
                    | "rt_clone"
            ) =>
            {
                made[d.0 as usize] = Made::Here
            }
            // In this function's frame, whoever wrote it there.
            Inst::Call {
                dst: Some(d), func, ..
            } if func.ends_with(IN_ROOM) => made[d.0 as usize] = Made::Here,
            Inst::CallIface {
                dst: Some(d), name, ..
            } if name.ends_with(IN_ROOM) => made[d.0 as usize] = Made::Here,
            _ => {}
        }
    }
    made
}

/// The object that `i` builds in a place the caller gave, and that place.
/// A call that builds its result there is not one: see `Fate::returned`.
pub fn made_in_room(i: &Inst) -> Option<(Value, Value)> {
    match i {
        Inst::Alloc { dst, place, .. }
        | Inst::EnumPack { dst, place, .. }
        | Inst::EnumClone { dst, place, .. } => match place {
            Place::Room(r) => Some((*dst, *r)),
            _ => None,
        },
        Inst::Call { dst, func, args } => room_call(func).and_then(|_| Some(((*dst)?, args[0]))),
        _ => None,
    }
}

/// The object that `i` builds in an arena, if it does.
pub fn made_in_arena(i: &Inst) -> Option<Value> {
    match i {
        Inst::Alloc { dst, place, .. }
        | Inst::EnumPack { dst, place, .. }
        | Inst::EnumClone { dst, place, .. } => place.arena().map(|_| *dst),
        Inst::Call { dst, func, .. } => arena_call(func).and(*dst),
        _ => None,
    }
}

fn made_in_arenas(f: &Func) -> impl Iterator<Item = Value> + '_ {
    (f.blocks.iter().flat_map(|b| &b.insts)).filter_map(made_in_arena)
}
