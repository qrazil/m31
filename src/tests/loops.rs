//! The loop passes: src/middle/promote.rs, the `const` half of
//! src/middle/hoist.rs, and src/middle/prove.rs. The corpus (core/983-985,
//! traps/983-986) proves the answers do not change; these prove the passes
//! fired, or did not, where they should.

use super::*;

fn func<'a>(out: &'a str, name: &str) -> &'a str {
    let start = out
        .find(&format!("func {name}("))
        .unwrap_or_else(|| panic!("no func {name} in\n{out}"));
    let rest = &out[start..];
    let end = rest[1..]
        .find("\nfunc ")
        .map(|e| e + 1)
        .unwrap_or(rest.len());
    &rest[..end]
}

const SCAN: &str = "type P { str t; int at = 0; }\n\
    void skip(P p) { while (p.at < p.t.size()) { if (p.t.byte_at(p.at) != 32) { return; } p.at = p.at + 1; } }\n\
    void hold(P p) { const p { print(p.at); } }\n\
    P p = P(\"  x\"); skip(p); hold(p);";

/// The scanner's field is read once before the loop and written back on
/// the way out; inside, the loop has no field traffic left for it. The
/// loop is also versioned (src/middle/unswitch.rs): one copy without the
/// frozen check, chosen by `rt_is_mutable`, and the original with it.
#[test]
fn a_loop_carried_field_lives_in_a_register() {
    let out = ir(SCAN);
    let f = func(&out, "skip");
    let loads = f
        .lines()
        .filter(|l| l.contains("= load") && l.contains("[1]"))
        .count();
    // One load of `at` per copy, in its preheader, and one in the guard
    // (src/middle/invert.rs) that tests the loop before either.
    assert_eq!(loads, 3, "{f}");
    // Every store left is a write-back: a block holding only the store.
    let stores = f.lines().filter(|l| l.contains("store ")).count();
    let blocks_of_one = f
        .split("\nblock")
        .filter(|b| b.matches("\n    ").count() == 2 && b.contains("store "))
        .count();
    assert_eq!(stores, blocks_of_one, "{f}");
    // The frozen check stays where the store was in the original, and is
    // asked once up front for the copy. It is there because `hold` locks a
    // `P`: src/middle/views.rs takes out a check nothing can answer with yes.
    assert_eq!(f.matches("call rt_check_mutable(").count(), 1, "{f}");
    assert!(f.contains("call rt_is_mutable("), "{f}");
}

/// The same loop's read is proven in range. Its `+ 1` keeps the checked
/// add: gcc drops that check itself once the field is in a register.
#[test]
fn the_scanners_bounds_check_is_proven_away() {
    let out = ir(SCAN);
    let f = func(&out, "skip");
    assert!(f.contains("call rt_str_byte_at_raw("), "{f}");
    assert!(!f.contains("call rt_str_byte_at_ptr("), "{f}");
    assert!(f.contains("iadd"), "{f}");
}

/// A field some store sets negative is not trusted to be an index.
#[test]
fn a_field_stored_negative_keeps_its_check() {
    let src = SCAN.replace("skip(p);", "p.at = 0 - 1; skip(p);");
    let out = ir(&src);
    let f = func(&out, "skip");
    assert!(f.contains("call rt_str_byte_at_ptr("), "{f}");
}

/// Two names for one field type: the pass does no alias analysis.
#[test]
fn two_objects_of_one_type_are_left_alone() {
    let out = ir("type P { int at = 0; }\n\
        void hold(P p) { const p { print(p.at); } }\n\
        void two(P a, P b) { while (a.at < 10) { b.at = b.at + 1; a.at = a.at + 1; } }\n\
        P x = P(); two(x, x); print(x.at);");
    let f = func(&out, "two");
    // Both stores stay in both copies of the loop.
    assert_eq!(f.matches("store ").count(), 4, "{f}");
}

/// A call the pass cannot see into keeps the field in memory.
#[test]
fn an_opaque_call_keeps_the_field_in_memory() {
    let out = ir("type P { int at = 0; }\n\
        void go(P p) { while (p.at < 10) { print(p.at); p.at = p.at + 1; } }\n\
        P x = P(); go(x);");
    let f = func(&out, "go");
    assert!(f.matches("load ").count() >= 2, "{f}");
}

/// A frozen List's data and length are read once even across a call.
#[test]
fn a_const_parameter_is_hoisted_across_a_call() {
    let out = ir("int bump(int x) { print(x); return x + 1; }\n\
        int weigh(const List<int> xs) { int t = 0; for (int i in 0 .. xs.size()) { t = bump(t) + xs[i]; } return t; }\n\
        const List<int> f = [1, 2]; print(weigh(f));");
    let f = func(&out, "weigh");
    assert!(f.contains("call rt_index_get_at("), "{f}");
}

