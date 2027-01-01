//! `const` parameters and methods as deep read-only views
//! (src/middle/views.rs): what is refused inside the function, and what the
//! compiler does at a call where the view may have a second name.

use super::*;

const DECLS: &str = "type P { int x; }\n\
                     type H { P p; List<P> ps; Map<str, List<int>> m; }\n\
                     void bump(P p) { p.x = p.x + 1; }\n\
                     int get(P p) { return p.x; }\n\
                     P same(P p) { return p; }\n\
                     P first(H h) { return h.p; }\n\
                     void keep(H h, P p) { h.ps.push(p); }\n\
                     interface Act { int act(P p); }\n\
                     type Zero { P p; }\n\
                     void Zero.drop() { p.x = 0; }\n\
                     interface Run { void run(); }\n";

fn refused(src: &str, want: &str) {
    let e = err(&format!("{DECLS}{src}"));
    assert!(e.contains(want), "{src}\n{e}");
}

fn fine(src: &str) -> String {
    compile_str(&format!("{DECLS}{src}"), "ir").unwrap_or_else(|d| panic!("{src}\n{d}"))
}

fn func(out: &str, name: &str) -> String {
    out.split("func ")
        .find(|f| f.starts_with(&format!("{name}(")))
        .unwrap_or_else(|| panic!("`{name}` is not emitted:\n{out}"))
        .to_string()
}

#[test]
fn a_write_through_a_view_is_refused() {
    for body in [
        "P q = h.p; q.x = 1;",
        "List<P> q = h.ps; q.push(P(1));",
        "for (P q in h.ps) { bump(q); }",
        "bump(h.p);",
        "bump(h.ps[0]);",
        "P q = same(h.p); q.x = 2;",
        "P q = first(h); q.x = 2;",
        "List<P> q = clone(h.ps); q[0].x = 1;",
        "List<P> l = [h.p]; bump(l[0]);",
        "H n = clone(h); n.p.x = 1;",
        "Run r = () => bump(h.p); r.run();",
        "Zero z = Zero(h.p); print(z.p.x);",
        "match (h.m.get(\"a\")) { case Some(List<int> l): { l.push(1); } case None: {} }",
    ] {
        refused(
            &format!("void f(const H h) {{ {body} }}\n"),
            "`h` is a `const` parameter, a deep read-only view, and",
        );
    }
}

#[test]
fn a_store_of_a_view_is_refused() {
    for body in [
        "o.p = h.p;",
        "o.ps.push(h.p);",
        "o.ps[0] = h.p;",
        "match (h.m.get(\"a\")) { case Some(List<int> l): { o.m.set(\"a\", l); } case None: {} }",
        "keep(o, h.p);",
        "List<P> l = [h.p]; o.ps = l;",
        "H n = H(h.p, [], h.m); o.ps.push(n.p);",
    ] {
        refused(
            &format!("void f(const H h, H o) {{ {body} }}\n"),
            "`h` is a `const` parameter, a deep read-only view, and",
        );
    }
}

#[test]
fn a_view_is_not_returned() {
    refused("H f(const H h) { return h; }\n", "return a `clone`");
    refused("P f(const H h) { return h.p; }\n", "return a `clone`");
    refused(
        "Option<P> f(const H h) { return Option<P>.Some(h.p); }\n",
        "`h` is a",
    );
    fine("int f(const H h) { return h.p.x; }\n");
    // A clone is one level deep, so this one still has the view's `p`.
    refused("H f(const H h) { return clone(h); }\n", "return a `clone`");
    fine("P f(const H h) { return clone(h.p); }\n");
}

#[test]
fn what_only_reads_a_view_may_be_called() {
    for body in [
        "print(get(h.p));",
        "print(same(h.p).x);",
        "P q = h.p; print(q.x);",
        "for (P q in h.ps) { print(get(q)); }",
        "List<P> q = clone(h.ps); q.push(P(1)); q.reverse();",
        "List<str> n = h.m.keys(); n.push(\"b\");",
        "List<P> l = [h.p]; print(l.size());",
        "H n = H(h.p, h.ps, h.m); n.ps = []; print(n.p.x);",
        "H n = clone(h); n.p = P(1); print(n.p.x);",
        "int t = 0; for (P q in h.ps) { t = t + q.x; } print(t);",
        "P q = clone(h.p); q.x = 3; bump(q);",
    ] {
        fine(&format!("void f(const H h) {{ {body} }}\n"));
    }
}

