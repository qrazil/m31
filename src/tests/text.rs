use super::*;

// ---- float text ---------------------------------------------------------

/// The module that formats floats is language source the lowering calls into,
/// so a float `to_str` or `print` inside it would be a call to itself.
#[test]
fn the_float_module_cannot_format_a_float_itself() {
    let fm = crate::resolve::stdlib::FLOATFMT;
    for body in [
        "str f(float x) { return x.to_str(); }",
        "void f(float x) { print(x); }",
        "bool f(str s) { return s.parse_float().is_some(); }",
    ] {
        let toks = Lexer::new(body).tokenize().expect("lexes");
        let prog = crate::front::parser::Parser::new(toks)
            .stdlib()
            .parse_program(fm)
            .expect("parses");
        let e = match crate::finish(prog, "c") {
            Ok(_) => panic!("expected the float module to be refused: {body}"),
            Err(d) => d.to_string(),
        };
        assert!(e.contains("cannot format or parse a float itself"), "{e}");
    }
}

/// Without the module loaded, a float conversion names the missing function
/// rather than emitting a call the C compiler would reject.
#[test]
fn a_float_conversion_without_the_module_is_a_named_compiler_bug() {
    assert!(err("print(1.5);").contains("was not loaded for a float conversion"));
}

// ---- code points ----------------------------------------------------------

/// `chars` and `from_chars` are lowered to calls into lib/__text.m31, so the
/// module using either through the method spelling would call itself.
#[test]
fn the_text_module_cannot_use_its_own_conversions() {
    let tm = crate::resolve::stdlib::TEXT;
    for body in [
        "List<int> f(str s) { return s.chars(); }",
        "str f(List<int> xs) { return str.from_chars(xs); }",
    ] {
        let toks = Lexer::new(body).tokenize().expect("lexes");
        let prog = crate::front::parser::Parser::new(toks)
            .stdlib()
            .parse_program(tm)
            .expect("parses");
        let e = match crate::finish(prog, "c") {
            Ok(_) => panic!("expected the text module to be refused: {body}"),
            Err(d) => d.to_string(),
        };
        assert!(
            e.contains("cannot call `chars` or `from_chars` itself"),
            "{e}"
        );
    }
}

/// Without the module loaded, a conversion names the missing function rather
/// than emitting a call the C compiler would reject.
#[test]
fn a_code_point_conversion_without_the_module_is_a_named_compiler_bug() {
    let e = err("List<int> cs = \"a\".chars();");
    assert!(
        e.contains("was not loaded for a code point conversion"),
        "{e}"
    );
    let e = err("List<int> cs = [97]; str s = str.from_chars(cs);");
    assert!(
        e.contains("was not loaded for a code point conversion"),
        "{e}"
    );
}

/// `byte_at` in a loop with nothing opaque in it reads the string's data
/// pointer and length once, before the loop, like `bytes` indexing does.
#[test]
fn byte_at_in_a_plain_loop_is_hoisted() {
    let out = ir("int count(str s) { int n = 0; int i = 0; \
                  while (i < s.size()) { if (s.byte_at(i) == 32) { n = n + 1; } i = i + 1; } \
                  return n; }\nprint(count(\"a b c\"));");
    assert!(out.contains("call rt_str_data_addr("), "{out}");
    // `i < s.size()` and `i` counting up from 0 prove the read in range, so
    // src/middle/prove.rs leaves no check at all.
    assert!(out.contains("call rt_str_byte_at_raw("), "{out}");
    assert!(!out.contains("call rt_str_byte_at("), "{out}");
}

/// A scanner keeps its position in an object field; the frozen check ahead
/// of that store reads one flag and does not stop the hoist.
#[test]
fn byte_at_in_a_loop_storing_a_field_is_hoisted() {
    let out = ir("type P { int at; }\nint skip(P p, str s, int n) { \
                  while (p.at < n) { if (s.byte_at(p.at) != 32) { break; } p.at = p.at + 1; } \
                  return p.at; }\nprint(skip(P(0), \"  x\", 3));");
    let f = out.split("func $main").next().unwrap();
    assert!(f.contains("call rt_check_mutable("), "{f}");
    assert!(f.contains("call rt_str_byte_at_ptr("), "{f}");
}

/// A `str` never changes, so a call the hoist pass cannot see into does not
/// stop its `byte_at` from being hoisted; it still stops the `List`'s.
#[test]
fn byte_at_in_a_loop_with_a_call_is_hoisted_and_the_list_is_not() {
    let out = ir("int bump(int x) { print(x); return x + 1; }\n\
                  int count(str s, List<int> l) { int n = 0; int i = 0; \
                  while (i < s.size()) { n = bump(n) + l[0]; if (s.byte_at(i) == 32) { n = n + 1; } i = i + 1; } \
                  return n; }\nprint(count(\"a b\", [1]));");
    let f = out.split("func $main").next().unwrap();
    assert!(f.contains("call rt_str_byte_at_raw("), "{f}");
    assert!(!f.contains("call rt_str_byte_at("), "{f}");
    assert!(f.contains("call rt_index_get("), "{f}");
    assert!(!f.contains("call rt_index_get_at("), "{f}");
}
