//! `FlatList<T>` (docs/reference.md §3.9a): what the compiler holds, marks and
//! refuses. What a list does when it runs, and the errors with the most to
//! say, are in the corpus, from 1860.

use super::*;

const TYPES: &str = "type Point { int x; int y; }\n\
                     type Board { FlatList<Point> points; }\n\
                     void grow(FlatList<Point> points) { points.push(Point(1, 1)); }\n\
                     int look(Point p) { return p.x; }\n\
                     FlatList<Point> start() { return [Point(1, 2)]; }\n";

fn refused(src: &str, want: &str) {
    match compile_str(&format!("{TYPES}{src}"), "t") {
        Ok(_) => panic!("accepted: {src}"),
        Err(d) => assert!(d.to_string().contains(want), "{src}\n{d}"),
    }
}

/// The body of `void test(..)`, which comes last but for the program's own.
fn body(src: &str) -> String {
    let out = ir(&format!("{TYPES}{src}"));
    let at = out.find("test(").expect("there is a function `test`");
    out[at..].split("$main").next().unwrap().to_string()
}

#[test]
fn a_new_item_is_built_in_the_frame() {
    let out = body(
        "void test(Point p) {\n\
             FlatList<Point> v = [];\n\
             v.push(Point(1, 2));\n\
             v.push(clone(p));\n\
             v[0] = Point(3, 4);\n\
         }",
    );
    assert_eq!(out.matches(" on stack").count(), 3, "{out}");
    assert_eq!(out.matches("alloc type").count(), 3, "{out}");
    assert_eq!(out.matches("rt_flat_push(").count(), 2, "{out}");
}

#[test]
fn no_mark_without_a_call_that_may_change_the_size() {
    let out = body(
        "void test(FlatList<Point> v) {\n\
             for (Point p in v) { print(look(p)); }\n\
             Point p = v[0];\n\
             print(look(p));\n\
             grow(v);\n\
         }",
    );
    assert!(!out.contains("rt_flat_use"), "{out}");
}

#[test]
fn a_call_that_may_change_the_size_is_marked() {
    let out = body(
        "void test(FlatList<Point> v, FlatList<Point> w) {\n\
             Point p = v[0];\n\
             Point q = v[1];\n\
             grow(w);\n\
             print(p.x + q.x);\n\
         }",
    );
    for mark in ["rt_flat_use(", "rt_flat_done("] {
        assert_eq!(out.matches(mark).count(), 2, "{out}");
    }
    // A list that is made here is none that somebody else gave.
    let out = body(
        "void test() {\n\
             FlatList<Point> v = [Point(1, 2)];\n\
             FlatList<Point> w = [];\n\
             Point p = v[0];\n\
             w.push(Point(p.x, 1));\n\
             print(p.x);\n\
         }",
    );
    assert!(!out.contains("rt_flat_use"), "{out}");
}

#[test]
fn the_list_is_held_where_its_variable_may_change() {
    let held = |src: &str| body(src).matches("rc_inc").count();
    assert_eq!(
        held("void test(FlatList<Point> v) { Point p = v[0]; print(look(p)); }"),
        0
    );
    assert_eq!(
        held("void test(Board b) { Point p = b.points[0]; print(look(p)); }"),
        1
    );
    // The variable itself is counted by then, as any that is assigned.
    assert_eq!(
        held("void test(FlatList<Point> v) { Point p = v[0]; v = start(); print(look(p)); }"),
        2
    );
}

#[test]
fn a_change_of_size_is_refused_where_it_is_visible() {
    let want = "this changes the size of the list that `p` (line 7) is an item of";
    for change in [
        "push(Point(1, 2))",
        "pop()",
        "clear()",
        "truncate(0)",
        "reserve(9)",
    ] {
        refused(
            &format!(
                "void test(Board b) {{\nPoint p = b.points[0];\nb.points.{change};\n\
                 print(p.x);\n}}"
            ),
            want,
        );
    }
}

#[test]
fn what_cannot_be_pushed_names_clone() {
    refused(
        "void test(FlatList<Point> v, FlatList<Point> w) { v.push(w[0]); }",
        "write `push(clone(..))`",
    );
    refused(
        "void test(FlatList<Point> v, FlatList<Point> w) { v.push(w.pop()); }",
        "write `push(clone(..))`",
    );
    refused(
        "void test(FlatList<Point> v) { v.push(stack(Point(1, 2))); }",
        "write `push(clone(..))`",
    );
    refused(
        "void test(FlatList<Point> v, Point p) { v[0] = p; }",
        "write `clone(p)`",
    );
    refused(
        "type Node { Option<Hold> held; }\n\
         type Hold { Node node; }\n\
         Node make() { Node n = Node(Option<Hold>.None); \
         n.held = Option<Hold>.Some(Hold(n)); return n; }\n\
         void test(FlatList<Node> v) { v.push(make()); }",
        "the `Node` that `make` returns may be put in something",
    );
    refused(
        "type Seg { Point p; }\n\
         void test(FlatList<Seg> v) { Point p = stack(Point(1, 2)); v.push(Seg(p)); }",
        "it leads to the `Point` built on the stack",
    );
}

