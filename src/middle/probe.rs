//! Which functions check the stack on entry, and for how much room.
//!
//! A green thread's stack is a fixed piece of address space with no guard
//! page below it, so a program checks for itself that it does not run off the
//! end (runtime/rt.h, "the stack check"). `rt_stack_limit` is not the bottom
//! of the stack: the scheduler sets it `RT_STACK_GUARD` bytes above it
//! (runtime/greenthread.h), so a check that passes promises that much room
//! below the frame that made it. What runs in that room needs no check of its
//! own. The guard is shared out like this:
//!
//! | part | bytes | what runs there |
//! |---|---|---|
//! | `OWN_FREE` | 2 KiB | the frame of the function that checked |
//! | `TREE_MAX` | 14 KiB | the functions below it that do not check |
//! | the rest | 16 KiB | the runtime function the last one calls |
//!
//! **No check** is made by a function whose whole tree of calls is known and
//! fits in `TREE_MAX`: its own frame, and the deepest path through the
//! functions it calls. The tree is not known when it has
//!
//!   - a cycle: recursion, as deep as the data says;
//!   - a call through an interface, which can lead to any implementation;
//!   - a call that leaves the program (a `prim`), or that parks the thread;
//!   - a function too large for the room.
//!
//! So every cycle of direct and interface calls has a function that checks.
//! Recursion can also run through the runtime: `rt_sort_obj` and the map
//! functions call `cmp`, `hash` and `eq` of the program, and a release runs
//! destructors. A destructor therefore always checks, and the other three do
//! unless they reach no runtime code at all (`is_pure`), which ends the chain.
//!
//! **A check for more room** is made by a function
//!
//!   - whose own frame is larger than `OWN_FREE`: it asks for its frame too;
//!   - that calls a `prim`: how much stack a C library uses nobody has
//!     measured, and `getaddrinfo` takes tens of KiB. It asks for
//!     `FOREIGN_ROOM`. Only address space is asked for, no memory.
//!
//! Recursion whose depth a parameter bounds asks once for all its levels:
//! src/middle/bounded.rs. Its fast version (`ir::FAST`) checks nothing.
//!
//! How large a frame is, the C compiler decides. `frame_bound` is at least
//! that, without optimisation; an optimised frame holds what was inlined, and
//! stays below the bound of the tree. The emitter writes both numbers in front
//! of each function, and scripts/stack-usage.sh compares them with what gcc
//! and clang report (`-fstack-usage`).

use crate::middle::ir::{
    stack_call, Func, Inst, IrTy, Module, Place, Rt, Term, TypeDef, Value, FAST,
};
use crate::middle::keeps::is_own;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The part of the guard zone for the frame of a function that checks.
pub const OWN_FREE: u64 = 2 * 1024;

/// The part of the guard zone for the functions below it that do not.
pub const TREE_MAX: u64 = 14 * 1024;

/// What a function asks for that calls into a C library: its largest buffers
/// on the stack are 64 KiB (glibc's limit for `alloca`), and it has the guard
/// zone besides.
pub const FOREIGN_ROOM: u64 = 64 * 1024;

/// Runtime functions that can park the calling green thread (a channel, a
/// file descriptor, a child process) or end it.
const PARKS: &[&str] = &[
    "rt_chan_send",
    "rt_chan_recv",
    "rt_chan_close",
    "rt_wait_io",
    "rt_wait_io_timeout",
    "rt_proc_wait",
    "rt_poll",
    "rt_exit",
];

/// What is known of the stack a function uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stack {
    /// At most this in its own frame.
    pub own: u64,
    /// At most this with everything it calls, if that is known. For a version
    /// without checks (src/middle/bounded.rs) it is that for one level.
    pub tree: Option<u64>,
    /// The room it asks for on entry, besides the guard zone; `None` when it
    /// does not check.
    pub check: Option<u64>,
}

