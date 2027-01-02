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

/// Structs held side by side are like other elements: the address of an item
/// needs no check where the index is in range.
#[test]
fn an_item_of_a_flat_collection_is_proven_in_range() {
    let out = ir(include_str!("../../corpus/core/1740-proven-flat.m31"));
    assert!(out.contains("rt_flat_at_known_i("), "{out}");
    let left = checked(&out);
    assert!(left.is_empty(), "{left:#?}");
}

/// What the analysis takes for granted about the runtime. Everything it does
/// not name may change every length and every field, and may put anything in
/// what it is given. So a new function needs nothing here to be safe; before
/// one goes on a list, look at what it does to the object, to its parts and
/// in the program's own `cmp`, `hash`, `eq` and destructors.
#[test]
fn the_runtime_functions_the_analysis_trusts() {
    // These change no length and no field (src/middle/hoist.rs).
    let mut quiet = crate::middle::hoist::SAFE_CALLS.to_vec();
    quiet.sort_unstable();
    assert_eq!(
        quiet,
        [
            "rt_arena_hold",
            "rt_arena_unhold",
            "rt_bytes_data_addr",
            "rt_bytes_get",
            "rt_bytes_get_at",
            "rt_bytes_len",
            "rt_bytes_set",
            "rt_bytes_set_at",
            "rt_check_mutable",
            "rt_check_mutable_known_m",
            "rt_flat_at",
            "rt_flat_len",
            "rt_index_get",
            "rt_index_get_at",
            "rt_index_set",
            "rt_index_set_at",
            "rt_is_mutable",
            "rt_len",
            "rt_len_of",
            "rt_map_end",
            "rt_map_enter",
            "rt_map_key_at",
            "rt_map_leave",
            "rt_map_next",
            "rt_map_val_at",
            "rt_seq_data_addr",
            "rt_str_byte_at",
            "rt_str_byte_at_ptr",
            "rt_str_data_addr",
            "rt_str_word_at",
        ]
    );
    // These change their first argument and do not keep it. All that put an
    // `int` into it are the ones src/middle/world.rs, `gives`, looks for.
    let changes: Vec<&str> = (crate::middle::classes::KEEPS_FIRST.iter().copied())
        .filter(|f| crate::middle::keeps::changes_first(f) && !f.starts_with("rt_bytes_"))
        .collect();
    assert_eq!(
        changes,
        [
            "rt_array_put",
            "rt_flat_clear",
            "rt_flat_pop",
            "rt_flat_push",
            "rt_flat_put",
            "rt_flat_reserve",
            "rt_flat_reverse",
            "rt_flat_set",
            "rt_flat_sort",
            "rt_flat_truncate",
            "rt_index_set",
            "rt_list_clear",
            "rt_list_insert",
            "rt_list_pop",
            "rt_list_push",
            "rt_list_remove_at",
            "rt_list_room",
            "rt_map_clear",
            "rt_map_remove",
            "rt_map_set",
            "rt_put_text",
            "rt_put_word",
            "rt_seq_reverse",
            "rt_sort_float",
            "rt_sort_int",
            "rt_sort_obj",
            "rt_sort_str",
        ]
    );
}

/// `reverse` keeps the length, and nobody told the analysis: a function it
/// does not know takes everything back that was known before.
#[test]
fn an_unknown_function_changes_everything() {
    let program = |between: &str| {
        ir(&format!(
            "int pick(List<int> xs, int i) {{\n\
                 if (i >= 0 && i < xs.size()) {{ {between} return xs[i]; }}\n\
                 return 0;\n\
             }}\n\
             List<int> xs = [1, 2]; print(pick(xs, xs.size()));"
        ))
    };
    assert!(program("").contains("rt_index_get_known_i("));
    assert!(!program("xs.reverse();").contains("rt_index_get_known_i("));
}
