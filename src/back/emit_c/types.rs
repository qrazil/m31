//! Type layouts and the per-type support code: structs, drop, walk and copy
//! functions, TypeInfos and vtables.

use super::*;

/// The C expression for the TypeInfo of what a slot, field or variable of
/// type `t` refers to, `NULL` for one that refers to nothing. An interface
/// value has no type of its own: as a collection's element type it is the
/// marker `rt_iface_type` (runtime/rt.h, Arr), and everywhere else its
/// method table says what the object is (`release`, `typed`).
pub(super) fn type_info(types: &[TypeDef], t: IrTy) -> String {
    let refs = |def: u32| {
        if types[def as usize].fields[0].1.is_managed() {
            "ref"
        } else {
            "val"
        }
    };
    // Elements that are no references are released by nobody, in any order.
    let order = |def: u32| match refs(def) {
        "ref" if types[def as usize].ordered => "ord",
        kind => kind,
    };
    match t {
        IrTy::Ref(Rt::Str) => "&rt_str_type".to_string(),
        IrTy::Ref(Rt::Bytes) => "&rt_bytes_type".to_string(),
        IrTy::Ref(Rt::Array(d)) => format!("&rt_arr_{}_type", order(d)),
        IrTy::Ref(Rt::List(d)) => format!("&rt_lst_{}_type", order(d)),
        IrTy::Ref(Rt::FlatList(d)) if types[d as usize].ordered => "&rt_flat_ord_type".to_string(),
        IrTy::Ref(Rt::FlatList(_)) => "&rt_flat_type".to_string(),
        IrTy::Ref(Rt::FlatArray(d)) if types[d as usize].ordered => {
            "&rt_flat_arr_ord_type".to_string()
        }
        IrTy::Ref(Rt::FlatArray(_)) => "&rt_flat_arr_type".to_string(),
        IrTy::Ref(Rt::Map(d)) if types[d as usize].ordered => "&rt_map_ord_type".to_string(),
        IrTy::Ref(Rt::Map(_)) => "&rt_map_type".to_string(),
        IrTy::Ref(Rt::OrderedMap(d)) if types[d as usize].ordered => {
            "&rt_insmap_ord_type".to_string()
        }
        IrTy::Ref(Rt::OrderedMap(_)) => "&rt_insmap_type".to_string(),
        IrTy::Ref(Rt::Chan(_)) => "&rt_chan_type".to_string(),
        IrTy::Ref(Rt::Arena(d)) if types[d as usize].ordered => "&rt_arena_ord_type".to_string(),
        IrTy::Ref(Rt::Arena(_)) => "&rt_arena_type".to_string(),
        IrTy::Ref(Rt::User(i)) => format!("&ti_T{i}"),
        IrTy::Iface(_) => "&rt_iface_type".to_string(),
        _ => "NULL".to_string(),
    }
}

/// The method table that goes beside an object of type `t` in an interface
/// value. A collection or a channel has no methods, so it satisfies only an
/// interface without any, and the runtime has a table without slots for it.
pub(super) fn method_table(types: &[TypeDef], t: IrTy) -> String {
    match t {
        IrTy::Ref(Rt::User(i)) => format!("&vt_T{i}.h"),
        _ => type_info(types, t).replace("_type", "_vt"),
    }
}

/// The statement after a counted reference to `val` has gone into a slot of
/// the object `obj` of type `tid`, when that may be in an arena (rt.h,
/// rt_arena_hold).
pub(super) fn arena_hold(types: &[TypeDef], obj: &str, obj_ty: IrTy, val: &str, t: IrTy) -> String {
    let c = match t {
        IrTy::Iface(_) => format!("{val}.o, {val}.o == NULL ? NULL : {val}.vt->ty"),
        _ => typed(types, val, t),
    };
    format!("rt_arena_hold({obj}, {}, {c})", type_info(types, obj_ty))
}

