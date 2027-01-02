//! Instructions: one IR instruction to C, and the jumps between blocks.

use super::types::{
    arena_hold, boxed_tag, elem_info, emit_enum_slot_switch_on, from_slot, method_table, object,
    release, retain, to_slot, type_info, typed, value_tag,
};
use super::*;
use crate::middle::ir::{
    arena_call, known_call, plain_call, room_call, stack_call, BitCount, Place, Rt,
};

pub(super) fn emit_inst(
    o: &mut String,
    f: &crate::middle::ir::Func,
    types: &[TypeDef],
    i: &Inst,
    ffi: &Ffi,
    hw: &super::heapwatch::At,
) {
    match i {
        Inst::FConst { dst, val } => {
            // 17 significant digits round-trips any double exactly, and the
            // hex form would be exact but unreadable in emitted source.
            // `inf` and `nan` cannot appear: a literal that does not fit is
            // rejected by the lexer, and arithmetic producing them happens at
            // run time, not here.
            writeln!(o, "    {dst} = {val:.17e};").unwrap();
        }
        Inst::IConst { dst, val } => {
            // INT64_MIN has no positive literal form in C; write it as an
            // expression the preprocessor already defines correctly.
            if *val == i64::MIN {
                writeln!(o, "    {dst} = INT64_MIN;").unwrap();
            } else {
                writeln!(o, "    {dst} = INT64_C({val});").unwrap();
            }
        }
        Inst::BConst { dst, val } => {
            writeln!(o, "    {dst} = {};", if *val { "true" } else { "false" }).unwrap();
        }
        Inst::SConst { dst, idx } => {
            writeln!(o, "    {dst} = (Obj *)&str{idx};").unwrap();
        }
        // The static is `const` -- it lives in read-only memory -- and an
        // `Obj *` is not. Casting the qualifier away is defined as long as
        // nothing writes through the pointer, and nothing does: the refcount
        // operations return early on RC_F_IMMORTAL, and every runtime path that
        // would change a collection traps on one first (runtime/rt.c,
        // `rt_check_mutable`).
        Inst::KConst { dst, idx } => {
            writeln!(o, "    {dst} = (Obj *)&k{idx};").unwrap();
        }
        Inst::Arith { dst, op, lhs, rhs } => {
            if f.ty_of(*dst) == IrTy::F64 {
                // IEEE: no trap, no checked helper. Overflow is an infinity
                // and 0.0/0.0 is a NaN, which is the defined answer rather
                // than a fault -- unlike the integer case, where wrapping
                // would be the silent wrong answer.
                writeln!(o, "    {dst} = {lhs} {} {rhs};", op.c_op()).unwrap();
            } else {
                writeln!(o, "    {dst} = {}({lhs}, {rhs});", op.rt_fn()).unwrap();
            }
        }
        Inst::ICmp { dst, cmp, lhs, rhs } => {
            // NOT for a float: `x == x` is FALSE when x is a NaN, so the
            // answer does depend on the value and the fold would be wrong.
            // The C compilers do not warn about a self-comparison on a
            // double for exactly the same reason.
            if lhs == rhs && f.ty_of(*lhs) != IrTy::F64 {
                // `x == x` is a warning under -Wall (-Wtautological-compare)
                // on both gcc and clang, and the warning gate reads any
                // warning as a failure. The answer does not depend on the
                // value, so emit the answer. Comparing a name with itself is
                // odd but legal, and the emitter is not the place to say so.
                let val = cmp.holds_for_equal_operands();
                writeln!(o, "    {dst} = {};", if val { "true" } else { "false" }).unwrap();
            } else {
                writeln!(o, "    {dst} = ({lhs} {} {rhs});", cmp.c_op()).unwrap();
            }
        }
        Inst::Not { dst, src } => {
            writeln!(o, "    {dst} = !{src};").unwrap();
        }
        // The C builtins are undefined for 0 (ctz/clz) and take an unsigned
        // operand; the language defines 0 as 64 zeros, so guard it here.
        Inst::BitCount { dst, op, src } => match op {
            BitCount::Ones => writeln!(
                o,
                "    {dst} = (int64_t)__builtin_popcountll((uint64_t){src});"
            )
            .unwrap(),
            BitCount::TrailingZeros => writeln!(
                o,
                "    {dst} = {src} == 0 ? INT64_C(64) : (int64_t)__builtin_ctzll((uint64_t){src});"
            )
            .unwrap(),
            BitCount::LeadingZeros => writeln!(
                o,
                "    {dst} = {src} == 0 ? INT64_C(64) : (int64_t)__builtin_clzll((uint64_t){src});"
            )
            .unwrap(),
        },
        Inst::Simd { dst, op, args } => super::simd::emit_inst(o, *dst, *op, args),
        Inst::Call { dst, func, args } => {
            // An accessor without some of its checks is the accessor, told
            // which (runtime/rt.h, RT_KNOWN_INDEX).
            let (plain, known) = match known_call(func) {
                Some((base, known)) => (base.to_string(), known),
                None => (func.clone(), ""),
            };
            let func = &plain;
            // Blocking FFI (docs/concurrency-decision.md, "Blocking FFI",
            // Phase 3): a genuine `prim` call -- the ONLY way emitted code
            // reaches outside the runtime's own control, where `O_NONBLOCK`
            // is a no-op on a regular file and `getaddrinfo` is synchronous
            // by specification -- is wrapped in rt_enter_blocking() and
            // rt_exit_blocking(), unconditionally, every single call site,
            // the same "always correct, always emitted" discipline the
            // stack probe (emit_func, above) uses. `prim_targets` is exactly
            // the set of runtime symbols a `prim` declaration's call sites
            // produce (see `ir::Module::prim_targets`'s doc comment for why
            // an ordinary internal runtime helper call like `rt_concat` or
            // `rt_chan_send` -- same `rt_`-prefixed shape at this point --
            // is NOT in this set and so is correctly left unwrapped: it
            // never leaves this runtime's own control and so can never
            // block on an external syscall the way a `prim` can).
            let is_ffi = ffi.prim_targets.contains(func.as_str());
            if let Some(n) = ffi.natives.get(func.as_str()) {
                // `prim "c"` (docs/ffi-decision.md): the checked native call,
                // wrapped in the blocking handoff unless `nonblocking`. The
                // wrap goes outside the checks' block, around the call only,
                // by being part of the same text; see native.rs.
                native::emit_native_call(o, n, func, dst.as_ref(), args, is_ffi);
                return;
            }
            // Heap watch: an object the runtime makes during this call is
            // counted against this line (rt.h, rt_hw_at).
            if crate::middle::ir::rt_call_allocates(func) {
                writeln!(o, "    rt_hw_at({});", hw.loc).unwrap();
            }
            // `o[i] = v` of a reference: heap watch's store hook first
            // (rt.h, rt_hw_store_elem), which reads the element it replaces.
            let stored = match func.as_str() {
                "rt_index_set" => Some((args[0], args[1], args[2])),
                "rt_index_set_at" => Some((args[0], args[3], args[4])),
                _ => None,
            };
            if let Some((seq, index, val)) = stored {
                let t = f.ty_of(val);
                if t.is_managed() {
                    let val = object(&val.to_string(), t);
                    writeln!(o, "    rt_hw_store_elem({seq}, {index}, {val});").unwrap();
                }
            }
            match func.as_str() {
                // Told what both objects are, like the functions below.
                "rt_arena_hold" => {
                    let (h, c) = (args[0], args[1]);
                    let hold = arena_hold(
                        types,
                        &h.to_string(),
                        f.ty_of(h),
                        &c.to_string(),
                        f.ty_of(c),
                    );
                    writeln!(o, "    {hold};").unwrap();
                    return;
                }
                "rt_arena_unhold" => {
                    let old = object(&args[1].to_string(), f.ty_of(args[1]));
                    writeln!(o, "    rt_arena_unhold({}, {old});", args[0]).unwrap();
                    return;
                }
                // Nothing is there until the function called next has built
                // it, and it may have nothing to build.
                "rt_stack_room" => {
                    let r = dst.expect("a place has a name");
                    writeln!(o, "    {r}_at.hdr = (Obj){{0}};").unwrap();
                    writeln!(o, "    {r} = &{r}_at.hdr;").unwrap();
                    return;
                }
                _ => {}
            }
            // Where the object goes that this makes, if not on the heap.
            let place = if arena_call(func).is_some() {
                Place::Arena(args[0])
            } else if room_call(func).is_some() {
                Place::Room(args[0])
            } else if stack_call(func).is_some() {
                Place::Stack
            } else {
                Place::Heap
            };
            let func = &plain_call(func).to_string();
            let args = match place {
                Place::Arena(_) | Place::Room(_) => &args[1..],
                _ => &args[..],
            };
            if is_ffi {
                writeln!(o, "    rt_enter_blocking();").unwrap();
            }
            // Runtime helpers are already C names; user functions are IR
            // names and need escaping and the prefix.
            let callee = if func.starts_with("rt_") {
                runtime_name(f, func, dst.as_ref(), args)
            } else {
                c_name(func)
            };
            let callee = match (place, callee.strip_suffix('2')) {
                (Place::Heap, _) => callee,
                (_, Some(one)) => format!("{one}_in2"),
                (_, None) => format!("{callee}_in"),
            };
            let callee = if known.is_empty() {
                callee
            } else {
                format!("{callee}_known")
            };
            // The channel runtime is typed in terms of Chan *, and a slot is
            // 64 bits: the compiler knows the element type statically, so a
            // reference rides as its pointer with no tagging.
            let mut a: Vec<String> = args
                .iter()
                .enumerate()
                .map(|(i, v)| match (func.as_str(), i) {
                    // These are told what the object is: its header does
                    // not say (runtime/rt.h, struct Obj).
                    (
                        "rt_check_unique" | "rt_freeze_enter" | "rt_snapshot" | "rt_clone"
                        | "rt_stack_drop",
                        0,
                    ) => {
                        typed(types, &v.to_string(), f.ty_of(*v))
                    }
                    (
                        "rt_freeze_leave" | "rt_hw_send" | "rt_hw_receive" | "rt_hw_forever",
                        0,
                    ) => object(&v.to_string(), f.ty_of(*v)),
                    ("rt_chan_send", 0) | ("rt_chan_recv", 0) | ("rt_chan_close", 0) => {
                        format!("(Chan *){v}")
                    }
                    // Everything below takes a generic slot: one machine
                    // word whatever the element type is.
                    ("rt_chan_send", 1)
                    | ("rt_index_set", 2)
                    // The hoisted-pointer accessor (src/middle/hoist.rs,
                    // "rt_index_set_at(o, ptr, len, i, v)"): same value,
                    // shifted two slots by the extra `ptr`/`len` arguments.
                    | ("rt_index_set_at", 4)
                    | ("rt_list_push", 1)
                    | ("rt_list_insert", 2)
                    | ("rt_seq_contains", 1)
                    | ("rt_seq_index_of", 1)
                    | ("rt_array_new", 1)
                    | ("rt_list_repeat", 1)
                    | ("rt_array_put", 2)
                    | ("rt_map_set", 1)
                    | ("rt_map_set", 2)
                    | ("rt_map_get", 1)
                    | ("rt_map_has", 1)
                    | ("rt_map_remove", 1)
                        if matches!(f.ty_of(*v), IrTy::Ref(_) | IrTy::F64) =>
                    {
                        to_slot(&v.to_string(), f.ty_of(*v))
                    }
                    _ => v.to_string(),
                })
                .collect();
            // A collection names its elements' type, once for all of them.
            if let Some(d) = dst {
                match (func.as_str(), f.ty_of(*d)) {
                    (
                        "rt_array_new" | "rt_array_blank" | "rt_list_new" | "rt_list_repeat"
                        | "rt_chan_new",
                        t,
                    ) => a.push(elem_info(types, t)),
                    ("rt_map_new", IrTy::Ref(Rt::Map(m) | Rt::OrderedMap(m))) => {
                        let kv = &types[m as usize].fields;
                        a.push(type_info(types, kv[0].1));
                        a.push(type_info(types, kv[1].1));
                    }
                    (
                        "rt_flat_new" | "rt_flat_array",
                        IrTy::Ref(Rt::FlatList(l) | Rt::FlatArray(l)),
                    ) => {
                        let item = types[l as usize].fields[0].1;
                        a.push(type_info(types, item));
                        a.push(item_size(item));
                    }
                    ("rt_arena_new", t) => {
                        a.push(group(types, t).to_string());
                        a.push(type_info(types, t));
                    }
                    _ => {}
                }
                match place {
                    Place::Heap => {}
                    Place::Arena(arena) => {
                        let group = group(types, f.ty_of(*d));
                        a.insert(0, format!("(RtPlace){{ {arena}, {group} }}"));
                    }
                    Place::Stack => {
                        let ti = type_info(types, f.ty_of(*d));
                        writeln!(o, "    {d}_at.hdr = RT_STACK_HDR({ti});").unwrap();
                        a.insert(0, format!("(RtPlace){{ &{d}_at.hdr, 0 }}"));
                    }
                    Place::Room(r) => {
                        let ti = type_info(types, f.ty_of(*d));
                        writeln!(o, "    *{r} = RT_STACK_HDR({ti});").unwrap();
                        a.insert(0, format!("(RtPlace){{ {r}, 0 }}"));
                    }
                }
            }
            if !known.is_empty() {
                let flags = known.chars().map(|c| match c {
                    'i' => "RT_KNOWN_INDEX",
                    'v' => "RT_KNOWN_BYTE",
                    'm' => "RT_KNOWN_MUTABLE",
                    c => unreachable!("no check is called {c}"),
                });
                a.push(flags.collect::<Vec<_>>().join(" | "));
            }
            // Inline, with the size of an item as a constant.
            if matches!(func.as_str(), "rt_flat_at" | "rt_flat_push" | "rt_flat_put") {
                let IrTy::Ref(Rt::FlatList(l) | Rt::FlatArray(l)) = f.ty_of(args[0]) else {
                    unreachable!("{func} of no flat collection")
                };
                a.push(item_size(types[l as usize].fields[0].1));
            }
            match dst {
                // The same object under a second name.
                Some(d) if func == "rt_view" => writeln!(o, "    {d} = {};", args[0]).unwrap(),
                // A snapshot of an interface value is the same type's object.
                Some(d) if func == "rt_snapshot" && matches!(f.ty_of(*d), IrTy::Iface(_)) => {
                    let src = args[0];
                    writeln!(o, "    {d}.o = {callee}({});", a.join(", ")).unwrap();
                    writeln!(o, "    {d}.vt = {src}.vt;").unwrap();
                }
                Some(d)
                    if matches!(
                        func.as_str(),
                        "rt_chan_recv"
                            | "rt_index_get"
                            | "rt_index_get_at"
                            | "rt_list_pop"
                            | "rt_list_remove_at"
                            | "rt_map_get"
                            | "rt_map_key_at"
                            | "rt_map_val_at"
                    ) && matches!(f.ty_of(*d), IrTy::Ref(_) | IrTy::F64) =>
                {
                    let call = format!("{callee}({})", a.join(", "));
                    writeln!(o, "    {d} = {};", from_slot(&call, f.ty_of(*d))).unwrap()
                }
                Some(d)
                    if matches!(
                        func.as_str(),
                        "rt_chan_new"
                            | "rt_array_new"
                            | "rt_array_blank"
                            | "rt_list_new"
                            | "rt_list_repeat"
                            | "rt_map_keys"
                            | "rt_map_values"
                    ) =>
                {
                    writeln!(o, "    {d} = (Obj *){callee}({});", a.join(", ")).unwrap()
                }
                Some(d) => writeln!(o, "    {d} = {callee}({});", a.join(", ")).unwrap(),
                None => writeln!(o, "    {callee}({});", a.join(", ")).unwrap(),
            }
            if is_ffi {
                writeln!(o, "    rt_exit_blocking();").unwrap();
            }
        }
        Inst::Alloc { dst, tid, place } => {
            // A field-less type is built once, statically, and every
            // construction hands back that one immortal object -- no malloc,
            // no refcount traffic, nothing to free. The lowering does not
            // need to know: it still emits an Alloc and the rc_inc/rc_dec
            // pairs around it, and both are a compare-and-return on an
            // immortal. See TypeDef::is_immortal_singleton.
            if types[*tid as usize].is_immortal_singleton() {
                writeln!(o, "    {dst} = &imm_T{tid}.hdr;").unwrap();
            } else {
                let ti = hw.sites.ti(*tid, hw.loc);
                alloc(o, types, *dst, *tid, &ti, place);
            }
        }
        Inst::EnumPack {
            dst,
            tid,
            tag,
            args,
            place,
        } => {
            // A value enum is built in place: no allocation, no refcount, no
            // slot packing -- each payload goes into its own typed member of
            // the variant's union arm (docs/value-enums.md §3).
            if types[*tid as usize].is_value {
                // The OS-errno variant has no union member at all
                // (`emit_enum_body`) -- its one `int` argument is the errno,
                // and it goes straight into the tag's low 32 bits instead,
                // behind the reserved high bit. See `TypeDef::os_errno_variant`.
                if types[*tid as usize].os_errno_variant(*tag as usize) {
                    writeln!(
                        o,
                        "    {dst}.tag = INT64_C({base}) | (int64_t)(uint32_t){arg};",
                        base = crate::middle::ir::OS_ERRNO_TAG_BASE,
                        arg = args[0],
                    )
                    .unwrap();
                    return;
                }
                writeln!(o, "    {dst}.tag = {tag};").unwrap();
                for (k, a) in args.iter().enumerate() {
                    writeln!(o, "    {dst}.u.v{tag}.p{k} = {a};").unwrap();
                }
                return;
            }
            // A payload-free tag of a boxed enum has nothing to distinguish
            // one construction from another, so every one of them yields the
            // same shared, immortal object instead of a fresh `rt_alloc` --
            // see `TypeDef::is_immortal_variant` (docs/perf-board.md item 5).
            // If it is the enum's only one, not even that: NULL says it
            // (`TypeDef::null_variant`). `Option.None` is the case this
            // exists for.
            if types[*tid as usize].null_variant() == Some(*tag as usize) {
                writeln!(o, "    {dst} = NULL;").unwrap();
                return;
            }
            if types[*tid as usize].is_immortal_variant(*tag as usize) {
                writeln!(o, "    {dst} = &imm_T{tid}_v{tag}.hdr;").unwrap();
                return;
            }
            let ti = hw.sites.ti(*tid, hw.loc);
            alloc(o, types, *dst, *tid, &ti, place);
            let t = &types[*tid as usize];
            writeln!(
                o,
                "    {} = {tag};",
                boxed_tag(t, &format!("((T{tid} *){dst})"))
            )
            .unwrap();
            for (k, a) in args.iter().enumerate() {
                writeln!(o, "    ((T{tid} *){dst})->u.v{tag}.p{k} = {a};").unwrap();
            }
            // Heap watch: each reference the new enum holds.
            for (k, a) in args.iter().enumerate() {
                let t = f.ty_of(*a);
                if t.is_managed() {
                    let a = object(&a.to_string(), t);
                    writeln!(
                        o,
                        "    rt_hw_store_fresh({dst}, {a}, offsetof(T{tid}, u.v{tag}.p{k}));"
                    )
                    .unwrap();
                }
            }
        }
        Inst::ParseInto { ok, dst, func, src } => {
            writeln!(o, "    {ok} = {func}({src}, &{dst});").unwrap();
        }
        Inst::EnumTag { dst, obj, tid } => {
            if types[*tid as usize].is_value {
                writeln!(o, "    {dst} = {obj}.tag;").unwrap();
                return;
            }
            let t = &types[*tid as usize];
            writeln!(o, "    {dst} = {};", value_tag(t, *tid, &obj.to_string())).unwrap();
        }
        Inst::EnumPayload {
            dst,
            obj,
            tid,
            tag,
            idx,
        } => {
            // For a value enum the member is already the right type, so there
            // is nothing to unpack: the tag the lowering had in hand picks the
            // union arm.
            if types[*tid as usize].is_value {
                // The OS-errno variant's payload has no union member to read
                // (`emit_enum_body`) -- it lives in the tag's low 32 bits,
                // behind the reserved high bit `Inst::EnumPack` set.
                if types[*tid as usize].os_errno_variant(*tag as usize) {
                    writeln!(o, "    {dst} = {obj}.tag & INT64_C(0xFFFFFFFF);").unwrap();
                    return;
                }
                writeln!(o, "    {dst} = {obj}.u.v{tag}.p{idx};").unwrap();
                return;
            }
            writeln!(o, "    {dst} = ((T{tid} *){obj})->u.v{tag}.p{idx};").unwrap();
        }
        // A second object with the same tag and the same payload, each
        // reference in it retained once more -- `clone` on an enum. Which
        // slots hold references depends on the tag, so the retains switch on
        // it, the same way the drop and walk functions do.
        Inst::EnumClone {
            dst,
            src,
            tid,
            place,
        } => {
            let t = &types[*tid as usize];
            let ti = hw.sites.ti(*tid, hw.loc);
            // NULL has no second object, and needs none.
            let nullable = t.null_variant().is_some();
            if nullable {
                writeln!(o, "    {dst} = NULL;").unwrap();
                writeln!(o, "    if ({src} != NULL) {{").unwrap();
            }
            alloc(o, types, *dst, *tid, &ti, place);
            let to = boxed_tag(t, &format!("((T{tid} *){dst})"));
            let from = boxed_tag(t, &format!("((T{tid} *){src})"));
            writeln!(o, "    {to} = {from};").unwrap();
            if t.variants.iter().any(|v| !v.payload.is_empty()) {
                // One assignment: the union is whatever the tag says it is,
                // and copying the whole of it copies that.
                writeln!(o, "    ((T{tid} *){dst})->u = ((T{tid} *){src})->u;").unwrap();
            }
            emit_enum_slot_switch_on(o, t, dst, *tid, |p, _, ty| {
                format!("{};", retain(types, p, ty))
            });
            // Heap watch: the clone holds what the original did.
            writeln!(o, "    rt_hw_fresh({dst});").unwrap();
            if nullable {
                writeln!(o, "    }}").unwrap();
            }
        }
        Inst::EnumTake { obj, tid, tag, idx } => {
            // The slot's +1 has gone to whoever read it; clearing it is what
            // stops the enum releasing the value a second time. The drop
            // function generated above skips a null slot.
            writeln!(
                o,
                "    rt_hw_unstore({obj}, offsetof(T{tid}, u.v{tag}.p{idx}));"
            )
            .unwrap();
            let slot = object(
                &format!("((T{tid} *){obj})->u.v{tag}.p{idx}"),
                types[*tid as usize].variants[*tag as usize].payload[*idx as usize],
            );
            writeln!(o, "    {slot} = NULL;").unwrap();
        }
        Inst::LoadField { dst, obj, tid, idx } => {
            let name = c_ident(&types[*tid as usize].fields[*idx as usize].0);
            writeln!(o, "    {dst} = ((T{tid} *){obj})->f_{name};").unwrap();
        }
        Inst::StoreField { obj, tid, idx, val } => {
            let (fname, fty) = &types[*tid as usize].fields[*idx as usize];
            let name = c_ident(fname);
            // Heap watch's store hook (rt.h, rt_hw_store): a reference
            // field's holder, value and slot, for trace and epoch close --
            // trace's alone into an object just made (emit_func).
            if fty.is_managed() {
                let val = object(&val.to_string(), *fty);
                let hook = if hw.into_fresh {
                    "rt_hw_store_fresh"
                } else {
                    "rt_hw_store"
                };
                writeln!(o, "    {hook}({obj}, {val}, offsetof(T{tid}, f_{name}));").unwrap();
            }
            writeln!(o, "    ((T{tid} *){obj})->f_{name} = {val};").unwrap();
        }
        // The method table of the source's type beside the object.
        Inst::ToIface { dst, src } => {
            let from = f.ty_of(*src);
            // An interface value always has an object, whose method may be
            // the first thing asked of it (`TypeDef::null_variant`).
            let null = match from {
                IrTy::Ref(Rt::User(tid)) => types[tid as usize].null_variant().map(|k| (tid, k)),
                _ => None,
            };
            match null {
                Some((tid, k)) => writeln!(
                    o,
                    "    {dst}.o = {src} != NULL ? {src} : &imm_T{tid}_v{k}.hdr;"
                )
                .unwrap(),
                None => writeln!(o, "    {dst}.o = {src};").unwrap(),
            }
            writeln!(o, "    {dst}.vt = {};", method_table(types, from)).unwrap();
        }
        Inst::CallIface {
            dst,
            slot,
            name,
            args,
            ret,
        } => {
            // The slot is cast back to its real signature here; only the
            // indirection is dynamic, and the compiler checked the signature
            // structurally before emitting this.
            let rty = match ret {
                Some(t) => t.c_name(),
                None => "void".to_string(),
            };
            // The method itself takes the object, as `this` does.
            let mut ptypes: Vec<String> = args.iter().map(|a| f.ty_of(*a).c_name()).collect();
            ptypes[0] = "Obj *".to_string();
            let mut a: Vec<String> = args.iter().map(|v| v.to_string()).collect();
            let recv = std::mem::replace(&mut a[0], format!("{}.o", args[0]));
            let cast = format!("({rty} (*)({}))", ptypes.join(", "));
            let call = format!(
                "({cast}((const ProgVt *){recv}.vt)->fn[{slot}])({})",
                a.join(", ")
            );
            match dst {
                Some(d) => writeln!(o, "    {d} = {call}; /* .{name} */").unwrap(),
                None => writeln!(o, "    {call}; /* .{name} */").unwrap(),
            }
        }
        Inst::Spawn { func, args } => {
            let a: Vec<String> = args.iter().map(|v| v.to_string()).collect();
            writeln!(o, "    {{").unwrap();
            writeln!(
                o,
                "        spawn_{0} *sa = malloc(sizeof(spawn_{0}));",
                c_name(func)
            )
            .unwrap();
            writeln!(o, "        if (sa == NULL) rt_trap(\"out of memory\");").unwrap();
            for (i, x) in a.iter().enumerate() {
                writeln!(o, "        sa->a{i} = {x};").unwrap();
            }
            writeln!(o, "        rt_spawn(trampoline_{}, sa);", c_name(func)).unwrap();
            writeln!(o, "    }}").unwrap();
        }
        // A value enum holding a reference is counted through its payload
        // (`emit_value_enums`, docs/value-enums.md §7).
        Inst::RcInc { val } => match f.ty_of(*val) {
            IrTy::Val(t) => writeln!(o, "    rcv_inc_T{t}({val});").unwrap(),
            t => writeln!(o, "    {};", retain(types, &val.to_string(), t)).unwrap(),
        },
        Inst::RcDec { val } => match f.ty_of(*val) {
            IrTy::Val(t) => writeln!(o, "    rcv_dec_T{t}({val});").unwrap(),
            t => writeln!(o, "    {};", release(types, &val.to_string(), t)).unwrap(),
        },
        // Both by emit_func, which knows the line and the frame.
        Inst::Site { .. } | Inst::StackEnd { .. } => {}
    }
    let _ = f;
}

