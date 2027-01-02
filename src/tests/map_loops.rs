//! Loops over maps (docs/reference.md §5.5): what is counted and marked, and
//! where nothing is. What a loop does when it runs, and the errors, are in
//! the corpus, from 2300.

use super::*;

const TYPES: &str = "type Box { int number; }\n\
                     void put(Map<str, Box> m) { m.set(\"a\", Box(1)); }\n\
                     void put_int(Map<str, int> m) { m.set(\"a\", 1); }\n\
                     int look(Box box) { return box.number; }\n";

/// The body of `void test(..)`, which comes last but for the program's own.
fn body(src: &str) -> String {
    let out = ir(&format!("{TYPES}{src}"));
    let at = out.find("test(").expect("there is a function `test`");
    out[at..].split("$main").next().unwrap().to_string()
}

#[test]
fn a_loop_that_changes_no_map_is_not_marked_and_counts_nothing() {
    let out = body(
        "void test(Map<str, Box> m) {\n\
             for (str key, Box box in m) { print(look(box) + key.size()); }\n\
         }",
    );
    assert!(out.contains("rt_map_next("), "{out}");
    for absent in [
        "rt_map_enter",
        "rt_map_leave",
        "rt_map_hold",
        "rt_map_drop",
        "rt_map_keys",
        "rt_map_find",
    ] {
        assert!(!out.contains(absent), "{absent}\n{out}");
    }
}

#[test]
fn a_map_of_another_type_may_change() {
    let out = body(
        "void test(Map<str, Box> m, Map<str, int> n) {\n\
             for (_, Box box in m) { print(look(box)); put_int(n); }\n\
         }",
    );
    assert!(!out.contains("rt_map_enter"), "{out}");
}

#[test]
fn a_call_that_may_change_the_map_is_marked() {
    let out = body(
        "void test(Map<str, Box> m, Map<str, Box> n) {\n\
             for (str key, Box box in m) { put(n); print(look(box) + key.size()); }\n\
         }",
    );
    assert_eq!(out.matches("rt_map_enter(").count(), 1, "{out}");
    assert_eq!(out.matches("rt_map_leave(").count(), 1, "{out}");
    assert!(
        !out.contains("rt_map_hold") && !out.contains("rt_map_drop"),
        "{out}"
    );
}

#[test]
fn a_loop_left_by_return_ends() {
    let out = body(
        "int test(OrderedMap<str, int> m) {\n\
             for (str key, int value in m) {\n\
                 m.remove(key);\n\
                 if (value > 3) { return value; }\n\
             }\n\
             return 0;\n\
         }",
    );
    assert_eq!(out.matches("rt_map_leave(").count(), 2, "{out}");
}

#[test]
fn the_loop_holds_a_map_that_its_variable_may_let_go_of() {
    let out = body(
        "void test(OrderedMap<str, int> m) {\n\
             OrderedMap<str, int> n = m;\n\
             for (str key, _ in n) { print(key.size()); n = {}; }\n\
         }",
    );
    let (before, _) = out.split_once("rt_map_next(").unwrap();
    assert_eq!(before.matches("rc_inc").count(), 2, "{out}");
}

#[test]
fn a_side_that_is_not_used_is_not_read() {
    let out = body("void test(Map<str, int> m) { for (str key, _ in m) { print(key); } }");
    assert!(
        out.contains("rt_map_key_at(") && !out.contains("rt_map_val_at("),
        "{out}"
    );
    let out = body("void test(Map<str, int> m) { for (_, int value in m) { print(value); } }");
    assert!(
        !out.contains("rt_map_key_at(") && out.contains("rt_map_val_at("),
        "{out}"
    );
}