#[test]
fn an_interface_method_may_do_what_its_types_do() {
    let good = "type G { int k; }\nint G.act(P p) { return p.x; }\n";
    let bad = "type B { int k; }\nint B.act(P p) { p.x = 1; return 0; }\n";
    let f = "void f(const P p, Act a) { print(a.act(p)); }\n";
    fine(&format!("{good}{f}f(P(1), G(1));\n"));
    refused(
        &format!("{good}{bad}{f}f(P(1), G(1)); f(P(1), B(1));\n"),
        "`act` may change what it is given here",
    );
}

#[test]
fn a_const_method_does_not_change_its_receiver() {
    fine("const int H.n() { return ps.size() + p.x + get(p); }\n");
    for body in ["p = P(1);", "p.x = 1;", "ps.push(P(1));", "ps[0].x = 1;"] {
        refused(
            &format!("const void H.n() {{ {body} }}\n"),
            "this is a `const` method",
        );
    }
    refused(
        "const void H.n() { bump(p); }\n",
        "`H.n` is a `const` method, a deep read-only view, and `bump` may change",
    );
    refused("const P H.n() { return p; }\n", "return a `clone`");
    // It calls others on itself only if they change nothing.
    fine("int H.a() { return p.x; }\nconst int H.n() { return a(); }\n");
    refused(
        "int H.a() { p.x = 1; return p.x; }\nconst int H.n() { return a(); }\n",
        "`H.a` may change",
    );
}

#[test]
fn const_before_a_function_or_a_static_method_is_refused() {
    assert!(err("const int f() { return 1; }\n").contains("method"));
    assert!(err("type P { int x; }\nconst static int P.f() { return 1; }\n").contains("method"));
}

#[test]
fn recursion_ends() {
    fine("int f(const H h, int n) { if (n == 0) { return h.p.x; } return f(h, n - 1); }\n");
    refused(
        "void f(const H h, int n) { if (n == 0) { bump(h.p); return; } f(h, n - 1); }\n",
        "`bump` may change",
    );
}

// ---- the lock --------------------------------------------------------------

fn locks(src: &str, f: &str) -> usize {
    let out = fine(src);
    func(&out, f).matches("call rt_freeze_enter(").count()
}

#[test]
fn a_second_name_is_locked() {
    let add = "void add(const H from, H to) { to.p.x = to.p.x + from.p.x; }\n";
    // The same value, two values nothing is known of, and one that was given
    // away before.
    assert_eq!(
        locks(&format!("{add}void g(H a) {{ add(a, a); }}\n"), "g"),
        1
    );
    assert_eq!(
        locks(&format!("{add}void g(H a, H b) {{ add(a, b); }}\n"), "g"),
        1
    );
    // The same new object, given twice.
    assert_eq!(
        locks(
            &format!("{add}void g() {{ H a = H(P(1), [], {{}}); add(a, a); }}\n"),
            "g"
        ),
        1
    );
    // Another type reaches the same object.
    let poke = "int poke(const H h, P p) { p.x = 7; return h.p.x; }\n";
    assert_eq!(
        locks(&format!("{poke}void g(H a) {{ poke(a, a.p); }}\n"), "g"),
        1
    );
    // A lambda that changes what it captured.
    let run = "void each(const H h, Run r) { r.run(); print(h.p.x); }\n";
    assert_eq!(
        locks(
            &format!("{run}void g(H a) {{ each(a, () => bump(a.p)); }}\n"),
            "g"
        ),
        1
    );
}

#[test]
fn a_body_that_promises_more_than_its_interface_is_locked_by_itself() {
    let out = fine(
        "interface Mix { void mix(P a, P b); }\n\
         type Swap { int k; }\nvoid Swap.mix(P a, P b) { a.x = b.x; }\n\
         type Pour { int k; }\nvoid Pour.mix(const P a, P b) { b.x = a.x; }\n\
         void go(Mix m, P a) { m.mix(a, a); }\n\
         go(Swap(0), P(1)); go(Pour(0), P(1));\n",
    );
    assert!(!func(&out, "go").contains("rt_freeze_enter"), "{out}");
    assert!(!func(&out, "Swap.mix").contains("rt_freeze_enter"), "{out}");
    assert_eq!(out.matches("call rt_freeze_enter(").count(), 1, "{out}");
}

