//! `simd8x16` (docs/simd-decision.md): where a vector may live, what it
//! refuses, the types its methods give, and the shape of what is emitted.
//! The corpus proves the values.

use super::{err, ir};
use crate::compile_str;

const V: &str = "simd8x16 v = simd8x16.splat(1); ";

fn refused(src: &str, what: &str) {
    let e = err(&format!("{V}{src}"));
    assert!(e.contains(what), "`{src}` gave: {e}");
}

#[test]
fn operators_are_refused() {
    for op in ["==", "!=", "<", "+", "&", "^"] {
        refused(&format!("print(v {op} v);"), "has no operators");
    }
    refused("print(v == 1);", "has no operators");
    refused("print(-v);", "cannot negate");
}

#[test]
fn nothing_converts_to_or_from_a_vector() {
    refused("print(v);", "has no text form");
    refused("print(str(v));", "has no text form");
    refused("int n = v;", "simd8x16");
    refused("simd8x16 w = 1;", "simd8x16");
}

#[test]
fn a_list_an_array_or_a_map_cannot_hold_one() {
    let what = "cannot be a type argument or an element";
    refused("List<simd8x16> xs = [];", what);
    refused("Array<simd8x16> xs = [v; 2];", what);
    refused("Map<str, simd8x16> m = {};", what);
    refused("Chan<simd8x16> c = Chan<simd8x16>(1);", what);
    refused("Option<simd8x16> o = Option<simd8x16>.None;", what);
}

#[test]
fn a_type_cannot_store_one() {
    for src in [
        "type P { simd8x16 v; }",
        "enum E { A(simd8x16); B; }",
        "type W<T> { T x; } W<simd8x16> w = W<simd8x16>(v);",
        "distinct simd8x16 Block;",
    ] {
        let e = err(&format!("{V}{src}"));
        assert!(e.contains("a `simd8x16` cannot be"), "`{src}` gave: {e}");
    }
}

#[test]
fn a_type_parameter_cannot_be_inferred_as_one() {
    let e = err(&format!("T same<T>(T x) {{ return x; }} {V}v = same(v);"));
    assert!(e.contains("cannot be a type argument"), "{e}");
}

#[test]
fn a_lambda_spawn_or_constant_cannot_hold_one() {
    let e = err(
        "interface F { int call(); } int run(F f) { return f.call(); } \
                 void go() { simd8x16 v = simd8x16.splat(1); print(run(() => v.mask())); } go();",
    );
    assert!(e.contains("captured by a lambda"), "{e}");
    let e = err("void w(simd8x16 v) { print(v.mask()); } spawn w(simd8x16.splat(1));");
    assert!(e.contains("a spawn argument"), "{e}");
    let e = err("const simd8x16 K = simd8x16.splat(1);");
    assert!(e.contains("simd8x16"), "{e}");
}

#[test]
fn lane_and_mask_are_int_and_the_rest_are_vectors() {
    let out = ir(&format!(
        "{V}int a = v.lane(0) + v.mask(); simd8x16 w = v.equal(v).less_than(v).and(v)\
         .or(v).xor(v).and_not(v).not(); print(a + w.mask());"
    ));
    for op in [
        "splat",
        "lane",
        "mask",
        "equal",
        "less_than",
        "and",
        "or",
        "xor",
        "and_not",
        "not",
    ] {
        assert!(out.contains(&format!("simd.{op} ")), "`{op}`:\n{out}");
    }
}

#[test]
fn arguments_are_checked() {
    refused("print(v.lane());", "`lane` takes one argument");
    refused("print(v.mask(1));", "`mask` takes no arguments");
    refused("v = v.equal(1);", "simd8x16");
    refused("v = v.shuffle(v);", "`simd8x16` has no method `shuffle`");
    refused("v = simd8x16.zero();", "no static method `zero`");
    refused("v = simd8x16.load(1, 0);", "from a `str` or a `bytes`");
    refused("v = simd8x16.load(\"a\");", "`load` takes two arguments");
}

#[test]
fn a_constant_outside_a_lane_is_refused() {
    refused("v = simd8x16.splat(256);", "256 is not a byte");
    refused("v = simd8x16.load_padded(\"\", 0, -1);", "-1 is not a byte");
}

#[test]
fn the_prelude_is_emitted_only_when_used() {
    let without = compile_str("print(1);", "c").expect("compiles");
    assert!(!without.contains("m31_simd"), "{without}");
    let with = compile_str(&format!("{V}print(v.mask());"), "c").expect("compiles");
    assert!(with.contains(crate::back::emit_c::simd::PRELUDE));
    assert!(with.contains("m31_simd8x16_mask("), "{with}");
}

#[test]
fn a_vector_returned_through_an_interface_brings_the_prelude() {
    let c = compile_str(
        "interface Scan { simd8x16 block(); } int f(Scan s) { return s.block().mask(); } print(1);",
        "c",
    )
    .expect("compiles");
    assert!(c.contains("m31_simd8x16 m31_simd8x16_load("), "{c}");
}
