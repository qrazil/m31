//! Post-lowering IR pass: hoist an `Array`/`List`/`bytes`' data pointer and
//! length out of a loop that does nothing opaque to it -- docs/perf-board.md
//! item 1, "hoist the metadata".
//!
//! Once `a[i]` is emitted inline (runtime/rt.h, `rt_index_get`/
//! `rt_index_set` and the `bytes` pair), item 1 expected gcc/clang to hoist
//! the rest themselves: "a simple loop contains no opaque call and the
//! compiler can see that for itself." Measured against that claim, on
//! `apps/git/sha1.m31`'s message-schedule loop (the one FRICTION.md §5
//! names) at `cc -O2` and `-O3`, gcc and clang: they do not, even with the
//! bounds check hoisted out of a runtime call and `restrict` on the element
//! pointer. A from-scratch reduced C reproduction (no runtime, no frozen
//! check, just a header with `len` and an inline `data[]`, indexed in a
//! read-then-write loop) confirms why: `len` and an element are both
//! `int64_t`, so nothing rules out a STORE through the element pointer being
//! the write that changes `len`, and the load is repeated every iteration --
//! confirmed present even after `-O3`'s loop unswitching separates the
//! `Array`/`List` cases into their own copies of the loop. Hand-hoisting the
//! pointer and length into real C locals ahead of the loop (bypassing
//! `rt_index_get`/`rt_index_set` entirely for that object) measured ~13%
//! faster, best of 9, than the inlined-but-not-hoisted version -- smaller
//! than item 1's inlining half, but real, so this pass exists to do it
//! automatically wherever it is sound.
//!
//! Soundness rests entirely on this IR being SSA: a `Value` is written by
//! exactly one instruction (or is a block parameter) for its whole life, so
//! "the object is the same on every iteration" reduces to "the `Value`
//! naming it is not itself (re)defined inside the loop" -- checkable
//! exactly, without alias analysis, because the IR has already thrown away
//! everything an aliasing name could mean.
//!
//! What makes a loop eligible:
//!
//!   - a single back edge (one `continue`-shaped latch; a loop with more
//!     than one is left alone rather than reasoned about further, which
//!     costs a missed loop now and then and risks nothing);
//!   - nothing in it whose effect on the object is unknown: an interface
//!     call (dynamic dispatch can run anything), a spawn, a refcount
//!     decrement (can run an arbitrary destructor), or a call to any
//!     runtime function other than the handful this pass already knows only
//!     ever touch the one object named in their first argument, or to a
//!     function of the program that does more than compute
//!     (`transparent_funcs`). Any of these disqualifies the WHOLE loop,
//!     conservatively -- except for an object that is frozen for the whole
//!     loop (`frozen_across`: a module constant, a `const` local or
//!     parameter, an enclosing `const` block), which no call can change:
//!     that is `const`'s half of the job (docs/perf-board.md item 2).
//!
//! When eligible, every `Array`/`List` and every `bytes` accessed by index,
//! and every `str` read with `byte_at`, with an object defined outside the
//! loop gets its data pointer and length read once, in a new block spliced
//! in before the loop, and every access inside the loop is rewritten to use
//! those two values directly.
//!
//! A `str` never changes at all, so it needs only the single back edge: a
//! `str` read with `byte_at` is hoisted even out of a loop with an opaque
//! call in it, and in such a loop it is the only thing hoisted. The `Value`
//! is live wherever the loop reads it, and SSA puts its definition ahead of
//! the preheader, so the preheader's two loads read a live object.

use crate::middle::ir::{Block, BlockId, Func, Inst, IrTy, Module, Term, Value};
use crate::middle::loops::{
    def_blocks, loop_headers, natural_loop, predecessors, redirect, rename_uses, successors, Doms,
};
use std::collections::{HashMap, HashSet};