/// `dst` becomes a new object of user type `tid`, where `place` says. One in
/// the frame has a place of its own there: `dst_at` (emit_func).
fn alloc(o: &mut String, types: &[TypeDef], dst: Value, tid: u32, ti: &str, place: &Place) {
    match place {
        Place::Heap => writeln!(o, "    {dst} = rt_alloc(sizeof(T{tid}), {ti});"),
        Place::Arena(a) => {
            let group = types[tid as usize].group;
            writeln!(
                o,
                "    {dst} = rt_arena_alloc({a}, sizeof(T{tid}), {ti}, {group});"
            )
        }
        Place::Stack => {
            writeln!(o, "    {dst}_at.hdr = RT_STACK_HDR({ti});").unwrap();
            writeln!(o, "    {dst} = &{dst}_at.hdr;")
        }
        Place::Room(r) => {
            writeln!(o, "    *{r} = RT_STACK_HDR({ti});").unwrap();
            writeln!(o, "    {dst} = {r};")
        }
    }
    .unwrap();
}

/// The bytes of one item of a FlatList or an Array of structs.
pub(super) fn item_size(item: IrTy) -> String {
    let Some(tid) = item.type_id() else {
        unreachable!("such an item is a struct")
    };
    format!("sizeof(T{tid})")
}