#[test]
fn what_is_no_method_says_what_there_is() {
    refused(
        "void test(FlatList<Point> v) { v.insert(0, Point(1, 2)); }",
        "FlatList<Point> has no method `insert`; it has `push`",
    );
    refused("void test(FlatList<Point> v) { v.sort(); }", "cmp");
    refused(
        "void test(FlatList<Point> v) { v.truncate(); }",
        "one argument",
    );
    refused(
        "void test() { FlatList<Point> v = [Point(1, 2); 3]; }",
        "one object in every place",
    );
}

#[test]
fn a_reference_to_an_item_may_be_passed_on_and_not_kept() {
    let kept = "`v[..]` is an item inside a FlatList and ";
    refused(
        "Point test(FlatList<Point> v) { return v[0]; }",
        &format!("{kept}is returned here"),
    );
    refused(
        "void test(FlatList<Point> v) { Option<Point> o = Option<Point>.Some(v[0]); }",
        &format!("{kept}is put in an enum here"),
    );
    refused(
        "Point same(Point p) { return p; }\n\
         void test(FlatList<Point> v) { print(same(v[0]).x); }",
        &format!("{kept}`same` may give it back"),
    );
    refused(
        "void test(FlatList<Point> v, Chan<FlatList<Point>> c) {\n\
         FlatList<Point> own = start(); Point p = own[0]; send(c, own); print(p.x); }",
        "this sends away the list that `p`",
    );
}

/// The same for an `Array` of structs.
#[test]
fn an_array_holds_structs_and_needs_no_mark() {
    let out = body(
        "void test(Array<Point> v, int n) {\n\
             Array<Point> w = [Point(1, 2); n];\n\
             Point p = v[0];\n\
             v[1] = Point(3, 4);\n\
             w.sort();\n\
             print(look(p));\n\
         }\n\
         int Point.cmp(Point other) { return x - other.x; }",
    );
    for call in [
        "rt_flat_array(",
        "rt_flat_put(",
        "rt_flat_at(",
        "rt_flat_sort(",
    ] {
        assert_eq!(out.matches(call).count(), 1, "{call}\n{out}");
    }
    assert!(!out.contains("rt_flat_use"), "{out}");
}

#[test]
fn an_array_of_what_has_no_one_size_keeps_its_slots() {
    for decl in [
        "void test(Array<str> v) { print(v[0]); }",
        "void test(Array<Array<Point>> v) { print(v[0].size()); }",
        "enum Kind { One; Two(str); }\nvoid test(Array<Kind> v) { print(v.size()); Kind k = v[0]; }",
        "const type Mark { int n; }\nvoid test(Array<Mark> v) { print(v[0].n); }",
    ] {
        let out = body(decl);
        assert_eq!(out.matches("rt_index_get(").count(), 1, "{out}");
    }
    refused(
        "interface Any { }\nvoid test(Array<Any> v) { print(v.size()); }",
        "use `List<Any>`",
    );
}

#[test]
fn an_array_on_the_stack_is_one_block() {
    let out = body("void test() { Array<Point> v = stack([Point(1, 2); 8]); print(v[1].x); }");
    assert!(out.contains("rt_flat_array_on("), "{out}");
    let src = format!(
        "{TYPES}void test() {{ Array<Point> v = stack([Point(1, 2); 8]); print(v[1].x); }}\ntest();"
    );
    let c = compile_str(&src, "t").unwrap();
    assert!(c.contains("RT_FLAT_ARRAY_REST(8, sizeof(T"), "{c}");
}

#[test]
fn what_an_array_cannot_take_names_clone() {
    for (src, want) in [
        (
            "void test(Point p) { Array<Point> v = [p; 4]; }",
            "`clone(p)`",
        ),
        ("void test(Point p) { Array<Point> v = [p]; }", "`clone(p)`"),
        ("void test(Array<Point> v) { v[0] = v[1]; }", "`clone(..)`"),
        (
            "Point test(Array<Point> v) { return v[0]; }",
            "inside an Array",
        ),
        (
            "void test(Array<Point> v) { v.push(Point(1, 1)); }",
            "no method `push`",
        ),
        (
            "void test(Array<Point> v) { const Point p = v[0]; }",
            "inside an Array",
        ),
    ] {
        refused(src, want);
    }
}

/// What a call built may be in a list that a `const` copies later.
#[test]
fn a_built_item_does_not_stand_in_the_way_of_a_const() {
    let src = "Point make() { return Point(1, 2); }\n\
               void test() {\n\
                   FlatList<Point> v = [make()];\n\
                   v.push(make());\n\
                   const FlatList<Point> w = v;\n\
                   print(w[0].x);\n\
               }\ntest();";
    compile_str(&format!("{TYPES}{src}"), "t").unwrap();
}