/// Runtime functions this pass already knows are safe inside a loop it is
/// considering hoisting something out of: each touches only the ONE object
/// named in its first argument, and none of them can call back into the
/// program. Includes the `_at`/`_data_addr` helpers this pass itself
/// introduces, so a loop nested inside another one this pass already
/// rewrote still sees a safe loop rather than an unrecognised call.
pub const SAFE_CALLS: &[&str] = &[
    "rt_index_get",
    "rt_index_set",
    "rt_bytes_get",
    "rt_bytes_set",
    "rt_len_of",
    "rt_bytes_len",
    "rt_seq_data_addr",
    "rt_bytes_data_addr",
    "rt_index_get_at",
    "rt_index_set_at",
    "rt_bytes_get_at",
    "rt_bytes_set_at",
    "rt_len",
    // The address of an item, which nothing here reads once for a loop.
    "rt_flat_at",
    "rt_flat_len",
    "rt_str_byte_at",
    "rt_str_data_addr",
    "rt_str_byte_at_ptr",
    // What src/middle/prove.rs leaves of a `byte_at` it proved in range.
    // Eight bytes of a `str` at once: a bounds check and a load.
    "rt_str_word_at",
    // The frozen check ahead of a field store (`p.at = p.at + 1` in a
    // scanner's loop): it reads one flag word and traps, nothing else.
    "rt_check_mutable",
    crate::middle::prove::MUTABLE_KNOWN,
    // Its non-trapping twin, which src/middle/unswitch.rs asks before a
    // loop: it reads the same flag word.
    "rt_is_mutable",
    // Around a store into an object: they count, and change no object that
    // a program can read.
    "rt_arena_hold",
    "rt_arena_unhold",
    // A loop over a map: reads of its slots, and the count of the loops that
    // go over it, which only the runtime looks at.
    "rt_map_end",
    "rt_map_next",
    "rt_map_key_at",
    "rt_map_val_at",
    "rt_map_enter",
    "rt_map_leave",
];