/// The TypeInfo of a collection's or a channel's elements: what the
/// constructors in runtime/rt.h take as `elem`. `t` is the collection.
pub(super) fn elem_info(types: &[TypeDef], t: IrTy) -> String {
    let IrTy::Ref(Rt::Array(d) | Rt::List(d) | Rt::Chan(d)) = t else {
        unreachable!("only a collection has elements");
    };
    type_info(types, types[d as usize].fields[0].1)
}

/// `expr`, a reference of type `t`, as the arguments `object, TypeInfo` of a
/// runtime function that has to be told what the object is.
pub(super) fn typed(types: &[TypeDef], expr: &str, t: IrTy) -> String {
    match t {
        IrTy::Iface(_) => format!("{expr}.o, {expr}.vt->ty"),
        _ => format!("{expr}, {}", type_info(types, t)),
    }
}

/// The object in `expr`, a reference of type `t`.
pub(super) fn object(expr: &str, t: IrTy) -> String {
    match t {
        IrTy::Iface(_) => format!("{expr}.o"),
        _ => expr.to_string(),
    }
}

/// `stmt`, which needs the object in `expr`, made conditional on there being
/// one: a value of an enum with a `NULL` variant (`TypeDef::null_variant`)
/// may have none.
fn if_any(types: &[TypeDef], expr: &str, t: IrTy, stmt: String) -> String {
    match t {
        IrTy::Ref(Rt::User(i)) if types[i as usize].null_variant().is_some() => {
            format!("if ({expr} != NULL) {stmt}")
        }
        _ => stmt,
    }
}

/// The statement that takes one more reference to `expr`.
pub(super) fn retain(types: &[TypeDef], expr: &str, t: IrTy) -> String {
    let call = match t {
        IrTy::Ref(Rt::Chan(_)) => format!("rt_chan_retain({expr})"),
        IrTy::Iface(_) => format!("rt_iface_retain({expr})"),
        _ => format!("rc_inc({})", object(expr, t)),
    };
    if_any(types, expr, t, call)
}

/// The statement that gives up a reference to `expr`.
pub(super) fn release(types: &[TypeDef], expr: &str, t: IrTy) -> String {
    if_any(types, expr, t, release_object(types, expr, t))
}

/// `release` where `expr` is known not to be `NULL`.
fn release_object(types: &[TypeDef], expr: &str, t: IrTy) -> String {
    match t {
        IrTy::Ref(Rt::Chan(_)) => format!("rt_chan_release({expr})"),
        IrTy::Iface(_) => format!("rt_iface_release({expr})"),
        IrTy::Ref(Rt::User(i)) if !types[i as usize].ordered => {
            let free = match types[i as usize].has_drop_fn() {
                true => format!("free_T{i}"),
                false => "rc_free".to_string(),
            };
            format!("rc_dec_to({expr}, &ti_T{i}, {free})")
        }
        _ => format!("rc_dec({})", typed(types, expr, t)),
    }
}

pub(super) fn emit_type_structs(o: &mut String, m: &Module) {
    // The functions that count, release, walk and copy each name the
    // TypeInfos of what their type refers to, which may come after them.
    for (i, t) in m.types.iter().enumerate() {
        if !t.has_no_object() {
            writeln!(o, "static const TypeInfo ti_T{i} __attribute__((unused));").unwrap();
            if t.has_drop_fn() && !t.ordered {
                writeln!(o, "static void free_T{i}(Obj *o) __attribute__((unused));").unwrap();
            }
        }
    }

    // Value enums first, and in dependency order: they are plain C structs
    // with no header, they may appear as a FIELD of an ordinary type or as a
    // payload of another value enum, and C needs a complete type for both.
    // The order exists because the qualifying rule forbids a cycle -- an enum
    // that reaches itself through a payload would have no finite size, so it
    // is never a value enum (docs/value-enums.md).
    emit_value_enums(o, m);

    // One C struct per user type. Every object starts with the Obj header, so
    // a `ref` is always an `Obj *` and the field access casts.
    for (i, t) in m.types.iter().enumerate() {
        if t.is_value {
            continue; // emitted above, and it has no object
        }
        if t.is_interface {
            writeln!(
                o,
                "/* interface {} -- no layout; values are RtIface */",
                t.name
            )
            .unwrap();
            continue;
        }
        writeln!(o, "/* {} */", t.name).unwrap();
        writeln!(o, "typedef struct {{").unwrap();
        writeln!(o, "    Obj hdr;").unwrap();
        if t.is_enum {
            // The same union a value enum has; the tag is in the header.
            emit_enum_body(o, t);
        }
        for (fname, fty) in &t.fields {
            let c = fty.c_name();
            let sep = if c.ends_with('*') { "" } else { " " };
            let fname = c_ident(fname);
            writeln!(o, "    {c}{sep}f_{fname};").unwrap();
        }
        writeln!(o, "}} T{i};").unwrap();
    }
    if !m.types.is_empty() {
        o.push('\n');
    }
}

