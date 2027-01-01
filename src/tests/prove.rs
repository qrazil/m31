//! The checks src/middle/prove.rs removes. That a check stays where its fact
//! does not hold is for corpus/traps 1720 and on to show.

use super::ir;

/// The lines of the IR that still check something at run time.
fn checked(out: &str) -> Vec<&str> {
    let op = |l: &str| {
        ["iadd", "isub", "imul", "idiv", "irem", "ishl", "ishr"]
            .iter()
            .any(|op| l.contains(&format!(" = {op} ")))
    };
    let access = |l: &str| {
        let to = l.split("call ").nth(1).unwrap_or("");
        [
            "rt_index_",
            "rt_bytes_get",
            "rt_bytes_set",
            "rt_str_byte_at",
        ]
        .iter()
        .any(|n| to.starts_with(n))
            && !to.contains("_known_")
    };
    out.lines().filter(|l| op(l) || access(l)).collect()
}

#[test]
fn what_a_function_shows_by_itself_is_not_checked() {
    let out = ir(include_str!("../../corpus/core/1720-proven-checks.m31"));
    // The two that count, which nothing bounds.
    let left = checked(&out);
    assert_eq!(left.len(), 2, "{left:#?}");
    assert!(left.iter().all(|l| l.contains("iadd")), "{left:#?}");
}

/// With what the callers give: both files are programs that run through.
#[test]
fn what_all_callers_show_together_is_not_checked() {
    let out = ir(include_str!(
        "../../corpus/core/1730-proven-across-calls.m31"
    ));
    let left = checked(&out);
    assert!(left.is_empty(), "{left:#?}");
}

/// Every access of the parity workload `spectral` is proven.
#[test]
fn the_inner_loop_of_spectral_has_no_check() {
    let src = include_str!("../../bench/parity/workloads/spectral/main.m31");
    // One source alone imports nothing.
    let out = ir(&src.replace("import math;", "").replace(
        "math.sqrt(norm_uv / norm_v).to_fixed(9)",
        "norm_uv > norm_v",
    ));
    let own = &out[out.find("func entry(").unwrap()..];
    let left: Vec<&str> = (checked(own).into_iter())
        .filter(|l| l.contains("call "))
        .collect();
    assert!(left.is_empty(), "{left:#?}");
}

/// A lock counts for what runs while it is held, and for nothing else.
#[test]
fn a_store_is_tested_for_a_lock_only_while_there_can_be_one() {
    let out = ir("type B { int n; }\n\
        void before(B b) { b.n = 1; }\n\
        void within(B b) { b.n = 2; }\n\
        void hold(List<B> all, B b) { const all { within(b); } }\n\
        B b = B(0); before(b); hold([b], b);");
    let func = |name: &str| {
        let rest = &out[out.find(&format!("func {name}(")).unwrap()..];
        &rest[..rest[1..].find("\nfunc ").unwrap_or(rest.len() - 1)]
    };
    assert!(!func("before").contains("rt_check_mutable"), "{out}");
    assert!(func("within").contains("call rt_check_mutable("), "{out}");
}
