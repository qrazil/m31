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
//!     per IR value, at its C size) add up to at most `LEAF_FRAME_MAX` bytes.
//!
//! Why that is safe. `rt_stack_limit` is not the bottom of the stack: the
//! scheduler sets it `RT_STACK_GUARD` bytes above it (runtime/greenthread.h),
//! and a probe that passes therefore promises that much room below the
//! probing frame. A probe leaf is entered only from a probed function (it
//! calls nothing that could recurse back into itself), so it runs inside that
//! room: its own frame (at most `LEAF_FRAME_MAX` bytes of locals, a small
//! multiple of that even unoptimised) plus whatever runtime helper it calls.
//! The invariant, stated in rt.h beside `rt_stack_check`, is
//! `leaf frame bound + runtime helper margin < RT_STACK_GUARD`.
//! Recursion always goes through a function that calls something, and every
//! such function keeps its probe, so deep recursion still traps cleanly.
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
    m.funcs
        .iter()
        .filter(|f| is_probe_leaf(f, m, &program))
        .map(|f| f.name.clone())
        .collect()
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
        IrTy::I64 | IrTy::F64 | IrTy::Ref => 8,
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