/// The loop group of what a value of type `t` refers to.
fn group(types: &[TypeDef], t: IrTy) -> u32 {
    t.type_id().map_or(0, |i| types[i as usize].group)
}

/// The runtime function behind the IR's name for an operation. The IR says
/// `rt_index_get` of any sequence; the runtime has one for an Array and one
/// for a List, and, for elements that are interface values, one of each that
/// moves two slots, whose name ends in 2 (runtime/rt.h, Arr). `rt_map_set`
/// and the others that search a map have one for an OrderedMap as well; the
/// rest of a map's functions serve both.
fn runtime_name(
    f: &crate::middle::ir::Func,
    func: &str,
    dst: Option<&Value>,
    args: &[Value],
) -> String {
    let pair = |v: &Value| matches!(f.ty_of(*v), IrTy::Iface(_));
    let two = match func {
        "rt_index_get" | "rt_index_get_at" | "rt_list_pop" | "rt_list_remove_at" | "rt_map_get"
        | "rt_map_val_at" | "rt_chan_recv" => dst.is_some_and(pair),
        "rt_index_set" | "rt_index_set_at" | "rt_list_push" | "rt_list_insert"
        | "rt_list_repeat" | "rt_array_new" | "rt_array_put" | "rt_map_set" | "rt_chan_send" => {
            args.last().is_some_and(pair)
        }
        _ => false,
    };
    let kind = || match f.ty_of(args[0]) {
        IrTy::Ref(Rt::List(_)) => "lst",
        IrTy::Ref(Rt::Array(_)) => "arr",
        t => unreachable!("{func} of a {t:?}"),
    };
    let keeps_insertion = |v: &Value| matches!(f.ty_of(*v), IrTy::Ref(Rt::OrderedMap(_)));
    let name = match func {
        "rt_index_get" => format!("rt_{}_get", kind()),
        "rt_index_set" => format!("rt_{}_set", kind()),
        "rt_len_of" => format!("rt_{}_len", kind()),
        "rt_flat_at" if matches!(f.ty_of(args[0]), IrTy::Ref(Rt::FlatArray(_))) => {
            "rt_flat_array_at".to_string()
        }
        "rt_seq_data_addr" => format!("rt_{}_data_addr", kind()),
        "rt_map_new" if dst.is_some_and(keeps_insertion) => "rt_insmap_new".to_string(),
        "rt_map_clone" | "rt_map_set" | "rt_map_get" | "rt_map_has" | "rt_map_remove"
        | "rt_map_clear" | "rt_map_end"
            if keeps_insertion(&args[0]) =>
        {
            func.replace("rt_map", "rt_insmap")
        }
        _ => func.to_string(),
    };
    if two {
        name + "2"
    } else {
        name
    }
}