/// The program's own functions a loop may call without that call counting
/// as opaque: each one only computes. Its body holds constants,
/// arithmetic, comparisons, enum reads, the `SAFE_CALLS` and calls to other
/// such functions -- no field read or write, no refcount operation, no
/// allocation, no dispatch, no spawn. `is_digit(int)` is the shape this is
/// for: a scanner's loop that asks it about every byte would otherwise lose
/// every loop optimisation to one call that cannot touch anything.
///
/// A callee can still trap, and a trap ends the process without running
/// anything else (runtime/rt.c, `rt_trap`: no destructor, no atexit), so a
/// value a loop pass is keeping in a register instead of in its field is
/// never observed stale. Recursion is never transparent: the set grows
/// from functions whose callees are already in it, so a cycle never enters.
pub fn transparent_funcs(m: &Module) -> HashSet<String> {
    let mut set: HashSet<String> = HashSet::new();
    loop {
        let before = set.len();
        for f in &m.funcs {
            if set.contains(&f.name) {
                continue;
            }
            let ok = f.blocks.iter().all(|b| {
                b.insts.iter().all(|i| match i {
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
                    | Inst::EnumTag { .. }
                    | Inst::EnumPayload { .. }
                    | Inst::ToIface { .. }
                    | Inst::Site { .. } => true,
                    Inst::Call { func, .. } => {
                        SAFE_CALLS.contains(&func.as_str()) || set.contains(func)
                    }
                    _ => false,
                })
            });
            if ok {
                set.insert(f.name.clone());
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

pub fn hoist_seq_metadata(m: &mut Module) {
    let transparent = transparent_funcs(m);
    for f in &mut m.funcs {
        hoist_in_func(f, &transparent);
    }
}

fn hoist_in_func(f: &mut Func, transparent: &HashSet<String>) {
    // Applying one loop's hoist only ever APPENDS a block and edits existing
    // `Call` instructions in place -- it never removes or renumbers a block
    // -- so every OTHER loop's back edge, discovered from the structure
    // before this one was touched, is still exactly where it was. But an
    // inner loop's freshly-inserted preheader can become part of an outer
    // loop's body, which changes what the outer loop's safety scan sees, so
    // recompute from scratch and restart after every successful hoist,
    // rather than trying to patch the analysis up in place.
    loop {
        let preds = predecessors(f);
        let defs = def_blocks(f);
        let doms = Doms::new(f);
        let mut applied = false;
        for (h, latches) in loop_headers(f, &doms) {
            // More than one back edge into the same header: a loop with an
            // extra `continue`-shaped latch, most likely. Left alone -- see
            // the file comment. A loop headed by the entry block has no
            // edge from outside to put a preheader on.
            if latches.len() != 1 || h == f.entry {
                continue;
            }
            let set = natural_loop(&preds, h, latches[0]);
            let frozen = frozen_across(f, h, &set, &doms);
            if try_hoist_loop(f, h, &set, &preds, &defs, transparent, &frozen) {
                applied = true;
                break;
            }
        }
        if !applied {
            break;
        }
    }
}

/// Whether this instruction's effect on some OTHER object might not be
/// nothing -- specifically, whether it could reallocate or replace an
/// `Array`/`List`/`bytes`' storage, or write a field, in a way the loop
/// passes have not accounted for. `true` disqualifies the whole loop it is
/// found in, for everything but a `str` and a frozen object.
pub fn is_opaque(i: &Inst, transparent: &HashSet<String>) -> bool {
    match i {
        Inst::CallIface { .. }
        | Inst::Spawn { .. }
        | Inst::RcDec { .. }
        | Inst::ParseInto { .. } => true,
        Inst::Call { func, .. } => {
            !SAFE_CALLS.contains(&func.as_str()) && !transparent.contains(func)
        }
        _ => false,
    }
}

/// The objects that are frozen for the whole of the loop `set` headed by
/// `header`, so that no call it makes can change them (perf-board item 2,
/// docs/const-decision.md): a module constant (`KConst`, immortal), a
/// `const` local (`rt_snapshot`'s result, frozen for good, or `rt_view`'s,
/// which nothing changes from there on), a `const`
/// parameter (nothing changes it during the call), and an object a `const` block
/// froze, when the loop lies inside the block's region (`freeze_region`). A
/// loop that itself enters or leaves a `const` block gets no block roots at
/// all: nothing computed on "this cannot change" survives the block's end
/// (const-decision.md, "What a block does not promise").
///
/// Every freeze is deep, so whatever a `Ref` field or a `List` element of a
/// frozen object holds is frozen as long as the object is; those join the
/// set too. For a permanent root (constant, `const` local or parameter) a
/// load anywhere in the function counts. For a block root only a load that
/// runs inside that block's region counts: a `Ref` loaded from the object
/// before the block may since have been replaced in its parent, so the
/// freeze never reached it and the loop may still grow it.
pub fn frozen_across(
    f: &Func,
    header: BlockId,
    set: &HashSet<BlockId>,
    doms: &Doms,
) -> HashSet<Value> {
    let mut frozen: HashSet<Value> = f.frozen_params.iter().copied().collect();
    let crosses_block = f.blocks.iter().any(|b| {
        set.contains(&b.id)
            && b.insts.iter().any(|i| {
                matches!(i, Inst::Call { func, .. }
                    if func == "rt_freeze_enter" || func == "rt_freeze_leave")
            })
    });
    // Each block root with its region.
    let mut regions: Vec<(Value, Region)> = Vec::new();
    for b in &f.blocks {
        for (k, i) in b.insts.iter().enumerate() {
            match i {
                Inst::KConst { dst, .. } => {
                    frozen.insert(*dst);
                }
                Inst::Call {
                    dst: Some(d), func, ..
                } if func == "rt_snapshot" || func == "rt_view" => {
                    frozen.insert(*d);
                }
                Inst::Call {
                    dst: Some(took),
                    func,
                    args,
                } if func == "rt_freeze_enter"
                    && !crosses_block
                    && !set.contains(&b.id)
                    && doms.dominates(b.id, header) =>
                {
                    let r = freeze_region(f, b.id, k, *took, doms);
                    if r.get(&header) == Some(&(0, usize::MAX)) {
                        regions.push((args[0], r));
                    }
                }
                _ => {}
            }
        }
    }
    close_over_loads(f, &mut frozen, None);
    for (root, r) in &regions {
        let mut inner: HashSet<Value> = frozen.clone();
        inner.insert(*root);
        close_over_loads(f, &mut inner, Some(r));
        frozen.extend(inner);
    }
    frozen
}

/// Add to `frozen` every `Ref` loaded (a field, or a `List` element) from an
/// object in it, until nothing changes. With a region, only loads that run
/// inside it count.
pub fn close_over_loads(f: &Func, frozen: &mut HashSet<Value>, region: Option<&Region>) {
    loop {
        let before = frozen.len();
        for b in &f.blocks {
            let (lo, hi) = match region {
                None => (0, usize::MAX),
                Some(r) => match r.get(&b.id) {
                    Some(x) => *x,
                    None => continue,
                },
            };
            for (k, i) in b.insts.iter().enumerate() {
                if k < lo || k >= hi {
                    continue;
                }
                match i {
                    Inst::LoadField { dst, obj, .. }
                        if frozen.contains(obj) && f.ty_of(*dst).is_managed() =>
                    {
                        frozen.insert(*dst);
                    }
                    Inst::Call {
                        dst: Some(d),
                        func,
                        args,
                    } if func == "rt_index_get"
                        && frozen.contains(&args[0])
                        && f.ty_of(*d).is_managed() =>
                    {
                        frozen.insert(*d);
                    }
                    _ => {}
                }
            }
        }
        if frozen.len() == before {
            return;
        }
    }
}

/// The instructions that run while a `const` block holds its freeze: for
/// each block, the half-open range `[lo, hi)` of instruction indexes (`hi`
/// is `usize::MAX` when the block stays inside up to its terminator).
pub type Region = HashMap<BlockId, (usize, usize)>;

/// The region of the `rt_freeze_enter` at instruction `k` of block `from`
/// whose result is `took`: every point reached from just after the enter
/// without passing the `rt_freeze_leave(took)` that closes it, in a block
/// the enter dominates, and not reachable from that leave again without
/// first passing the enter.
pub fn freeze_region(f: &Func, from: BlockId, k: usize, took: Value, doms: &Doms) -> Region {
    let leave_at = |b: BlockId, skip: usize| {
        f.blocks[b.0 as usize]
            .insts
            .iter()
            .enumerate()
            .skip(skip)
            .find(|(_, i)| {
                matches!(i, Inst::Call { func, args, .. }
                    if func == "rt_freeze_leave" && args.get(1) == Some(&took))
            })
            .map(|(n, _)| n)
    };
    let mut region: Region = HashMap::new();
    if let Some(n) = leave_at(from, k + 1) {
        region.insert(from, (k + 1, n));
        return region;
    }
    region.insert(from, (k + 1, usize::MAX));
    let mut leave_blocks: Vec<BlockId> = Vec::new();
    let mut stack: Vec<BlockId> = successors(&f.blocks[from.0 as usize].term);
    while let Some(b) = stack.pop() {
        if region.contains_key(&b) {
            continue;
        }
        match leave_at(b, 0) {
            Some(n) => {
                region.insert(b, (0, n));
                leave_blocks.push(b);
            }
            None => {
                region.insert(b, (0, usize::MAX));
                stack.extend(successors(&f.blocks[b.0 as usize].term));
            }
        }
    }
    // What runs after a leave, up to the next pass through the enter, is
    // outside, even where a path from inside reaches it too.
    let mut after: HashSet<BlockId> = HashSet::new();
    let mut stack: Vec<BlockId> = leave_blocks
        .iter()
        .flat_map(|b| successors(&f.blocks[b.0 as usize].term))
        .collect();
    while let Some(b) = stack.pop() {
        if b == from || !after.insert(b) {
            continue;
        }
        stack.extend(successors(&f.blocks[b.0 as usize].term));
    }
    region.retain(|b, _| *b == from || (doms.dominates(from, *b) && !after.contains(b)));
    region
}

fn try_hoist_loop(
    f: &mut Func,
    header: BlockId,
    set: &HashSet<BlockId>,
    preds: &HashMap<BlockId, Vec<BlockId>>,
    defs: &HashMap<Value, BlockId>,
    transparent: &HashSet<String>,
    frozen: &HashSet<Value>,
) -> bool {
    // An opaque instruction leaves the loop's `str`s alone: a `str` never
    // changes, whatever runs, so its pointer and length stay right across
    // any call. Only the `Array`/`List`/`bytes` hoist needs a clean loop.
    let opaque = f
        .blocks
        .iter()
        .any(|b| set.contains(&b.id) && b.insts.iter().any(|i| is_opaque(i, transparent)));
    // A frozen object cannot change either, whatever runs, for as long as
    // the freeze lasts -- and `frozen_across` only names objects frozen for
    // the whole loop.
    let steady = |o: Value| !opaque || frozen.contains(&o);

    // Loop-invariant: this IR is SSA, so a `Value` is written exactly once,
    // ever. If that one write is outside the loop (or it is a function
    // parameter, which lives on the entry block and is never "inside" a
    // loop unless the whole function is one), the value cannot change
    // between iterations, full stop -- no aliasing question to ask.
    //
    // A module constant is read with a `KConst` where it is used, which can
    // be inside the loop: a fresh `Value` every iteration, but always the
    // same immortal static object, so it counts as invariant too, and the
    // preheader reads its own `KConst` of it.
    let mut kin: HashMap<Value, u32> = HashMap::new();
    for b in f.blocks.iter().filter(|b| set.contains(&b.id)) {
        for i in &b.insts {
            if let Inst::KConst { dst, idx } = i {
                kin.insert(*dst, *idx);
            }
        }
    }
    let invariant =
        |o: Value| kin.contains_key(&o) || defs.get(&o).is_none_or(|bl| !set.contains(bl));

    let mut seq: Vec<Value> = Vec::new();
    let mut bytes: Vec<Value> = Vec::new();
    let mut strs: Vec<Value> = Vec::new();
    for b in &f.blocks {
        if !set.contains(&b.id) {
            continue;
        }
        for i in &b.insts {
            let Inst::Call { func, args, .. } = i else {
                continue;
            };
            match func.as_str() {
                "rt_index_get" | "rt_index_set"
                    if steady(args[0]) && invariant(args[0]) && !seq.contains(&args[0]) =>
                {
                    seq.push(args[0]);
                }
                "rt_bytes_get" | "rt_bytes_set"
                    if steady(args[0]) && invariant(args[0]) && !bytes.contains(&args[0]) =>
                {
                    bytes.push(args[0]);
                }
                "rt_str_byte_at" if invariant(args[0]) && !strs.contains(&args[0]) => {
                    strs.push(args[0]);
                }
                _ => {}
            }
        }
    }
    if seq.is_empty() && bytes.is_empty() && strs.is_empty() {
        return false;
    }

    // The header's parameter TYPES, read before anything below starts
    // mutating `f.types` -- `f.block(header)` and `f.types.push` cannot be
    // live at once.
    let header_param_types: Vec<IrTy> = f.blocks[header.0 as usize]
        .params
        .iter()
        .map(|p| f.ty_of(*p))
        .collect();
    let ph_params: Vec<Value> = header_param_types
        .into_iter()
        .map(|t| {
            let v = Value(f.types.len() as u32);
            f.types.push(t);
            v
        })
        .collect();

    let mut ph_insts = Vec::new();
    let mut seq_map: HashMap<Value, (Value, Value)> = HashMap::new();
    for &o in &seq {
        let src = ph_object(f, &mut ph_insts, &kin, o);
        let ptr = Value(f.types.len() as u32);
        f.types.push(IrTy::I64);
        ph_insts.push(Inst::Call {
            dst: Some(ptr),
            func: "rt_seq_data_addr".to_string(),
            args: vec![src],
        });
        let len = Value(f.types.len() as u32);
        f.types.push(IrTy::I64);
        ph_insts.push(Inst::Call {
            dst: Some(len),
            func: "rt_len_of".to_string(),
            args: vec![src],
        });
        seq_map.insert(o, (ptr, len));
    }
    let mut bytes_map: HashMap<Value, (Value, Value)> = HashMap::new();
    for &o in &bytes {
        let src = ph_object(f, &mut ph_insts, &kin, o);
        let ptr = Value(f.types.len() as u32);
        f.types.push(IrTy::I64);
        ph_insts.push(Inst::Call {
            dst: Some(ptr),
            func: "rt_bytes_data_addr".to_string(),
            args: vec![src],
        });
        let len = Value(f.types.len() as u32);
        f.types.push(IrTy::I64);
        ph_insts.push(Inst::Call {
            dst: Some(len),
            func: "rt_bytes_len".to_string(),
            args: vec![src],
        });
        bytes_map.insert(o, (ptr, len));
    }
    let mut str_map: HashMap<Value, (Value, Value)> = HashMap::new();
    for &o in &strs {
        let ptr = Value(f.types.len() as u32);
        f.types.push(IrTy::I64);
        ph_insts.push(Inst::Call {
            dst: Some(ptr),
            func: "rt_str_data_addr".to_string(),
            args: vec![o],
        });
        let len = Value(f.types.len() as u32);
        f.types.push(IrTy::I64);
        ph_insts.push(Inst::Call {
            dst: Some(len),
            func: "rt_len".to_string(),
            args: vec![o],
        });
        str_map.insert(o, (ptr, len));
    }

    let ph_id = BlockId(f.blocks.len() as u32);
    f.blocks.push(Block {
        id: ph_id,
        params: ph_params.clone(),
        insts: ph_insts,
        term: Term::Jump {
            to: header,
            args: ph_params,
        },
    });

    // Redirect every entry into the loop from OUTSIDE it through the new
    // preheader instead; the latch keeps jumping straight to the header.
    if let Some(ext) = preds.get(&header) {
        for &p in ext {
            if !set.contains(&p) {
                redirect(&mut f.blocks[p.0 as usize].term, header, ph_id);
            }
        }
    }

    // Rewrite every access inside the loop to use the hoisted pointer and
    // length. A store's frozen check still names the object -- only the
    // bounds check and the dereference move.
    // The loop's own reads of those lengths are the one read before it: a
    // number less to keep, and `i < xs.size()` then is about the very length
    // `xs[i]` is checked against (src/middle/facts.rs).
    let mut same: HashMap<Value, Value> = HashMap::new();
    for b in f.blocks.iter_mut().filter(|b| set.contains(&b.id)) {
        b.insts.retain(|i| {
            let Inst::Call {
                dst: Some(d),
                func,
                args,
            } = i
            else {
                return true;
            };
            let map = match func.as_str() {
                "rt_len_of" => &seq_map,
                "rt_bytes_len" => &bytes_map,
                "rt_len" => &str_map,
                _ => return true,
            };
            let Some((_, len)) = map.get(&args[0]) else {
                return true;
            };
            same.insert(*d, *len);
            false
        });
    }
    rename_uses(f, &same);

    for b in &mut f.blocks {
        if !set.contains(&b.id) {
            continue;
        }
        for i in &mut b.insts {
            let Inst::Call { func, args, .. } = i else {
                continue;
            };
            match func.as_str() {
                "rt_index_get" => {
                    if let Some(&(ptr, len)) = seq_map.get(&args[0]) {
                        let idx = args[1];
                        *func = "rt_index_get_at".to_string();
                        *args = vec![ptr, len, idx];
                    }
                }
                "rt_index_set" => {
                    if let Some(&(ptr, len)) = seq_map.get(&args[0]) {
                        let (o, idx, v) = (args[0], args[1], args[2]);
                        *func = "rt_index_set_at".to_string();
                        *args = vec![o, ptr, len, idx, v];
                    }
                }
                "rt_bytes_get" => {
                    if let Some(&(ptr, len)) = bytes_map.get(&args[0]) {
                        let idx = args[1];
                        *func = "rt_bytes_get_at".to_string();
                        *args = vec![ptr, len, idx];
                    }
                }
                "rt_bytes_set" => {
                    if let Some(&(ptr, len)) = bytes_map.get(&args[0]) {
                        let (o, idx, v) = (args[0], args[1], args[2]);
                        *func = "rt_bytes_set_at".to_string();
                        *args = vec![o, ptr, len, idx, v];
                    }
                }
                "rt_str_byte_at" => {
                    if let Some(&(ptr, len)) = str_map.get(&args[0]) {
                        let idx = args[1];
                        *func = "rt_str_byte_at_ptr".to_string();
                        *args = vec![ptr, len, idx];
                    }
                }
                _ => {}
            }
        }
    }

    true
}

/// The object the preheader reads `o`'s metadata from: `o` itself, or for
/// a module constant read inside the loop, a `KConst` of the same static.
fn ph_object(f: &mut Func, ph: &mut Vec<Inst>, kin: &HashMap<Value, u32>, o: Value) -> Value {
    match kin.get(&o) {
        Some(&idx) => {
            let ty = f.ty_of(o);
            let v = crate::middle::loops::new_value(f, ty);
            ph.push(Inst::KConst { dst: v, idx });
            v
        }
        None => o,
    }
}