pub(super) fn emit_type_support(o: &mut String, m: &Module, sites: &heapwatch::Sites) {
    // Function prototypes before the drop functions, which call a type's
    // destructor, and before the TypeInfos, whose vtables name methods.
    if !m.types.is_empty() {
        for f in &m.funcs {
            writeln!(o, "{}", prototype(f)).unwrap();
        }
        o.push('\n');
    }

    let types = &m.types;

    // A drop function only exists for types that hold references or declare
    // a destructor; rc_dec checks for NULL, so types with neither pay a
    // branch instead of a call.
    for (i, t) in m.types.iter().enumerate() {
        if t.has_no_object() || !t.has_drop_fn() {
            continue;
        }
        if let Some(d) = &t.destructor {
            // The destructor alone, for an object in an arena
            // (runtime/arena.c, arena_end), and for drop_T below.
            //
            // rt_drop_enter/rt_drop_leave bracket the call and nothing else.
            // This is the ONE place the runtime's iterative release reaches
            // the program, and inside it the program must behave exactly as
            // it does at the top level: what the body drops is released
            // there and then, not queued behind the walk that is releasing
            // this object. See runtime/rt.c, "a destructor's body is
            // top-level code", and docs/destructors-decision.md.
            writeln!(o, "static void destroy_T{i}(Obj *o) {{").unwrap();
            writeln!(o, "    RcDrain rcd;").unwrap();
            writeln!(o, "    rt_drop_enter(&rcd);").unwrap();
            writeln!(o, "    {}(o);", c_name(d)).unwrap();
            writeln!(o, "    rt_drop_leave(&rcd);").unwrap();
            writeln!(o, "}}").unwrap();
        }
        writeln!(o, "static void drop_T{i}(Obj *o) {{").unwrap();
        if t.destructor.is_some() {
            // The destructor runs FIRST, on a whole object: every field is
            // still alive, so it can use them -- close a descriptor, flush a
            // buffer -- and a field's own destructor runs only afterwards,
            // when the field is released below.
            //
            // The count is 0 here. The destructor borrows `this` like any
            // method, and its body may retain and release it (a local, an
            // argument); at 0 that pair would reach zero a second time and
            // free the object inside its own destructor. So it runs at 1 --
            // the borrow it is given -- and must leave it at exactly 1. More
            // means `this` was stored somewhere that outlives the call: a
            // dead object brought back, whose memory is about to be freed
            // under whoever holds it. That is a bug with no safe
            // continuation, so it traps (docs/destructors-decision.md).
            //
            // Only the count is set (rt_rc_set_count); the flags and the tag
            // beside it stay as they are. The frozen flag is never set here
            // anyway: a value that owns a resource can never be
            // frozen for good -- the compiler refuses the `const` and
            // rt_snapshot traps on what it cannot see -- and a `const` block
            // that froze one keeps it reachable until it thaws it, so no
            // frozen object reaches here.
            writeln!(o, "    rt_rc_set_count(o, 1);").unwrap();
            writeln!(o, "    destroy_T{i}(o);").unwrap();
            writeln!(
                o,
                "    if (rt_rc_count(o) != 1) rt_trap(\"object resurrected in its destructor: \
                 `drop` stored `this` somewhere that outlives it\");"
            )
            .unwrap();
            writeln!(o, "    rt_rc_set_count(o, 0);").unwrap();
        }
        if !t.needs_drop() {
            writeln!(o, "}}").unwrap();
            continue;
        }
        writeln!(o, "    T{i} *p = (T{i} *)o;").unwrap();
        if t.is_enum {
            // A slot may be null: a `case V(T x):` binding that crossed a
            // thread boundary was TAKEN out of the enum (ir::Inst::EnumTake),
            // which clears the slot so that this release does not run on a
            // value the enum no longer owns.
            emit_enum_slot_switch(o, t, |p, _, ty| {
                let gone = release_object(types, p, ty);
                format!("if ({} != NULL) {gone};", object(p, ty))
            });
        }
        for (fname, fty) in &t.fields {
            if fty.is_managed() {
                let p = format!("p->f_{}", c_ident(fname));
                writeln!(o, "    {};", release(types, &p, *fty)).unwrap();
            }
        }
        writeln!(o, "}}").unwrap();
        // What `rc_dec_to` calls at a count of zero: this object and, in the
        // same way, everything it was the last to hold.
        if !t.ordered {
            writeln!(o, "static void free_T{i}(Obj *o) {{").unwrap();
            writeln!(o, "    if (!rt_free_enter(o, &ti_T{i})) return;").unwrap();
            writeln!(o, "    drop_T{i}(o);").unwrap();
            writeln!(o, "    rt_free_leave(o);").unwrap();
            writeln!(o, "}}").unwrap();
        }
    }
    if m.types.iter().any(TypeDef::has_drop_fn) {
        o.push('\n');
    }

    // A walk function reports the references an object holds, without
    // releasing them. rt_check_unique uses it to decide whether the whole
    // graph reachable from a value crossing a thread boundary is reachable
    // from anywhere else -- see runtime/rt.c. Same condition as the drop
    // function: a type with no reference fields needs neither.
    for (i, t) in m.types.iter().enumerate() {
        if t.has_no_object() || !t.needs_drop() {
            continue;
        }
        writeln!(
            o,
            "static void walk_T{i}(Obj *o, VisitFn visit, void *ctx) {{"
        )
        .unwrap();
        writeln!(o, "    T{i} *p = (T{i} *)o;").unwrap();
        if t.is_enum {
            // Null like a drop's: nothing to report, and no table to ask.
            emit_enum_slot_switch(o, t, |p, _, ty| {
                format!(
                    "if ({} != NULL) visit(ctx, {});",
                    object(p, ty),
                    typed(types, p, ty)
                )
            });
        }
        for (fname, fty) in &t.fields {
            if fty.is_managed() {
                let p = format!("p->f_{}", c_ident(fname));
                writeln!(o, "    visit(ctx, {});", typed(types, &p, *fty)).unwrap();
            }
        }
        writeln!(o, "}}").unwrap();
    }
    if m.types.iter().any(TypeDef::needs_drop) {
        o.push('\n');
    }

    // A copy function per concrete type, for a `const` binding that has to
    // snapshot a shared value and for `clone` in a program with arenas
    // (runtime/rt.c, "copying"). Every type gets one, reference fields or
    // not: the runtime does not know a user type's size, so even a struct of
    // ints is copied here. It has two steps (runtime/rt.h, CopyFn): a struct
    // assignment -- the scalars -- and, when it is given the copy, each
    // reference replaced by its child's copy.
    for (i, t) in m.types.iter().enumerate() {
        if t.has_no_object() {
            continue;
        }
        writeln!(o, "static Obj *copy_T{i}(Obj *o, void *ctx, Obj *to) {{").unwrap();
        writeln!(o, "    T{i} *p = (T{i} *)o;").unwrap();
        writeln!(o, "    T{i} *n = (T{i} *)to;").unwrap();
        writeln!(o, "    if (n == NULL) {{").unwrap();
        writeln!(
            o,
            "        n = (T{i} *)rt_copy_alloc(ctx, o, sizeof(T{i}), RT_HW_COPY_TI(o, ti_T{i}));"
        )
        .unwrap();
        writeln!(o, "        Obj hdr = n->hdr;").unwrap();
        writeln!(o, "        hdr.tag = p->hdr.tag;").unwrap();
        writeln!(o, "        *n = *p;").unwrap();
        writeln!(o, "        n->hdr = hdr;").unwrap();
        writeln!(o, "        return &n->hdr;").unwrap();
        writeln!(o, "    }}").unwrap();
        if t.is_enum {
            emit_enum_slot_switch(o, t, |p, n, ty| {
                let me = IrTy::Ref(Rt::User(i as u32));
                format!(
                    "if ({} != NULL) {{ {} = rt_copy_child(ctx, {}); {}; }}",
                    object(p, ty),
                    object(n, ty),
                    typed(types, p, ty),
                    arena_hold(types, "to", me, n, ty)
                )
            });
        }
        // `*n = *p` copied an interface value's table already.
        for (fname, fty) in &t.fields {
            if fty.is_managed() {
                let f = c_ident(fname);
                writeln!(
                    o,
                    "    {} = rt_copy_child(ctx, {});",
                    object(&format!("n->f_{f}"), *fty),
                    typed(types, &format!("p->f_{f}"), *fty)
                )
                .unwrap();
                let me = IrTy::Ref(Rt::User(i as u32));
                let hold = arena_hold(types, "to", me, &format!("n->f_{f}"), *fty);
                writeln!(o, "    {hold};").unwrap();
            }
        }
        // Heap watch: the copy holds references no store put there.
        writeln!(o, "    rt_hw_fresh((Obj *)n);").unwrap();
        writeln!(o, "    return (Obj *)n;").unwrap();
        writeln!(o, "}}").unwrap();
    }

    // One TypeInfo per concrete type, and one method table, the other half
    // of an interface value holding it (runtime/rt.h, RtIface). The table has
    // one slot per distinct interface method name in the program, so a
    // dispatch index is a compile-time constant.
    // No slot at all when every interface is without methods.
    let has_iface = m.types.iter().any(|t| t.is_interface);
    let slots = m.iface_slots.len();
    if has_iface {
        let fns = if slots > 0 {
            format!(" AnyFn fn[{slots}];")
        } else {
            String::new()
        };
        writeln!(o, "typedef struct {{ RtVt h;{fns} }} ProgVt;").unwrap();
    }
    for (i, t) in m.types.iter().enumerate() {
        if t.has_no_object() {
            continue;
        }
        let drop = if t.has_drop_fn() {
            format!("drop_T{i}")
        } else {
            "NULL".to_string()
        };
        let walk = if t.needs_drop() {
            format!("walk_T{i}")
        } else {
            "NULL".to_string()
        };
        // A name made of identifiers, dots, `<`, `>`, `,` and spaces, so it
        // needs no escaping as a C string.
        let resource = match &t.resource {
            Some(n) => format!("\"{n}\""),
            None => "NULL".to_string(),
        };
        // The reserved methods the runtime calls on this type (rt.h). No
        // cast: the emitted definition of `int P.cmp(P other)` already has
        // the prototype `int64_t (Obj *, Obj *)`, so a mismatch is a C
        // compile error here rather than a wrong call at run time -- which
        // is why these are TypeInfo fields and not vtable slots.
        let named = |f: &Option<String>| match f {
            Some(n) => c_name(n),
            None => "NULL".to_string(),
        };
        let reserved = format!("{}, {}, {}", named(&t.cmp), named(&t.hash), named(&t.eq));
        // Heap watch's part (rt.h, TypeInfo): the record itself as `canon`,
        // no slot, the name, and the reference fields trace names slots by.
        let nfields = heapwatch::emit_field_table(o, i, t);
        let fields = if nfields == 0 {
            "NULL".to_string()
        } else {
            format!("hwf_T{i}")
        };
        let destroy = match &t.destructor {
            Some(_) => format!("destroy_T{i}"),
            None => "NULL".to_string(),
        };
        let tail = format!(
            "{}, {fields}, {nfields}, {}, {}, {destroy}",
            heapwatch::name_literal(t),
            t.ordered,
            t.group
        );
        let body = format!("{drop}, {walk}, copy_T{i}, {resource}, {reserved}");
        writeln!(
            o,
            "static const TypeInfo ti_T{i} __attribute__((unused)) = \
             {{ {body}, &ti_T{i}, 0, 0, {tail} }};"
        )
        .unwrap();
        if has_iface {
            let entries: Vec<String> = t
                .vtable
                .iter()
                .map(|e| match e {
                    Some(fname) => format!("(AnyFn){}", c_name(fname)),
                    None => "NULL".to_string(),
                })
                .collect();
            let fns = if slots > 0 {
                format!(", {{ {} }}", entries.join(", "))
            } else {
                String::new()
            };
            writeln!(
                o,
                "static const ProgVt vt_T{i} __attribute__((unused)) = \
                 {{ {{ &ti_T{i} }}{fns} }};"
            )
            .unwrap();
        }
        heapwatch::emit_site_infos(o, sites, i, &tail, &body);
    }
    if !m.types.iter().all(TypeDef::has_no_object) {
        o.push('\n');
    }
}

