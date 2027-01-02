//! `stack(..)` (docs/reference.md §7.7): what is built in the frame, and what
//! is refused. The errors with the most to say are in corpus/errors.

use super::*;

const TYPES: &str = "type Point { int x; int y; }\n\
                     type Box { bool on; }\n\
                     type Line { Point a; Point b; }\n\
                     bool ok(Point p) { return p.x > 2; }\n\
                     Point mk() { return Point(1, 1); }\n";

fn refused(src: &str, want: &str) {
    match compile_str(&format!("{TYPES}{src}"), "t") {
        Ok(_) => panic!("accepted: {src}"),
        Err(d) => assert!(d.to_string().contains(want), "{src}\n{d}"),
    }
}

#[test]
fn every_object_written_in_the_brackets_is_in_the_frame() {
    let out = ir(&format!(
        "{TYPES}Point p = mk();\n\
         Line l = stack(Line(Point(1, 2), mk()));\n\
         Array<Point> ps = stack([Point(3, 4); 2 * 3]);\n\
         List<int> xs = stack([1]);\n\
         Point q = stack(clone(p));"
    ));
    let main = out.split("$main").nth(1).unwrap();
    assert_eq!(main.matches(" on stack").count(), 4, "{main}");
    assert!(
        !main.replace(" on stack", "").contains("alloc type") || !main.contains("rt_list_new(")
    );
    for made in ["rt_flat_array_on(", "rt_list_new_on("] {
        assert!(main.contains(made), "{made}\n{main}");
    }
    assert!(!main.contains("rc_inc"), "{main}");
}

#[test]
fn only_something_new_can_be_built() {
    let new = "`stack` builds what is written in its brackets, and ";
    refused(
        "Option<int> f(Option<Point> o) { Point p = stack(o?); return Option<int>.Some(p.x); }",
        &format!("{new}`?` takes this out of"),
    );
    refused(
        "List<str> l = stack(\"a\".split(\",\"));",
        "not built by a function of the program",
    );
    refused(
        "Point p = mk(); Point q = stack(p);",
        &format!("{new}this exists"),
    );
    refused("int n = stack(4);", "and int is none");
    refused(
        "str s = stack(\"a\" + \"b\");",
        "the size of a text is not known",
    );
    refused("Box b = stack();", "`stack` takes one argument");
    refused(
        "Chan<int> c = stack(Chan<int>(1));",
        "a channel is shared between threads",
    );
    refused("Arena a = stack(Arena());", "an arena lives as long as");
}

#[test]
fn an_array_has_a_length_the_compiler_knows() {
    refused(
        "int n = 3; Array<int> a = stack([0; n]);",
        "size of this array",
    );
    refused(
        "Array<int> a = stack([0; 3 - 5]);",
        "an array of -2 elements",
    );
    refused(
        "Array<int> a = [1]; Array<int> b = stack(clone(a));",
        "the length of an array that is copied",
    );
    compile_str(
        "const int WIDE = 4; const int more = 2; Array<int> a = stack([0; WIDE * more]);",
        "t",
    )
    .expect("compiles");
}

#[test]
fn it_runs_once_where_it_is_written() {
    refused(
        "while (ok(stack(Point(1, 2)))) { }",
        "the condition of a `while`",
    );
    refused(
        "print(true && ok(stack(Point(1, 2))));",
        "the right side of `&&`",
    );
    refused(
        "Box b = stack(Box(true && ok(Point(1, 2))));",
        "this object is built in the right side of `&&`",
    );
    refused(
        "Option<Point> o = Option<Point>.None; Point p = o.or(stack(Point(1, 2)));",
        "the value `or` falls back to",
    );
    refused(
        "type Late { Point at = stack(Point(1, 2)); } Late l = Late();",
        "a default value",
    );
    refused(
        "const Point ORIGIN = stack(Point(0, 0));",
        "lives as long as the program",
    );
}

#[test]
fn a_constant_in_the_frame_shares_nothing_that_changes() {
    refused(
        "void work(Point p) { const Line l = stack(Line(p, Point(3, 4))); } work(mk());",
        "the rest of the program can change",
    );
    refused(
        "void work() { Point p = stack(Point(1, 2)); const Point q = p; } work();",
        "a `const` needs a copy of the `Point` built on the stack at line 6",
    );
}

#[test]
fn a_stack_object_is_not_sent() {
    refused(
        "Chan<Point> c = Chan<Point>(1);\nsend(c, stack(Point(1, 2)));",
        "cannot send the `Point` built on the stack at line 7 to another thread",
    );
}