/// Emit a jump, moving block arguments into the target's parameters.
///
/// Every argument goes through a temporary first. That is the general fix for
/// the parallel-copy problem -- `jump b(p1, p0)` would corrupt both values if
/// assigned in sequence -- and it costs nothing, because the C compiler
/// removes the redundant copies. docs/ir-v0.md §7.2 flags this as a trap worth
/// not being clever about.
pub(super) fn emit_jump(
    o: &mut String,
    f: &crate::middle::ir::Func,
    to: crate::middle::ir::BlockId,
    args: &[Value],
) {
    let target = f.block(to);
    debug_assert_eq!(
        target.params.len(),
        args.len(),
        "block argument arity mismatch"
    );
    if args.is_empty() {
        writeln!(o, "    goto b{};", to.0).unwrap();
        return;
    }
    writeln!(o, "    {{").unwrap();
    for (n, a) in args.iter().enumerate() {
        let t = f.ty_of(*a);
        let name = t.c_name();
        let sep = if name.ends_with('*') { "" } else { " " };
        writeln!(o, "        {name}{sep}tmp{n} = {a};").unwrap();
    }
    for (n, p) in target.params.iter().enumerate() {
        writeln!(o, "        {p} = tmp{n};").unwrap();
    }
    writeln!(o, "        goto b{};", to.0).unwrap();
    writeln!(o, "    }}").unwrap();
}

impl ArithOp {
    #[allow(dead_code)]
    fn is_checked(self) -> bool {
        true
    }
}