#[test]
fn what_cannot_be_a_second_name_is_not_locked() {
    let add = "void add(const List<int> from, List<int> to) { to.push(from.size()); }\n";
    // The one written to was made here and never given away.
    assert_eq!(
        locks(
            &format!("{add}void g(List<int> a) {{ List<int> b = []; add(a, b); }}\n"),
            "g"
        ),
        0
    );
    // Types that have nothing in common.
    let put = "void put(const List<int> from, P to) { to.x = from.size(); }\n";
    assert_eq!(
        locks(
            &format!("{put}void g(List<int> a, P p) {{ put(a, p); }}\n"),
            "g"
        ),
        0
    );
    // Nothing is written at all, or both are views.
    let sum = "int sum(const List<int> a, List<int> b) { return a.size() + b.size(); }\n";
    assert_eq!(
        locks(&format!("{sum}void g(List<int> a) {{ sum(a, a); }}\n"), "g"),
        0
    );
    // The caller's own view is covered already.
    assert_eq!(
        locks(
            &format!("{add}void g(const List<int> a, List<int> b) {{ add(a, b); }}\n"),
            "g"
        ),
        0
    );
}

#[test]
fn a_store_checks_only_what_can_be_locked() {
    // Nothing in this program locks anything.
    let out = fine("bump(P(1));\n");
    assert!(!out.contains("rt_check_mutable"), "{out}");
    // A `const` block on an `H` locks the `P` in it while `bump` runs.
    let out = fine("void g(H h, P p) { h.ps.push(p); const h { bump(p); } }\n");
    assert!(func(&out, "bump").contains("rt_check_mutable"), "{out}");
    // Except where the object is this function's own.
    let out = fine(
        "void g(H h) { const h { print(h.p.x); } }\n\
         int own() { P p = P(1); p.x = 2; return p.x; }\n",
    );
    assert!(!func(&out, "own").contains("rt_check_mutable"), "{out}");
    // A lock the compiler puts in counts like one that is written.
    let out = fine(
        "void add(const H from, H to) { to.p.x = from.p.x; }\n\
         void g(H a, H b) { add(a, b); }\n",
    );
    assert!(func(&out, "add").contains("rt_check_mutable"), "{out}");
}

#[test]
fn a_const_local_copies_only_what_can_still_change() {
    let g = |body: &str| {
        let out = fine(&format!(
            "void zero(P p) {{ Zero z = Zero(p); print(z.p.x); }}\n\
             void away(List<H> hs) {{ Chan<H> c = Chan<H>(1); send(c, hs.pop()); }}\n\
             int g(List<H> hs, Chan<H> c) {{ int n = 0; {body} return n; }}\n"
        ));
        let g = func(&out, "g");
        let (view, copy) = (g.contains("rt_view"), g.contains("rt_snapshot"));
        assert!(view != copy, "one of the two: {body}\n{g}");
        copy
    };
    for body in [
        "const H h = hs[0]; n = h.p.x;",
        "for (int i in 0 .. hs.size()) { const H h = hs[i]; n = n + h.p.x + get(h.p); }",
        "const List<P> ps = hs[0].ps; for (P p in ps) { n = n + p.x; }",
        "const P p = hs[0].p; n = same(p).x;",
        // Changed before, and something else changed after.
        "hs[0].p.x = 4; const H h = hs[0]; List<str> l = []; l.push(\"a\"); n = h.p.x + l.size();",
    ] {
        assert!(!g(body), "copied for nothing: {body}");
    }
    for body in [
        // Changed afterwards: by the function, by a call, on the next turn.
        "const H h = hs[0]; hs[0].p.x = 5; n = h.p.x;",
        "const H h = hs[0]; bump(hs[0].p); n = h.p.x;",
        "const H h = hs[0]; hs[0].ps.push(P(1)); n = h.ps.size();",
        "for (int i in 0 .. hs.size()) { const P p = hs[i].p; n = p.x; hs[i].p.x = n; }",
        "const H h = hs[0]; Run r = () => bump(hs[0].p); r.run(); n = h.p.x;",
        // Not frozen, it would be changed, or leave.
        "const P p = hs[0].p; bump(p); n = p.x;",
        "const P p = hs[0].p; P q = p; q.x = 2; n = p.x;",
        "const P p = hs[0].p; hs[0].ps.push(p);",
        // A destructor changes it: run here, and in a function called here.
        "const H h = hs[0]; if (n == 0) { Zero z = Zero(hs[0].p); n = z.p.x; } n = h.p.x;",
        "const H h = hs[0]; zero(hs[0].p); n = h.p.x;",
        "const H h = hs[0]; List<Zero> l = [Zero(hs[0].p)]; l.clear(); n = h.p.x;",
        // To be sent, a value must have no second name.
        "const H h = hs[0]; send(c, hs.pop()); n = h.p.x;",
        "const H h = hs[0]; away(hs); n = h.p.x;",
    ] {
        assert!(g(body), "not copied: {body}");
    }
}