/// The stack use of every function, in the order of `Module::funcs`.
pub fn stacks(m: &Module) -> Vec<Stack> {
    let own: Vec<u64> = m.funcs.iter().map(|f| frame_bound(f, m)).collect();
    let callees = callees(m);
    let trees = trees(&callees, &own);
    let below = below(&callees, &trees);
    let (ends, asked) = entered_by_the_runtime(m);
    (m.funcs.iter().zip(own).zip(trees).zip(below))
        .map(|(((f, own), tree), below)| {
            let name = f.name.as_str();
            if name.ends_with(FAST) {
                return Stack {
                    own,
                    tree: below.map(|b| own + b),
                    check: None,
                };
            }
            let may_cycle =
                ends.contains(name) || asked.contains(name) && !(is_pure(f) && own <= OWN_FREE);
            let fits = tree.is_some() && !may_cycle;
            let check = if fits {
                None
            } else {
                let frame = if own > OWN_FREE { own } else { 0 };
                let foreign = if calls(f).any(|c| is_foreign(m, c)) {
                    FOREIGN_ROOM
                } else {
                    0
                };
                Some(frame + foreign)
            };
            Stack { own, tree, check }
        })
        .collect()
}

/// The functions the runtime calls while it works for one of the program:
/// destructors, and `cmp`, `hash` and `eq`.
fn entered_by_the_runtime(m: &Module) -> (HashSet<&str>, HashSet<&str>) {
    let ends = m.types.iter().filter_map(|t| t.destructor.as_deref());
    let asked = m.types.iter().flat_map(|t| [&t.cmp, &t.hash, &t.eq]);
    (
        ends.collect(),
        asked.flatten().map(String::as_str).collect(),
    )
}

/// The functions `f` calls by name, the program's and the runtime's.
fn calls(f: &Func) -> impl Iterator<Item = &str> {
    f.blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(|i| match i {
            Inst::Call { func, .. } => Some(func.as_str()),
            _ => None,
        })
}

/// A call into code that is neither the program's nor the runtime's own.
fn is_foreign(m: &Module, func: &str) -> bool {
    m.natives.contains_key(func) || m.prim_targets.contains(func) && !is_own(func)
}

/// For each function the largest tree of those it calls, except itself, if
/// they are all known and fit. A C compiler may put one into the frame of its
/// caller, and so into every level of a recursion.
pub fn known_below(m: &Module) -> Vec<Option<u64>> {
    let own: Vec<u64> = m.funcs.iter().map(|f| frame_bound(f, m)).collect();
    let callees = callees(m);
    let trees = trees(&callees, &own);
    below(&callees, &trees)
}

fn below(callees: &[Option<Vec<usize>>], trees: &[Option<u64>]) -> Vec<Option<u64>> {
    (callees.iter().enumerate())
        .map(|(i, c)| {
            let others = c.as_ref()?.iter().filter(|k| **k != i);
            others
                .map(|k| trees[*k])
                .try_fold(0, |n, t| Some(n.max(t?)))
        })
        .collect()
}

/// For each function the ones of the program it calls, or `None` when it may
/// run something unknown.
fn callees(m: &Module) -> Vec<Option<Vec<usize>>> {
    let index: HashMap<&str, usize> = (m.funcs.iter().enumerate())
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    (m.funcs.iter())
        .map(|f| {
            let unknown = |i: &Inst| matches!(i, Inst::CallIface { .. } | Inst::Spawn { .. });
            if f.blocks.iter().flat_map(|b| &b.insts).any(unknown) {
                return None;
            }
            (calls(f).filter(|c| !is_quiet(m, &index, c)))
                .map(|c| index.get(c).copied())
                .collect()
        })
        .collect()
}

/// The most stack each function uses with everything it calls, where that is
/// known and fits.
fn trees(callees: &[Option<Vec<usize>>], own: &[u64]) -> Vec<Option<u64>> {
    let mut trees: Vec<Option<u64>> = vec![None; own.len()];
    // From the leaves up: one in a cycle never has all its callees.
    let mut waits: Vec<usize> = vec![0; own.len()];
    let mut callers: Vec<Vec<usize>> = vec![Vec::new(); own.len()];
    let mut ready = Vec::new();
    for (i, c) in callees.iter().enumerate() {
        let Some(c) = c else { continue };
        waits[i] = c.len();
        for &k in c {
            callers[k].push(i);
        }
        if c.is_empty() {
            ready.push(i);
        }
    }
    while let Some(i) = ready.pop() {
        let below = callees[i].iter().flatten().filter_map(|k| trees[*k]).max();
        let tree = own[i].saturating_add(below.unwrap_or(0));
        if tree > TREE_MAX {
            continue;
        }
        trees[i] = Some(tree);
        for &k in &callers[i] {
            waits[k] -= 1;
            if waits[k] == 0 {
                ready.push(k);
            }
        }
    }
    trees
}