/// The C layout of every value enum: a tag and a union of the variants that
/// carry a payload (docs/value-enums.md §3).
///
/// ```c
/// typedef struct {
///     int64_t tag;
///     union { struct { int64_t p0; } v1; } u;
/// } T7v;
/// ```
///
/// The payload members are TYPED -- `int64_t`, `double`, `bool`, or another
/// value enum's struct -- rather than the boxed layout's machine-word slots.
/// That is what lets a payload be another value enum, and it also spares a
/// float payload the `rt_f2i` round trip a slot would cost.
///
/// A variant with no payload contributes no union member, and an enum where
/// no variant has one gets no union at all, because a union with no members
/// is not C.
///
/// Emitted in dependency order: a value enum may hold another, and C needs
/// the inner type complete. The order exists because the qualifying rule
/// admits no cycle.
pub(super) fn emit_value_enums(o: &mut String, m: &Module) {
    // Depth-first, so an enum is written after everything it contains. The
    // recursion terminates because the type graph among value enums is
    // acyclic by construction; `seen` also makes it linear.
    fn visit(o: &mut String, m: &Module, i: usize, seen: &mut Vec<bool>) {
        if seen[i] {
            return;
        }
        seen[i] = true;
        let t = &m.types[i];
        for v in &t.variants {
            for p in &v.payload {
                if let IrTy::Val(j) = p {
                    visit(o, m, *j as usize, seen);
                }
            }
        }
        writeln!(o, "/* {} -- a value: a tag and a union, by copy */", t.name).unwrap();
        writeln!(o, "typedef struct {{").unwrap();
        emit_enum_body(o, t);
        writeln!(o, "}} T{i}v;").unwrap();
        // One that carries a reference is refcounted through it: a retain or
        // a release reaches the payload its tag selects, and a tag with
        // none does nothing (docs/value-enums.md §7). At most one reference
        // per variant, so each arm is one call.
        if t.holds_ref() {
            for name in ["inc", "dec"] {
                writeln!(
                    o,
                    "static inline __attribute__((unused)) void rcv_{name}_T{i}(T{i}v v) {{"
                )
                .unwrap();
                writeln!(o, "    switch (v.tag) {{").unwrap();
                for (tag, var) in t.variants.iter().enumerate() {
                    if let Some(k) = var.payload.iter().position(|p| p.is_managed()) {
                        let (p, ty) = (format!("v.u.v{tag}.p{k}"), var.payload[k]);
                        let op = match name {
                            "inc" => retain(&m.types, &p, ty),
                            _ => release(&m.types, &p, ty),
                        };
                        writeln!(o, "    case {tag}: {op}; break;").unwrap();
                    }
                }
                writeln!(o, "    default: break;").unwrap();
                writeln!(o, "    }}").unwrap();
                writeln!(o, "}}").unwrap();
            }
        }
    }

    let mut seen = vec![false; m.types.len()];
    for i in 0..m.types.len() {
        if m.types[i].is_value {
            visit(o, m, i, &mut seen);
        }
    }
    if m.types.iter().any(|t| t.is_value) {
        o.push('\n');
    }
}

