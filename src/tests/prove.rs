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