/// A runtime function that returns without parking, in the last part of the
/// guard zone.
fn is_quiet(m: &Module, index: &HashMap<&str, usize>, func: &str) -> bool {
    !index.contains_key(func)
        && func.starts_with("rt_")
        && !is_foreign(m, func)
        && !PARKS.contains(&func)
}

/// Every function the runtime can enter through a pointer rather than a
/// direct call from the program: vtable entries (interface methods and
/// lambda bodies), destructors, the reserved `cmp`/`hash`/`eq` methods a
/// TypeInfo carries, and spawn targets. The emitted C reaches the program
/// from the runtime in no other way (src/back/emit_c/mod.rs, "nothing
/// outside it names an `fn_*`").
pub fn callback_targets(m: &Module) -> HashSet<&str> {
    let mut out: HashSet<&str> = HashSet::new();
    for t in &m.types {
        out.extend(t.vtable.iter().flatten().map(String::as_str));
        for s in [&t.destructor, &t.cmp, &t.hash, &t.eq]
            .into_iter()
            .flatten()
        {
            out.insert(s.as_str());
        }
    }
    for f in &m.funcs {
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            if let Inst::Spawn { func, .. } = i {
                out.insert(func.as_str());
            }
        }
    }
    out
}

/// Whether `f` can reach no runtime code that may call back into the
/// program. An allowlist: a new instruction kind is impure until someone
/// shows otherwise. `Arith` may call `rt_trap`, which never returns.
/// `RcInc` only counts up; `RcDec` and `StoreField` (which releases the old
/// value) can free an object and so run its destructor. A float built-in
/// (`rt_fsqrt` and the rest, src/middle/lower/mathbuiltin.rs) is one
/// instruction, or rt.c's software fma, which calls nothing.
fn is_pure(f: &Func) -> bool {
    f.blocks.iter().flat_map(|b| &b.insts).all(|i| {
        matches!(
            i,
            Inst::IConst { .. }
                | Inst::FConst { .. }
                | Inst::BConst { .. }
                | Inst::SConst { .. }
                | Inst::KConst { .. }
                | Inst::Arith { .. }
                | Inst::ICmp { .. }
                | Inst::Not { .. }
                | Inst::EnumTag { .. }
                | Inst::EnumPayload { .. }
                | Inst::ToIface { .. }
                | Inst::LoadField { .. }
                | Inst::RcInc { .. }
                | Inst::Site { .. }
        ) || matches!(i, Inst::Call { func, .. } if crate::middle::lower::is_math_builtin(func))
    })
}

/// The registers a function saves and the address it returns to: on aarch64
/// up to 12 general and 8 vector registers.
const SAVED: u64 = 160;

/// The most stack the frame of `f` takes: every C local the emitter declares,
/// the objects that `stack(..)` builds, and what a C compiler keeps besides
/// when it does not optimise.
pub fn frame_bound(f: &Func, m: &Module) -> u64 {
    let size = |v: &Value| c_size(f.ty_of(*v), &m.types, 0).next_multiple_of(8);
    let locals = f.types.iter().map(|t| match t {
        IrTy::I1 => 8,
        t => c_size(*t, &m.types, 0).next_multiple_of(16),
    });
    let objects = frame_objects(f, &m.types);
    let objects = objects.values().map(|o| o.size.next_multiple_of(16));
    // The temporaries of each statement, which share no place.
    let insts = f.blocks.iter().flat_map(|b| &b.insts).map(|i| match i {
        Inst::Call { dst, func, args } => {
            let n = match m.natives.get(func) {
                Some(n) => 48 * n.params.len() as u64,
                None => 32,
            };
            n + dst.iter().chain(args).map(size).sum::<u64>()
        }
        Inst::CallIface { dst, args, .. } => 32 + dst.iter().chain(args).map(size).sum::<u64>(),
        Inst::Simd { .. } => 64,
        Inst::EnumPack { .. } | Inst::Alloc { .. } | Inst::EnumClone { .. } => 32,
        _ => 0,
    });
    // A jump writes the parameters of its target by way of temporaries.
    let jumps = f.blocks.iter().map(|b| match &b.term {
        Term::Jump { args, .. } => args.iter().map(size).sum::<u64>(),
        Term::Brif {
            then_args,
            els_args,
            ..
        } => then_args.iter().chain(els_args).map(size).sum(),
        Term::Ret { .. } => 0,
    });
    (locals.chain(objects).chain(insts).chain(jumps)).fold(SAVED, u64::saturating_add)
}