/// The C expression for the variant of `obj`, a value of boxed enum `tid`.
pub(super) fn value_tag(t: &TypeDef, tid: u32, obj: &str) -> String {
    let tag = boxed_tag(t, &format!("((T{tid} *){obj})"));
    match t.null_variant() {
        Some(k) => format!("{obj} == NULL ? {k} : {tag}"),
        None => tag,
    }
}

/// The C expression for the tag of the boxed enum object `obj`, a pointer to
/// its `T{tid}` struct.
pub(super) fn boxed_tag(t: &TypeDef, obj: &str) -> String {
    if t.tag_in_header() {
        format!("{obj}->hdr.tag")
    } else {
        format!("{obj}->tag")
    }
}

/// An enum's tag and payload union. A boxed one's tag is in its object header
/// (`TypeDef::tag_in_header`); the union is the same for both.
///
/// The payload members are TYPED and per variant, rather than the
/// machine-word slots shared between variants that boxed enums used to have.
/// That is what lets any enum's payload be a value enum -- it sits inline at
/// its own size -- so `Result<bytes, Error>` being a heap object no longer
/// drags `Error` back onto the heap with it. It also spares a `float` payload
/// the `rt_f2i` round trip a shared slot cost.
pub(super) fn emit_enum_body(o: &mut String, t: &TypeDef) {
    if !t.tag_in_header() {
        writeln!(o, "    int64_t tag;").unwrap();
    }
    // The OS-errno variant (`TypeDef::os_errno_variant`) contributes no
    // union member at all: its payload lives inside the tag word itself,
    // packed there by `Inst::EnumPack` and read back by `Inst::EnumPayload`.
    // For `io.Error`/`net.Error`/`term.Error` it is the type's only
    // payload-carrying variant, so excluding it here is what takes the
    // whole type from a tag-plus-union to a bare 8-byte tag.
    let has_union = t
        .variants
        .iter()
        .enumerate()
        .any(|(tag, v)| !v.payload.is_empty() && !t.os_errno_variant(tag));
    if !has_union {
        return; // a union with no members is not C
    }
    writeln!(o, "    union {{").unwrap();
    for (tag, v) in t.variants.iter().enumerate() {
        if v.payload.is_empty() || t.os_errno_variant(tag) {
            continue;
        }
        let members: Vec<String> = v
            .payload
            .iter()
            .enumerate()
            .map(|(k, p)| {
                let c = p.c_name();
                let sep = if c.ends_with('*') { "" } else { " " };
                format!("{c}{sep}p{k};")
            })
            .collect();
        writeln!(o, "        struct {{ {} }} v{tag};", members.join(" ")).unwrap();
    }
    writeln!(o, "    }} u;").unwrap();
}