#[test]
fn an_ordered_map_is_changed_and_locked_like_a_map() {
    refused(
        "void f(const OrderedMap<str, P> m) { OrderedMap<str, P> n = m; n.remove(\"a\"); }\n",
        "`m` is a `const` parameter",
    );
    refused(
        "void f(const OrderedMap<str, P> m) { match (m.get(\"a\")) { case Some(P p): { bump(p); } case None: {} } }\n",
        "`m` is a `const` parameter",
    );
    let out = fine(
        "void put(const OrderedMap<str, P> a, OrderedMap<str, P> b) { b.set(\"x\", P(a.size())); }\n\
         void part(const OrderedMap<str, P> a, P p) { p.x = a.size(); }\n\
         void other(const OrderedMap<str, P> a, Map<str, P> b) { b.set(\"x\", P(a.size())); }\n\
         void g(OrderedMap<str, P> a, OrderedMap<str, P> b) { put(a, b); }\n\
         void h(OrderedMap<str, P> a, P p) { part(a, p); }\n\
         void i(OrderedMap<str, P> a, Map<str, P> b) { other(a, b); }\n",
    );
    for (name, locks) in [("g", 1), ("h", 1), ("i", 0)] {
        let f = func(&out, name);
        assert_eq!(f.matches("rt_freeze_enter").count(), locks, "{f}");
    }
}

#[test]
fn a_view_into_an_arena_is_locked_and_a_const_local_of_one_is_copied() {
    let locks = |src: &str| {
        func(&fine(src), "g")
            .matches("call rt_freeze_enter(")
            .count()
    };
    let build = "P build(Arena a) { return a.make(P(1)); }\n";
    // Type by type, like a view on the heap.
    let add = "void add(const H from, P to) { to.x = from.p.x; }\n";
    assert_eq!(
        locks(&format!(
            "{build}{add}void g(Arena a) {{ H h = a.make(H(build(a), [], {{}})); add(h, h.p); }}\n"
        )),
        1
    );
    // In an arena any object may be the last that keeps a destructor away.
    let set = "type L { str s; }\n\
               void set(const P p, L l) { l.s = \"\"; print(p.x); }\n\
               void g(P p, L l) { set(p, l); }\n";
    assert_eq!(locks(set), 0);
    assert_eq!(
        locks(&format!(
            "{set}void z(Arena a, P p) {{ a.make(Zero(p)); }}\n"
        )),
        1
    );
    let local = "int g(List<P> ps) { const P p = ps[0]; return p.x; }\n";
    assert!(fine(local).contains("rt_view"));
    let out = fine(&format!("{build}{local}"));
    assert!(func(&out, "g").contains("rt_snapshot"), "{out}");
    // Frozen for good in an arena: the store in `bump` has to look.
    let out = fine(
        "const type K { P p; }\n\
         void g(Arena a, P p) { K k = a.make(K(p)); bump(k.p); }\n",
    );
    assert!(func(&out, "bump").contains("rt_check_mutable"), "{out}");
}

/// A call through such an interface holds neither the lambda nor the list it
/// was read from (src/middle/lower/hold.rs, `quiet`).
#[test]
fn a_lambda_behind_a_const_method_changes_nothing_it_captured() {
    for body in ["l.clear()", "l.push(P(1))", "bump(l[0])"] {
        refused(
            &format!(
                "interface Calm {{ const void go(); }}\n\
                 void f(List<P> l) {{ Calm c = () => {body}; c.go(); }}\n"
            ),
            "const",
        );
    }
}