/// An object that lives in the frame of a function.
pub struct FrameObject {
    /// At most, in any build.
    pub size: u64,
    /// The words an array's elements take; 0 for everything else.
    pub words: u64,
    /// The length of an array of structs; 0 for everything else.
    pub structs: u64,
}

/// What `stack(..)` builds in `f`. A type without fields and a variant
/// without a payload are one static object each, and have no place here.
pub fn frame_objects(f: &Func, types: &[TypeDef]) -> BTreeMap<Value, FrameObject> {
    let mut known: BTreeMap<Value, i64> = BTreeMap::new();
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Inst::IConst { dst, val } = i {
            known.insert(*dst, *val);
        }
    }
    let mut out = BTreeMap::new();
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        let mut structs = 0;
        let (dst, words) = match i {
            Inst::Alloc {
                dst,
                tid,
                place: Place::Stack,
            } if !types[*tid as usize].is_immortal_singleton() => (*dst, 0),
            Inst::EnumPack {
                dst,
                place: Place::Stack,
                ..
            }
            | Inst::EnumClone {
                dst,
                place: Place::Stack,
                ..
            } => (*dst, 0),
            Inst::Call {
                dst: Some(d),
                func,
                args,
            } if stack_call(func).is_some() => {
                let words = match f.ty_of(*d) {
                    IrTy::Ref(Rt::Array(t)) => {
                        let n = known[&args[0]] as u64;
                        let pair = matches!(types[t as usize].fields[0].1, IrTy::Iface(_));
                        n * if pair { 2 } else { 1 }
                    }
                    IrTy::Ref(Rt::FlatArray(t)) => {
                        let item = types[t as usize].fields[0].1.type_id();
                        let item = struct_size(&types[item.expect("a struct") as usize], types);
                        structs = known[&args[0]] as u64;
                        structs.saturating_mul((item + 8).div_ceil(8))
                    }
                    _ => 0,
                };
                (*d, words)
            }
            Inst::Call {
                dst: Some(d), func, ..
            } if func == "rt_stack_room" => (*d, 0),
            _ => continue,
        };
        // The header is 16 bytes with heap watch, a collection's own part at
        // most 80 (runtime/rt.h, Flat; a Map has 56).
        let own = match f.ty_of(dst) {
            IrTy::Ref(Rt::User(t)) => struct_size(&types[t as usize], types),
            IrTy::Ref(Rt::FlatList(_) | Rt::FlatArray(_)) => 80,
            _ => 56,
        };
        let size = (words.saturating_mul(8)).saturating_add(own + 16);
        out.insert(
            dst,
            FrameObject {
                size,
                words,
                structs,
            },
        );
    }
    out
}

/// An upper bound on the C size of an object of type `t`, without its header.
fn struct_size(t: &TypeDef, types: &[TypeDef]) -> u64 {
    let payload = t.variants.iter().flat_map(|v| v.payload.iter().copied());
    let parts = t.fields.iter().map(|(_, t)| *t).chain(payload);
    // Each in a word of its own at least, and an enum's tag.
    parts.fold(8, |sum: u64, t| {
        sum.saturating_add(c_size(t, types, 0).next_multiple_of(8))
    })
}

/// An upper bound on the C size of a value of type `t`. A value enum is a
/// tag and a union; summing every variant's payload over-counts the union,
/// which only makes the estimate more conservative.
fn c_size(t: IrTy, types: &[TypeDef], depth: u32) -> u64 {
    match t {
        IrTy::I64 | IrTy::F64 | IrTy::Ref(_) => 8,
        IrTy::Simd | IrTy::Iface(_) => 16,
        IrTy::I1 => 1,
        IrTy::Val(i) => {
            // Value enums cannot contain themselves; the depth cap only
            // keeps a malformed module from recursing forever.
            if depth > 16 {
                return u64::MAX;
            }
            let payload: u64 = types[i as usize]
                .variants
                .iter()
                .flat_map(|v| &v.payload)
                .fold(0u64, |acc, p| {
                    acc.saturating_add(c_size(*p, types, depth + 1))
                });
            payload.saturating_add(8)
        }
    }
}
