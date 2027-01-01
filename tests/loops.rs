//! The loop check (src/middle/type_loops.rs, docs/reference.md §7.5), one
//! program per case in tests/loops/: `<case>.loops` is what `-loops` prints,
//! `<case>.err` the error with the hidden switch on. A case without an
//! `.err` must compile with it, to the same C as without. Every case must
//! compile without it: the error is not on yet.
//!
//! `M31_BLESS=1 cargo test --test loops` writes the expected files.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn m31c(args: &[&str], refuse: bool) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_m31c"));
    c.current_dir(env!("CARGO_MANIFEST_DIR")).args(args);
    match refuse {
        true => c.env("M31C_LOOPS", "error"),
        false => c.env_remove("M31C_LOOPS"),
    };
    c.output().expect("run m31c")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// What the compiler said, without its warnings: one line each, and about
/// something else here.
fn errors(stderr: &[u8]) -> String {
    text(stderr)
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("warning: "))
        .collect()
}

/// Compare with `path`, where an empty text means there is no such file.
fn expect(path: &Path, got: &str, wrong: &mut Vec<String>) {
    if std::env::var_os("M31_BLESS").is_some() {
        match got {
            "" => drop(std::fs::remove_file(path)),
            _ => std::fs::write(path, got).unwrap(),
        }
    }
    let want = std::fs::read_to_string(path).unwrap_or_default();
    if want != got {
        wrong.push(format!(
            "{}\n--- want\n{want}--- got\n{got}",
            path.display()
        ));
    }
}

#[test]
fn every_case() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/loops");
    let mut cases: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter_map(|p| match p.is_dir() {
            true => Some(p.join("main.m31")),
            false => p.extension().is_some_and(|e| e == "m31").then_some(p),
        })
        .collect();
    cases.sort();
    assert!(cases.len() >= 30, "{} cases", cases.len());
    let mut wrong = Vec::new();
    for case in &cases {
        let shown = case.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap();
        let src = shown.to_str().unwrap();
        let plain = m31c(&["-emit-c", src], false);
        assert!(plain.status.success(), "{src}: {}", text(&plain.stderr));
        let report = m31c(&["-loops", src], false);
        assert!(report.status.success(), "{src}: {}", text(&report.stderr));
        expect(
            &case.with_extension("loops"),
            &text(&report.stdout),
            &mut wrong,
        );
        let strict = m31c(&["-emit-c", src], true);
        expect(
            &case.with_extension("err"),
            &errors(&strict.stderr),
            &mut wrong,
        );
        let found = !text(&report.stdout).starts_with("0 loop groups");
        assert_eq!(
            strict.status.success(),
            !found,
            "{src}: report and error disagree"
        );
        if !found {
            assert!(
                strict.stdout == plain.stdout,
                "{src}: the check changed the C"
            );
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn links_lists_every_link_of_a_group() {
    let o = m31c(&["-loops", "tests/loops/interface.m31", "--links"], false);
    let t = text(&o.stdout);
    for want in [
        "    Editor.front -> Option<FrontEnd>  (interface.m31:6)\n",
        "    FrontEnd = App  (interface.m31:18)\n",
        "    App.editor -> Editor  (interface.m31:10)\n",
    ] {
        assert!(t.contains(want), "{t}");
    }
}