/// The same loop over a List that is not frozen is not hoisted.
#[test]
fn a_mutable_list_is_not_hoisted_across_a_call() {
    let out = ir("int bump(int x) { print(x); return x + 1; }\n\
        int weigh(List<int> xs) { int t = 0; for (int i in 0 .. xs.size()) { t = bump(t) + xs[i]; } return t; }\n\
        print(weigh([1, 2]));");
    let f = func(&out, "weigh");
    assert!(!f.contains("call rt_index_get_at("), "{f}");
}

/// A module constant read inside a loop that calls out.
#[test]
fn a_module_constant_is_hoisted_across_a_call() {
    let out = ir("const List<int> T = [1, 2, 3];\n\
        int bump(int x) { print(x); return x + 1; }\n\
        int sum() { int t = 0; for (int i in 0 .. 3) { t = bump(t) + T[i]; } return t; }\n\
        print(sum());");
    let f = func(&out, "sum");
    assert!(f.contains("call rt_index_get_at("), "{f}");
}

/// A `const` block that encloses the loop; one inside the loop is a
/// barrier.
#[test]
fn a_const_block_around_the_loop_is_hoisted_and_one_inside_is_not() {
    let out = ir("int bump(int x) { print(x); return x + 1; }\n\
        int around(List<int> xs) { int t = 0; const xs { for (int i in 0 .. xs.size()) { t = bump(t) + xs[i]; } } return t; }\n\
        int inside(List<int> xs) { int t = 0; for (int i in 0 .. 2) { const xs { t = bump(t) + xs[i]; } } return t; }\n\
        print(around([1, 2])); print(inside([1, 2]));");
    assert!(
        func(&out, "around").contains("call rt_index_get_at("),
        "{out}"
    );
    assert!(
        !func(&out, "inside").contains("call rt_index_get_at("),
        "{out}"
    );
}

/// A `Ref` loaded from the object before its `const` block is not what the
/// block froze (core/987): one loaded inside the block is.
#[test]
fn only_a_load_inside_the_const_block_is_frozen() {
    let out = ir("type B { List<int> items; }\n\
        int bump(int x) { print(x); return x + 1; }\n\
        int before(B b) { List<int> xs = b.items; b.items = [9]; int t = 0; const b { for (int i in 0 .. xs.size()) { t = bump(t) + xs[i]; } } return t; }\n\
        int inside(B b) { int t = 0; const b { List<int> xs = b.items; for (int i in 0 .. xs.size()) { t = bump(t) + xs[i]; } } return t; }\n\
        print(before(B([1, 2]))); print(inside(B([1, 2])));");
    assert!(
        !func(&out, "before").contains("call rt_index_get_at("),
        "{out}"
    );
    assert!(
        func(&out, "inside").contains("call rt_index_get_at("),
        "{out}"
    );
}

/// The block's region ends at its `rt_freeze_leave(obj, took)`: a `Ref`
/// loaded inside the block is not frozen in a loop that runs after it.
#[test]
fn a_load_inside_the_const_block_is_not_frozen_after_it() {
    let out = ir("type B { List<int> items; }\n\
        int bump(int x) { print(x); return x + 1; }\n\
        int after(B b) { List<int> xs = b.items; const b { xs = b.items; } int t = 0; for (int i in 0 .. xs.size()) { t = bump(t) + xs[i]; } return t; }\n\
        print(after(B([1, 2])));");
    let f = func(&out, "after");
    assert!(!f.contains("call rt_index_get_at("), "{f}");
    assert!(!f.contains("rt_seq_data_addr"), "{f}");
}

/// A loop is guarded by a copy of its test (src/middle/invert.rs), so the
/// work the other passes put ahead of it -- `rt_is_mutable`, the field
/// loads -- runs only when the loop does.
#[test]
fn the_preheaders_run_after_the_loops_test() {
    let out = ir(SCAN);
    let f = func(&out, "skip");
    let first = f
        .lines()
        .find_map(|l| l.trim().strip_prefix("jump "))
        .unwrap_or_else(|| panic!("{f}"));
    let start = f
        .find(&format!("\n{first}:"))
        .unwrap_or_else(|| panic!("no {first} in {f}"));
    let rest = &f[start + 1..];
    let guard = &rest[..rest.find("\nblock").unwrap_or(rest.len())];
    assert!(guard.contains("icmp <"), "{guard}");
    assert!(guard.contains("brif "), "{guard}");
    assert!(!guard.contains("rt_is_mutable"), "{guard}");
}