#[test]
fn a_local_of_an_outer_block_cannot_keep_it() {
    refused(
        "void work(bool b) {\nPoint best = mk();\nif (b) {\nbest = stack(Point(1, 1));\n}\n\
         print(best.x);\n}\nwork(true);",
        "`best` lives longer than the `Point` built on the stack at line 9",
    );
    refused(
        "void work() {\nBox keep = Box(true);\nLine l = stack(Line(mk(), mk()));\n\
         for (int i in 0 .. 2) {\nl.a = stack(Point(i, i));\n}\nprint(l.a.x);\n}\nwork();",
        "lives longer than the `Point` built on the stack at line 10",
    );
}

#[test]
fn what_is_gone_before_it_may_hold_it() {
    for src in [
        "void work() { List<Point> ps = []; Point p = stack(Point(1, 2)); ps.push(p); } work();",
        "void work() { Point p = stack(Point(1, 2)); Option<Point> o = Option<Point>.Some(p); \
         if (o.is_some()) { print(1); } } work();",
        "Point work() { Point p = stack(Point(1, 2)); return clone(p); } print(work().x);",
        "int work() { Point p = stack(Point(1, 2)); return p.x; } print(work());",
    ] {
        compile_str(&format!("{TYPES}{src}"), "t").unwrap_or_else(|d| panic!("{src}\n{d}"));
    }
}

#[test]
fn a_large_frame_is_asked_for_before_it_is_entered() {
    let c = compile_str(
        "int f(int n) { Array<int> a = stack([n; 5000]); return a[1]; } print(f(1));\n\
         int g(int n) { Array<int> a = stack([n; 100]); return a[1]; } print(g(1));\n\
         int h(int n) { Array<int> a = stack([n; 8]); return a[1]; } print(h(1));",
        "t",
    )
    .expect("compiles");
    assert_eq!(c.matches("rt_stack_check_frame(").count(), 1, "{c}");
    assert_eq!(c.matches("__attribute__((noinline))").count(), 2, "{c}");
}

/// What the version of `f` that builds for its caller looks like.
fn version(src: &str, f: &str) -> String {
    let out = ir(&format!("{TYPES}{src}"));
    let at = out.split(&format!("func {f}$room(")).nth(1);
    let body = at.unwrap_or_else(|| panic!("no version of {f}\n{out}"));
    body.split("\nfunc ").next().unwrap().to_string()
}

#[test]
fn a_called_function_gets_a_version_only_when_asked() {
    let src = "Point make(int n) { Point p = Point(n, 2); p.y = 3; return p; }\n\
               print(make(1).x);";
    assert!(!ir(&format!("{TYPES}{src}")).contains("$room"));
    let src = format!("{src}\nPoint q = stack(make(1)); Point r = stack(make(2));");
    let body = version(&src, "make");
    assert!(
        body.contains("= alloc type") && body.contains(" at v"),
        "{body}"
    );
    assert!(!body.contains("rc_"), "{body}");
    let out = ir(&format!("{TYPES}{src}"));
    assert_eq!(out.matches("func make$room(").count(), 1, "{out}");
    assert_eq!(out.matches("call rt_stack_room()").count(), 2, "{out}");
}

#[test]
fn a_result_is_followed_through_calls() {
    let src = "Point make(int n) { if (n == 0) { return mk(); } return make(n - 1); }\n\
               Point q = stack(make(1));";
    let body = version(src, "make");
    assert!(body.contains("call mk$room("), "{body}");
    assert!(body.contains("call make$room("), "{body}");
    assert!(version(src, "mk").contains(" at v"));
    let body = version(
        "List<int> some() { List<int> xs = [1]; xs.push(2); return xs; }\nList<int> q = stack(some());",
        "some",
    );
    assert!(body.contains("rt_list_new_room("), "{body}");
}

#[test]
fn a_reference_to_what_is_in_the_frame_or_constant_is_not_released() {
    let end = |src: &str| {
        let out = ir(&format!("{TYPES}{src}"));
        let main = out.split("func $main").nth(1).unwrap().to_string();
        main.split("stack_dying").skip(1).collect::<String>()
    };
    let line = "Line l = stack(Line(Point(1, 2), Point(3, 4)));";
    assert!(!end(line).contains("rc_dec"), "{}", end(line));
    // Another object may be there by then.
    let put = format!("{line}\nl.a = mk();");
    assert_eq!(end(&put).matches("rc_dec").count(), 1, "{}", end(&put));
    let put = format!("void set(Line l) {{ l.b = mk(); }}\n{line}\nset(l);");
    assert_eq!(end(&put).matches("rc_dec").count(), 2, "{}", end(&put));
}
