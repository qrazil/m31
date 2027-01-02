//! Which functions check the stack (src/middle/probe.rs) and which get a
//! version that does not (src/middle/bounded.rs). That a program which runs
//! out of stack says so is for corpus/traps 981 to 986 and 1760 on to show.

use super::ir;
use crate::compile_str;

/// What the emitter writes in front of `func`: own frame, tree, room asked.
fn stack(src: &str, func: &str) -> [Option<u64>; 3] {
    let out = compile_str(src, "c").expect("expected this program to compile");
    let name = format!("fn_{func}(");
    let lines: Vec<&str> = out.lines().collect();
    let at = (lines.windows(2))
        .position(|w| w[0].starts_with("/* stack:") && w[1].contains(&name))
        .unwrap_or_else(|| panic!("no {func} in {out}"));
    let words: Vec<&str> = lines[at].split([' ', ',']).collect();
    let after = |w: &str| {
        let i = words.iter().position(|x| *x == w).expect("a number");
        words[i + 1].parse().ok()
    };
    [after("own"), after("tree"), after("asks")]
}

#[test]
fn a_function_with_a_small_known_tree_does_not_check() {
    let src = "int low(int n) { return n * 3; }\n\
        int high(int n) { return low(n) + low(n + 1); }\n\
        print(high(1));";
    let [low, low_tree, asks] = stack(src, "low");
    assert_eq!((low, asks), (low_tree, None));
    let [own, tree, asks] = stack(src, "high");
    assert_eq!(tree, Some(own.unwrap() + low.unwrap()));
    assert_eq!(asks, None);
}

#[test]
fn recursion_checks_whoever_it_goes_through() {
    let src = "int even(int n) { if (n == 0) { return 1; } return odd(n - 1); }\n\
        int odd(int n) { if (n == 0) { return 0; } return even(n - 1); }\n\
        int above(int n) { return even(n); }\n\
        print(above(4));";
    for func in ["even", "odd", "above"] {
        let [_, tree, asks] = stack(src, func);
        assert_eq!((tree, asks), (None, Some(0)), "{func}");
    }
}

#[test]
fn a_call_through_an_interface_checks() {
    let src = "interface Shape { int size(); }\n\
        type Dot { int n; }\n\
        int Dot.size() { return n; }\n\
        int ask(Shape s) { return s.size(); }\n\
        print(ask(Dot(1)));";
    assert_eq!(stack(src, "ask")[2], Some(0));
    // The caller made room for it.
    assert_eq!(stack(src, "Dot___size")[2], None);
}

#[test]
fn a_destructor_always_checks() {
    let src = "type Part { int n; }\n\
        void Part.drop() { n = n + 1; }\n\
        Part p = Part(1); print(p.n);";
    assert_eq!(stack(src, "Part___drop")[2], Some(0));
}

#[test]
fn a_large_frame_asks_for_itself() {
    let src = "int wide(int n) { Array<int> a = stack([n; 500]); return a[3]; }\n\
        int top(int n) { if (n == 0) { return 0; } return top(n * 7 % 5) + wide(n); }\n\
        int deep(int n) { Array<int> a = stack([n; 900]); return deep(a[n % 900]) + 1; }\n\
        print(top(1) + deep(2));";
    // 4000 bytes of objects, within what every check promises.
    assert_eq!(stack(src, "wide")[2], None);
    let [own, _, asks] = stack(src, "deep");
    assert!(own.unwrap() > 7200);
    assert_eq!(asks, own);
}

/// The numbers `rt_stack_fits` is asked with for `func`: from, base, most.
fn bounds(src: &str, func: &str) -> Option<[i64; 3]> {
    let out = ir(src);
    let body = &out[out.find(&format!("func {func}(")).expect("the function")..];
    let body = &body[..body[1..].find("\nfunc ").unwrap_or(body.len() - 1)];
    let call = body.split("rt_stack_fits(").nth(1)?;
    let args: Vec<&str> = call[..call.find(')').unwrap()].split(", ").collect();
    let value = |v: &str| {
        let line = body
            .lines()
            .find(|l| l.trim().starts_with(&format!("{v} = ")));
        let number = line.expect("a constant").split_whitespace().last();
        number.unwrap().parse().expect("a number")
    };
    Some([value(args[1]), value(args[2]), value(args[3])])
}

const FIB: &str = "int fib(int n) { if (n < 2) { return n; } return fib(n - 1) + fib(n - 2); }\n\
    print(fib(5));";

#[test]
fn fib_runs_without_checks_up_to_92() {
    assert_eq!(bounds(FIB, "fib"), Some([i64::MIN, 1, 92]));
    let out = ir(FIB);
    let fast = &out[out.find("func fib$fast(").expect("the second version")..];
    for op in ["iadd", "isub"] {
        assert!(!fast.contains(&format!(" = {op} ")), "{fast}");
    }
    assert_eq!(fast.matches("call fib$fast(").count(), 2, "{fast}");
}

#[test]
fn a_recursion_that_ends_at_one_number_starts_there() {
    let src = "int down(int n) { if (n == 0) { return 0; } return down(n - 1) + 1; }\n\
        print(down(5));";
    assert_eq!(bounds(src, "down"), Some([0, 0, 4096]));
}

#[test]
fn a_check_that_can_fire_early_stays() {
    let src = "int fact(int n) { if (n <= 1) { return 1; } return n * fact(n - 1); }\n\
        print(fact(5));";
    assert_eq!(bounds(src, "fact"), Some([i64::MIN, 1, 4097]));
    let out = ir(src);
    let fast = &out[out.find("func fact$fast(").unwrap()..];
    assert!(fast.contains(" = imul "), "{fast}");
    assert!(!fast.contains(" = isub "), "{fast}");
}

#[test]
fn recursion_that_nothing_bounds_has_one_version() {
    for body in [
        // Up, past the number it starts from, and by the data.
        "if (n > 100) { return 0; } return walk(n + 1);",
        "if (n == 0) { return 0; } return walk(n - 2);",
        "if (n < 1) { return 0; } return walk(\"abc\".size() - n);",
    ] {
        let src = format!("int walk(int n) {{ {body} }}\nprint(walk(4));");
        assert_eq!(bounds(&src, "walk"), None, "{body}");
    }
}