/// Turn an IR function name into a C identifier.
///
/// Monomorphisation mangles with `$` (`unwrap$int`), methods are qualified
/// with `.` (`Rect.area`), and the synthesised entry point is `$main`. None
/// of those are valid in standard C -- gcc and clang accept `$` as a GNU
/// extension, but the whole point of the C backend is reaching compilers we
/// have not tested.
///
/// The two escapes are different lengths on purpose, so `a$b` and `a.b`
/// cannot both become the same C name. `emit` asserts no collision anyway.
/// The body of an enum's drop or walk: which payload slots hold references
/// depends on the tag, so both have to switch on it.
///
/// `action` is given the payload member in `p`, the same member of `n`, and
/// its type, and returns the statement for it. Only the variants
/// that actually carry a reference get a case; the rest fall to the default
/// and do nothing.
pub(super) fn emit_enum_slot_switch(
    o: &mut String,
    t: &TypeDef,
    action: impl Fn(&str, &str, IrTy) -> String,
) {
    if !t.needs_drop() {
        return;
    }
    writeln!(o, "    switch ({}) {{", boxed_tag(t, "p")).unwrap();
    for (tag, v) in t.variants.iter().enumerate() {
        if !v.holds_ref() {
            continue;
        }
        writeln!(o, "    case {tag}:").unwrap();
        for (k, pty) in v.payload.iter().enumerate() {
            if pty.is_managed() {
                let act = action(
                    &format!("p->u.v{tag}.p{k}"),
                    &format!("n->u.v{tag}.p{k}"),
                    *pty,
                );
                writeln!(o, "        {act}").unwrap();
            }
        }
        writeln!(o, "        break;").unwrap();
    }
    // Every other tag carries no reference. Named so the C compiler does not
    // warn about the enumeration being incompletely handled.
    writeln!(o, "    default: break;").unwrap();
    writeln!(o, "    }}").unwrap();
}

