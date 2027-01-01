//! Which emitted functions may skip the stack probe (`rt_stack_check`).
//!
//! Every emitted function used to open with a call to `rt_stack_check`
//! (runtime/rt.h). On call-heavy code that call is the largest single cost
//! against C (docs/c-parity.md, the `nostackcheck` ablation): a `rotr` helper
//! that is three instructions of work pays a whole out-of-line call to check
//! a stack it cannot overflow.
//!
//! A function may skip the probe when it is a **probe leaf**:
//!
//!   - it calls no function of the program: no direct `Call` to an m31
//!     function, no `CallIface`, no `Spawn`. Runtime helpers are allowed,
//!     because their stack use is the same whether the caller probed or not
//!     and is already covered by the guard zone (below);
//!   - it cannot park: no call to a `prim` (every `prim` may block or wait on
//!     I/O), no `prim "c"` native, and none of the runtime functions in
//!     `PARKS`, which wait on a channel, a file descriptor or a process;
//!   - its own frame is small: the C locals the emitter declares for it (one
//!     per IR value, at its C size) add up to at most `LEAF_FRAME_MAX` bytes;
//!   - if the runtime can enter it through a pointer (a **callback target**:
//!     a vtable entry, which includes every lambda body, a destructor, a
//!     TypeInfo `cmp`/`hash`/`eq`, or a `Spawn` target), it reaches no
//!     runtime code at all: every instruction is in `PURE`. No call of any
//!     kind, and no `RcDec`/`StoreField`, which can run a destructor.
//!
//! The last rule closes recursion through the runtime. `rt_sort_obj`, the
//! map and set probes and `rc_dec` call back into program code (TypeInfo
//! `cmp`/`hash`/`eq`, a drop function running a destructor). Without it,
//! `int Item.cmp(Item o) { sub.sort(); ... }` calls no program function, so
//! it would be a leaf, and cmp -> rt_sort_obj -> cmp recursion would have no
//! probe anywhere on the cycle: it ran 2M deep, past the 1 MiB green stack
//! into the neighbouring slab stacks, with no trap
//! (corpus/traps/984-stack-overflow-through-cmp-callback). A cycle with no
//! probe must leave every leaf on it through the runtime and come back
//! through a callback target; a callback target that is a leaf reaches no
//! runtime code, so no such cycle exists, and the deepest unprobed chain is
//! probed frame -> leaf -> runtime helper -> callback leaf -> `rt_trap`.
//!
//! Why that is safe. `rt_stack_limit` is not the bottom of the stack: the
//! scheduler sets it `RT_STACK_GUARD` bytes above it (runtime/greenthread.h),
//! and a probe that passes therefore promises that much room below the
//! probing frame. A probe leaf is entered from a probed function, or from a
//! runtime helper below one (the chain above), so it runs inside that room:
//! its own frame (at most `LEAF_FRAME_MAX` bytes of locals, a small multiple
//! of that even unoptimised) plus whatever runtime helper it calls.
//! The invariant, stated in rt.h beside `rt_stack_check`, is
//! `leaf frame bound + runtime helper margin < RT_STACK_GUARD`.
//! Every cycle of calls, direct or through the runtime, holds a probed
//! function, so deep recursion still traps cleanly.
//!
//! The probe itself is untouched everywhere else: still a real, `noinline`,
//! out-of-line call (rt.h explains the clang TLS-caching bug that inlining it
//! reintroduces).

use crate::middle::ir::{Func, Inst, IrTy, Module, TypeDef};
use std::collections::{BTreeSet, HashSet};

/// The most bytes of declared C locals a probe leaf may have. Small against
/// `RT_STACK_GUARD` (runtime/greenthread.h) on purpose: an unoptimised build
/// gives every local its own slot and adds temporaries, so the real frame is
/// some multiple of this, and the rest of the guard is the runtime helpers'.
pub const LEAF_FRAME_MAX: u64 = 512;

/// Runtime functions that can park the calling green thread (a channel, a
/// file descriptor, a child process) or end it. A function that calls one
/// keeps its probe. Every `prim` target is excluded separately.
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

/// The names of every function that may skip the probe.
pub fn probe_leaves(m: &Module) -> BTreeSet<String> {
    let program: HashSet<&str> = m.funcs.iter().map(|f| f.name.as_str()).collect();
    let callbacks = callback_targets(m);
    m.funcs
        .iter()
        .filter(|f| {
            is_probe_leaf(f, m, &program) && (!callbacks.contains(f.name.as_str()) || is_pure(f))
        })
        .map(|f| f.name.clone())
        .collect()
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

fn is_probe_leaf(f: &Func, m: &Module, program: &HashSet<&str>) -> bool {
    let calls_ok = f.blocks.iter().flat_map(|b| &b.insts).all(|i| match i {
        Inst::CallIface { .. } | Inst::Spawn { .. } => false,
        Inst::Call { func, .. } => {
            !program.contains(func.as_str())
                && func.starts_with("rt_")
                && !m.prim_targets.contains(func.as_str())
                && !m.natives.contains_key(func.as_str())
                && !PARKS.contains(&func.as_str())
        }
        _ => true,
    });
    calls_ok && frame_estimate(f, &m.types) <= LEAF_FRAME_MAX
}

/// The bytes of C locals the emitter declares for `f`: one per IR value.
pub fn frame_estimate(f: &Func, types: &[TypeDef]) -> u64 {
    f.types
        .iter()
        .fold(0u64, |acc, t| acc.saturating_add(c_size(*t, types, 0)))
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
