//! Pieces of a `List` and of `bytes` (docs/reference.md §3.9b): what the
//! compiler refuses, and that it believes nothing of a piece that only its
//! source has. What the runtime does is corpus 1800 to 1815.

use super::{err, ir};

fn refused(src: &str) {
    let e = err(src);
    assert!(e.contains("clone("), "{e}");
    assert!(e.contains("piece"), "{e}");
}

#[test]
fn a_change_of_what_is_certainly_a_piece_is_refused() {
    let xs = "List<int> xs = [1, 2]; List<int> s = xs.slice(0, 1);";
    for change in ["s.push(1);", "s[0] = 1;", "s.sort();", "s.pop();"] {
        refused(&format!("{xs} {change}"));
    }
    let b = "bytes b = [1, 2];";
    refused(&format!("{b} b.trim().push(1);"));
    refused(&format!(
        "{b} bytes p = b.substr(0, 1); while (p.size() > 0) {{ p.drop_front(1); }}"
    ));
}

#[test]
fn a_clone_and_what_may_be_no_piece_is_not_refused() {
    let xs = "List<int> xs = [1, 2];";
    ir(&format!(
        "{xs} List<int> s = clone(xs.slice(0, 1)); s.push(1);"
    ));
    ir(&format!(
        "{xs} List<int> s = xs; if (xs.size() > 2) {{ s = xs.slice(0, 1); }} s.push(1);"
    ));
    ir("Array<int> a = [1, 2]; Array<int> s = a.slice(0, 1); s[0] = 3;");
}

/// A store asks whether the object is a piece, wherever one can get to.
#[test]
fn a_store_keeps_its_test_where_a_piece_may_come() {
    let set = "void set(List<int> xs) { for (int i in 0 .. xs.size()) { xs[i] = 1; } }";
    let plain = ir(&format!("{set} List<int> xs = [1, 2]; set(xs);"));
    let piece = ir(&format!(
        "{set} List<int> xs = [1, 2]; set(xs.slice(0, 1));"
    ));
    let tests = |out: &str| out.matches("_known_im(").count();
    assert!(tests(&plain) > 0, "{plain}");
    assert_eq!(tests(&piece), 0, "{piece}");
}
