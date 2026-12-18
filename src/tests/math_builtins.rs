//! lib/math.m31's float built-ins (src/middle/lower/mathbuiltin.rs): the
//! functions whose bodies become one runtime helper, which runtime/rt.h
//! makes a CPU instruction. The C is checked here; tests/math/test_ulp.sh
//! checks the answers, against mpmath and against the m31 bodies.

use super::*;

const MATH: &str = include_str!("../../lib/math.m31");

/// lib/math.m31 compiled as the standard library module `math`.
fn math_c() -> String {
    let toks = Lexer::new(MATH).tokenize().expect("lexes");
    let prog = crate::front::parser::Parser::new(toks)
        .stdlib()
        .parse_program("math")
        .expect("parses");
    crate::finish(prog, "c").expect("compiles")
}

/// The body of the emitted C function `name`: the lines after its
/// definition (`... name(...) {`) up to the closing `}` at the start of a
/// line.
fn body(c: &str, name: &str) -> String {
    let mut lines = c.lines();
    lines
        .by_ref()
        .find(|l| l.contains(&format!(" {name}(")) && l.ends_with(") {"))
        .unwrap_or_else(|| panic!("no definition of {name}"));
    lines
        .take_while(|l| *l != "}")
        .collect::<Vec<_>>()
        .join("\n")
}

const BUILTINS: &[(&str, &str)] = &[
    ("sqrt", "rt_fsqrt"),
    ("trunc", "rt_ftrunc"),
    ("floor", "rt_ffloor"),
    ("ceil", "rt_fceil"),
    ("round", "rt_fround"),
    ("fabs", "rt_ffabs"),
    ("copysign", "rt_fcopysign"),
    ("fma", "rt_ffma"),
];

#[test]
fn each_builtin_body_is_one_call_to_its_helper() {
    let c = math_c();
    for (name, helper) in BUILTINS {
        let b = body(&c, &format!("fn_math____{name}"));
        assert!(b.contains(&format!("= {helper}(")), "{name}:\n{b}");
        // Nothing else is called: no probe, no m31 helper, no conversion.
        assert_eq!(
            b.matches('(').count(),
            1,
            "{name} calls only {helper}:\n{b}"
        );
    }
}

#[test]
fn the_rest_of_the_library_is_still_m31() {
    let c = math_c();
    // exp and sin are not built-ins: their bodies are the m31 code, which
    // calls into the rest of the library.
    assert!(body(&c, "fn_math____exp").contains("fn_math____exp_wide("));
    assert!(body(&c, "fn_math____sin").contains("fn_math____reduce_half_pi("));
    // And a built-in is still called where the library uses it.
    assert!(body(&c, "fn_math____hypot").contains("fn_math____sqrt("));
}

#[test]
fn a_program_function_of_the_same_name_is_not_a_builtin() {
    let c = compile_str(
        "float sqrt(float x) {\n    return x;\n}\nprint(int(sqrt(4.0)));\n",
        "c",
    )
    .expect("compiles");
    assert!(!c.contains("rt_fsqrt("), "{c}");
}

#[test]
fn the_builtin_helpers_are_pure_and_never_allocate() {
    for (_, helper) in BUILTINS {
        assert!(crate::middle::lower::is_math_builtin(helper), "{helper}");
        assert!(!crate::middle::ir::rt_call_allocates(helper), "{helper}");
    }
    assert!(!crate::middle::lower::is_math_builtin("rt_fexp"));
}