/// The same switch, inside an ordinary function body rather than a drop or
/// walk function: `p` is bound to the object first, in a block of its own so
/// the name cannot collide with a second use in the same function.
pub(super) fn emit_enum_slot_switch_on(
    o: &mut String,
    t: &TypeDef,
    obj: &Value,
    tid: u32,
    action: impl Fn(&str, &str, IrTy) -> String,
) {
    if !t.needs_drop() {
        return;
    }
    writeln!(o, "    {{").unwrap();
    writeln!(o, "    T{tid} *p = (T{tid} *){obj};").unwrap();
    emit_enum_slot_switch(o, t, action);
    writeln!(o, "    }}").unwrap();
}

/// Put a value into a generic slot -- a collection's element -- which is one
/// machine word. An interface value, which is two, goes through the runtime's
/// functions for one and is passed as it is.
///
/// A reference rides as its pointer. A double does NOT fit by conversion,
/// only by bit pattern, so it goes through rt_f2i; `(int64_t)3.5` would
/// store 3.
pub(super) fn to_slot(expr: &str, t: IrTy) -> String {
    match t {
        IrTy::Ref(_) => format!("(int64_t)(intptr_t){expr}"),
        IrTy::Iface(_) => expr.to_string(),
        IrTy::F64 => format!("rt_f2i({expr})"),
        IrTy::Simd => unreachable!("a simd8x16 is never stored"),
        // A value enum never reaches a slot: the lowering takes its type back
        // to a boxed enum first, and `Module::verify` says so. Spelled out
        // rather than left to the catch-all, which would have written a cast
        // from a struct and left it to the C compiler to complain.
        IrTy::Val(_) => unreachable!("a value enum has no machine-word slot"),
        IrTy::I64 | IrTy::I1 => format!("(int64_t){expr}"),
    }
}

/// Read a value back out of a generic slot, undoing `to_slot`.
pub(super) fn from_slot(expr: &str, t: IrTy) -> String {
    match t {
        IrTy::Ref(_) => format!("(Obj *)(intptr_t){expr}"),
        IrTy::F64 => format!("rt_i2f({expr})"),
        IrTy::Simd => unreachable!("a simd8x16 is never stored"),
        IrTy::I1 => format!("(bool){expr}"),
        IrTy::I64 | IrTy::Iface(_) => expr.to_string(),
        // A value enum never reaches a slot: the lowering demotes its type
        // back to a boxed enum first, and `Module::verify` says so.
        IrTy::Val(_) => unreachable!("a value enum has no machine-word slot"),
    }
}
