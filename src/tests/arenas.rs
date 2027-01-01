use super::*;

const NODE: &str = "type Node { int v; List<Node> next; }\n";

#[test]
fn a_program_without_arenas_has_nothing_of_them() {
    let c = compile_str(&format!("{NODE}Node n = Node(1, []); n.next.push(n);"), "c")
        .expect("compiles");
    assert!(
        c.contains("#define RT_NO_ARENA 1\n#include \"rt.h\""),
        "{c}"
    );
    let main = c
        .split("static void fn___main(void) {")
        .nth(1)
        .unwrap_or(&c);
    assert!(!main.contains("rt_arena_"), "{main}");
}

#[test]
fn make_builds_what_is_written_and_nothing_else() {
    let out = ir(&format!(
        "{NODE}Node f() {{ return Node(0, []); }}\n\
         Arena a = Arena();\nNode h = Node(1, []);\n\
         Node n = a.make(Node(f().v, [Node(2, [])]));"
    ));
    let count = |what: &str| out.matches(what).count();
    assert_eq!(count(" = alloc "), 4, "{out}");
    assert_eq!(
        out.lines()
            .filter(|l| l.contains(" = alloc ") && l.contains(" in v"))
            .count(),
        2,
        "{out}"
    );
    assert_eq!(count("call rt_list_new_in("), 2, "{out}");
    assert_eq!(count("call rt_list_new("), 2, "{out}");
}

#[test]
fn a_store_into_an_object_tells_the_arena_about_both_values() {
    let out = ir("type P { str s; }\nArena a = Arena();\nP p = a.make(P(\"x\"));\np.s = \"y\";");
    let store = out.rfind("    store ").expect("a store");
    let rest = &out[store..];
    let unhold = rest.find("call rt_arena_unhold(").expect("the old value");
    let hold = rest.find("call rt_arena_hold(").expect("the new value");
    let release = rest.find("rc_dec").expect("a release");
    assert!(unhold < hold && hold < release, "{rest}");
}
