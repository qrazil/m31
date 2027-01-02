//! The command line of `m31c` itself: Oro's grammar (docs/cli-conventions.md),
//! every command and option, the refusals, the exit codes, and the pre-0.6
//! spellings that still work for one release. These run the built binary, so
//! they see exactly what a user sees (stdout, stderr, status).

use std::path::PathBuf;
use std::process::{Command, Output};

fn m31c(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_m31c"))
        .args(args)
        .output()
        .expect("run m31c")
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("exit status")
}

/// A scratch directory under the build's own, unique per test.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const HELLO: &str = "print(\"hi\");\n";

fn hello(dir: &str) -> String {
    let d = scratch(dir);
    let src = d.join("hello.m31");
    std::fs::write(&src, HELLO).unwrap();
    src.to_str().unwrap().to_string()
}

#[test]
fn help_is_generated_and_is_only_spelled_one_way() {
    let o = m31c(&["--help"]);
    assert_eq!(code(&o), 0);
    let text = out(&o);
    assert!(text.starts_with("usage: m31c -<command> [...]\n\nthe m31 compiler\n\ncommands:\n"));
    for want in [
        "-emit-c  ",
        "-emit-ir  ",
        "-loops  ",
        "-fmt  ",
        "-lint  ",
        "-doc  ",
        "-init  ",
        "--help  ",
        "--version  ",
        "--completions SHELL  print a shell completion script (bash, zsh or fish) and exit",
        "Commands share a line and run in the order typed",
    ] {
        assert!(
            text.lines().any(|l| l.trim_start().starts_with(want)),
            "help lacks {want:?}:\n{text}"
        );
    }
    assert_eq!(err(&o), "");
    // `-h`, `-help`, `help` and `--h` are each refused with a pointer to --help
    for (arg, message) in [
        ("-h", "'-h' would be a command here, and there is none called 'h' -- help is an option, so write '--help'"),
        ("-help", "'-help' would be a command here, and there is none called 'help' -- help is an option, so write '--help'"),
    ] {
        let o = m31c(&[arg]);
        assert_eq!(code(&o), 2);
        assert!(err(&o).starts_with(&format!("m31c: {message}\n")), "{}", err(&o));
    }
    let o = m31c(&["-fmt", "--help"]);
    assert_eq!(code(&o), 0);
    assert!(out(&o).starts_with("usage: m31c -fmt [options] <path> [<more>...]\n"));
    assert!(out(&o).contains("--c, --check"));
    assert!(out(&o).contains("--r, --recursive"));
}

#[test]
fn version_is_an_option() {
    let o = m31c(&["--version"]);
    assert_eq!(code(&o), 0);
    assert_eq!(out(&o), format!("m31c {}\n", env!("CARGO_PKG_VERSION")));
    // like --help it wins before validation
    let o = m31c(&["-emit-c", "--version"]);
    assert_eq!(code(&o), 0);
    let o = m31c(&["-V"]);
    assert_eq!(code(&o), 2);
}

#[test]
fn usage_errors_exit_2_on_stderr_with_the_usage_line() {
    let o = m31c(&[]);
    assert_eq!(code(&o), 2);
    assert_eq!(out(&o), "");
    assert_eq!(
        err(&o),
        "m31c: m31c needs a command -- one of -emit-c, -emit-ir, -loops, -fmt, -lint, -doc, -init, -heapwatch\n\
         usage: m31c -<command> [...]\n\
         try 'm31c --help' for more information\n"
    );
    let cases: [(&[&str], &str); 8] = [
        (
            &["-emit-cc", "x"],
            "unknown command '-emit-cc' -- did you mean '-emit-c'?",
        ),
        (
            &["-emitc"],
            "unknown command '-emitc' -- did you mean '-emit-c'?",
        ),
        (&["--"], "'--' has no meaning here"),
        (&["-emit-c"], "missing <source>"),
        (
            &["-emit-c", "a.m31", "b.m31"],
            "unexpected argument 'b.m31'",
        ),
        (
            &["-emit-c", "a.m31", "--out"],
            "'--out' needs a value and is the last argument",
        ),
        (
            &["-emit-c", "a.m31", "--ou", "x"],
            "unknown option '--ou' -- did you mean '--out'?",
        ),
        (
            &["emit-c", "a.m31"],
            "'emit-c' is a command, so it is written with a dash: '-emit-c'",
        ),
    ];
    for (args, want) in cases {
        let o = m31c(args);
        assert_eq!(code(&o), 2, "{args:?}");
        assert!(err(&o).contains(want), "{args:?}: {}", err(&o));
    }
    let o = m31c(&["-fmt", "x", "--qc"]);
    assert_eq!(code(&o), 2);
    assert!(
        err(&o).contains("short options do not cluster -- write '--q --c'")
            || err(&o).contains("unknown option '--qc'")
    );
    let o = m31c(&["-fmt", "x", "--check=yes"]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("'--check' is a flag and takes no value -- you wrote '--check=yes'"));
    let o = m31c(&["-fmt", "x", "--check", "--check"]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("'--check' was given more than once"));
}

#[test]
fn out_has_a_long_and_an_equals_and_a_short_form() {
    let src = hello("out");
    let dir = PathBuf::from(&src).parent().unwrap().to_path_buf();
    let mut texts = Vec::new();
    for (name, spelling) in [
        (
            "long.c",
            vec![
                "--out".to_string(),
                dir.join("long.c").to_str().unwrap().to_string(),
            ],
        ),
        (
            "equals.c",
            vec![format!("--out={}", dir.join("equals.c").display())],
        ),
        (
            "short.c",
            vec![
                "--o".to_string(),
                dir.join("short.c").to_str().unwrap().to_string(),
            ],
        ),
    ] {
        let mut args = vec!["-emit-c".to_string(), src.clone()];
        args.extend(spelling);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let o = m31c(&args);
        assert_eq!(code(&o), 0, "{name}: {}", err(&o));
        assert_eq!(err(&o), "", "no warning for the new spellings");
        texts.push(std::fs::read_to_string(dir.join(name)).unwrap());
    }
    assert!(texts.iter().all(|t| t == &texts[0] && !t.is_empty()));
    // without --out the C goes to standard output; options may come before the operand
    let o = m31c(&["-emit-c", &src]);
    assert_eq!(out(&o), texts[0]);
    let o = m31c(&["-emit-ir", &src]);
    assert_eq!(code(&o), 0);
    assert!(!out(&o).is_empty());
}

#[test]
fn runtime_failures_exit_1() {
    let o = m31c(&["-emit-c", "/definitely/not/here.m31"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).starts_with("cannot read /definitely/not/here.m31"));
}

#[test]
fn several_commands_run_in_order_and_the_line_is_validated_first() {
    let d = scratch("several");
    let good = d.join("good.m31");
    let bad = d.join("bad.m31");
    std::fs::write(&good, HELLO).unwrap();
    std::fs::write(&bad, "print(  \"hi\"  );\n").unwrap();
    let (g, b) = (good.to_str().unwrap(), bad.to_str().unwrap());
    // two commands, one line: the first passes, the second fails
    let o = m31c(&["-fmt", "--check", g, "-fmt", "--check", b]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("not formatted"));
    // a typo in the second command stops the first from running at all
    let o = m31c(&["-fmt", b, "-lnt", g]);
    assert_eq!(code(&o), 2);
    assert_eq!(
        std::fs::read_to_string(&bad).unwrap(),
        "print(  \"hi\"  );\n"
    );
    // and they really do run in order: format, then check
    let o = m31c(&["-fmt", b, "-fmt", "--check", b]);
    assert_eq!(code(&o), 0, "{}", err(&o));
}

#[test]
fn fmt_options() {
    let d = scratch("fmt");
    let good = d.join("good.m31");
    let bad = d.join("bad.m31");
    std::fs::write(&good, HELLO).unwrap();
    std::fs::write(&bad, "print(  \"hi\"  );\n").unwrap();
    let (g, b, dir) = (
        good.to_str().unwrap(),
        bad.to_str().unwrap(),
        d.to_str().unwrap(),
    );
    for flag in ["--check", "--c"] {
        assert_eq!(code(&m31c(&["-fmt", flag, g])), 0, "{flag}");
        let o = m31c(&["-fmt", flag, b]);
        assert_eq!(code(&o), 1, "{flag}");
        assert!(err(&o).contains("not formatted"));
    }
    for flag in ["--recursive", "--r"] {
        assert_eq!(code(&m31c(&["-fmt", "--check", flag, dir])), 1, "{flag}");
    }
    assert_eq!(code(&m31c(&["-fmt", "--recursive", dir])), 0);
    assert_eq!(code(&m31c(&["-fmt", "--check", "--recursive", dir])), 0);
    let o = m31c(&["-fmt"]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("missing <path>"));
}

#[test]
fn lint_options() {
    let d = scratch("lint");
    let src = d.join("sample.m31");
    std::fs::write(&src, "int idx = 3;\nprint(idx);\n").unwrap();
    let path = src.to_str().unwrap();
    let o = m31c(&["-lint", path]);
    assert_eq!(code(&o), 1);
    assert!(out(&o).contains("idx"));
    // the allow list is greedy: the paths come first
    for args in [
        vec!["-lint", path, "--allow", "idx"],
        vec!["-lint", path, "--allow", "other", "idx"],
        vec!["-lint", path, "--allow=idx"],
        vec!["-lint", path, "--allow", "other,idx"],
    ] {
        let o = m31c(&args);
        assert_eq!(code(&o), 0, "{args:?}: {}", out(&o));
    }
    let o = m31c(&["-lint", path, "--allow", "idx", "--allow", "x"]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains(
        "'--allow' was given more than once -- it already takes every value up to the next dash"
    ));
    let o = m31c(&["-lint", path, "--allow"]);
    assert_eq!(code(&o), 2);
    let o = m31c(&["-lint", path, "--summary"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("most common"));
    let o = m31c(&["-lint"]);
    assert_eq!(code(&o), 2);
}

#[test]
fn lint_fix_rewrites_comment_runs_and_is_idempotent() {
    let d = scratch("lintfix");
    let src = d.join("sample.m31");
    let before = "// one\n// two\nint answer = 3;\n\n/// doc a\n/// doc b\npub int twice(int value) {\n    return value * 2;\n}\n";
    std::fs::write(&src, before).unwrap();
    let path = src.to_str().unwrap();
    let o = m31c(&["-lint", path]);
    assert_eq!(code(&o), 1);
    assert!(out(&o).contains(
        "a comment longer than one line must be a block comment: 2 consecutive `//` lines"
    ));
    assert!(out(&o).contains("(try `/** ... */`)"), "{}", out(&o));
    let o = m31c(&["-lint", path, "--fix"]);
    assert_eq!(code(&o), 0, "{}", out(&o));
    let after = std::fs::read_to_string(&src).unwrap();
    assert_eq!(
        after,
        "/* one\n * two */\nint answer = 3;\n\n/** doc a\n * doc b */\npub int twice(int value) {\n    return value * 2;\n}\n"
    );
    assert_eq!(after.lines().count(), before.lines().count());
    assert_eq!(code(&m31c(&["-fmt", "--check", path])), 0);
    assert_eq!(code(&m31c(&["-lint", path, "--fix"])), 0);
    assert_eq!(std::fs::read_to_string(&src).unwrap(), after);
}

#[test]
fn doc_prints_public_items_with_their_docstrings() {
    let d = scratch("doc");
    let src = d.join("shapes.m31");
    std::fs::write(
        &src,
        "/// A point.\npub type Point {\n    /** Across. */\n    pub int across;\n    int hidden;\n}\n\n/// Hidden.\nint secret() {\n    return 1;\n}\n\n/// Sum.\npub int total(int left, int right) {\n    return left + right;\n}\n",
    )
    .unwrap();
    let o = m31c(&["-doc", src.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        out(&o),
        "# Module `shapes`\n\n## type `Point`\n\n```m31\npub type Point\n```\n\nA point.\n\n- field `int across`: Across.\n\n## function `total`\n\n```m31\npub int total(int left, int right)\n```\n\nSum.\n"
    );
    // a doc comment on nothing is an error, and -doc says so
    std::fs::write(&src, "int one = 1;\n/// nothing\n").unwrap();
    let o = m31c(&["-doc", src.to_str().unwrap()]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("doc comment is not attached to a declaration"));
}

#[test]
fn init_options() {
    let d = scratch("init");
    let long = d.join("long");
    let short = d.join("short");
    let o = m31c(&[
        "-init",
        long.to_str().unwrap(),
        "--lib",
        "--name",
        "my-lib",
        "--prefix",
        "ML",
    ]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = m31c(&[
        "-init",
        short.to_str().unwrap(),
        "--l",
        "--n",
        "my-lib",
        "--p",
        "ML",
    ]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        std::fs::read_to_string(long.join("deps")).unwrap(),
        std::fs::read_to_string(short.join("deps")).unwrap()
    );
    let dev = std::process::Command::new(long.join("dev")).output();
    assert!(out(&dev.unwrap()).contains("  build "));
    let o = m31c(&["-init", long.to_str().unwrap(), "--lib", "--name", "my-lib"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("\n  dev\n  TOOLS.md\n"), "{}", err(&o));
    let o = m31c(&["-init", "a", "b"]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("unexpected argument 'b'"));
}

/// Hints are printed and counted apart; only findings fail.
#[test]
fn lint_hints_do_not_fail() {
    let d = scratch("linthints");
    std::fs::create_dir_all(d.join("utils")).unwrap();
    let long = d.join("utils").join("A_common.m31");
    std::fs::write(&long, "\n".repeat(1001)).unwrap();
    let o = m31c(&["-lint", d.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o).matches(": hint: ").count(), 3, "{}", out(&o));
    assert!(err(&o).contains("3 hint(s), not in the exit code: 1 about size, 2 about names"));
    assert!(
        err(&o).contains("\n0 finding(s) in 1 file(s)"),
        "{}",
        err(&o)
    );
    std::fs::write(&long, "int idx = 3;\nprint(idx);\n").unwrap();
    let o = m31c(&["-lint", d.to_str().unwrap()]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("2 hint(s)") && err(&o).contains("\n1 finding(s)"));
}

#[test]
fn completions_come_from_the_option_tables() {
    let o = m31c(&["--completions", "bash"]);
    assert_eq!(code(&o), 0);
    let script = out(&o);
    assert!(script.contains("complete -o filenames -F _m31c_complete m31c"));
    assert!(script
        .contains("-emit-c -emit-ir -loops -fmt -lint -doc -init -heapwatch --help --version"));
    assert!(
        script.contains("fmt) COMPREPLY=($(compgen -W \"--check --c --recursive --r --fix --help")
    );
    assert_eq!(code(&m31c(&["--completions=fish"])), 0);
    let o = m31c(&["--completions", "zsh"]);
    assert!(out(&o).starts_with("#compdef m31c\n"));
    let o = m31c(&["--completions", "csh"]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("'--completions' needs bash, zsh or fish, and got 'csh'"));
}

// --- the pre-0.6 spellings: they work for one release, and say so ---------------

#[test]
fn the_old_spellings_still_work_and_warn() {
    let src = hello("old");
    let dir = PathBuf::from(&src).parent().unwrap().to_path_buf();
    let target = dir.join("old.c");
    let o = m31c(&["--emit-c", &src, "-o", target.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let new = dir.join("new.c");
    assert_eq!(
        code(&m31c(&["-emit-c", &src, "--out", new.to_str().unwrap()])),
        0
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        std::fs::read_to_string(&new).unwrap()
    );
    let e = err(&o);
    assert!(
        e.contains("m31c: warning: '--emit-c' is deprecated, use '-emit-c'\n"),
        "{e}"
    );
    assert!(
        e.contains("m31c: warning: '-o' is deprecated, use '--out'\n"),
        "{e}"
    );
    // fmt / lint / init as the first word, and -r
    let d = scratch("old-fmt");
    std::fs::write(d.join("x.m31"), "print(  \"hi\"  );\n").unwrap();
    let o = m31c(&["fmt", "--check", "-r", d.to_str().unwrap()]);
    assert_eq!(code(&o), 1);
    let e = err(&o);
    assert!(e.contains("'fmt' is deprecated, use '-fmt'"), "{e}");
    assert!(e.contains("'-r' is deprecated, use '--recursive'"), "{e}");
    assert!(e.contains("not formatted"), "{e}");
    let o = m31c(&["lint", "/nonexistent"]);
    assert!(err(&o).contains("'lint' is deprecated, use '-lint'"));
    // a file that happens to be called fmt, elsewhere on the line, stays data
    let o = m31c(&["-emit-c", "fmt"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("cannot read fmt"));
    assert!(!err(&o).contains("deprecated"));
}

#[test]
fn the_program_at_the_nesting_limit_compiles_on_a_small_main_stack() {
    // The compiler works on a thread with its own large stack, so the
    // nesting limit's diagnostic -- not a stack overflow with no message --
    // is what a deep program meets, whatever the OS gives the main thread
    // (macOS arm64 frames overflowed 8 MB at the limit in 0.14.0).
    let prog = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/corpus/core/055-nesting-at-limit.m31"
    );
    for kb in ["8192", "512"] {
        let o = Command::new("sh")
            .arg("-c")
            .arg(format!(
                "ulimit -s {kb} && exec \"$0\" -emit-c \"$1\" --out /dev/null"
            ))
            .arg(env!("CARGO_BIN_EXE_m31c"))
            .arg(prog)
            .output()
            .expect("run sh");
        assert_eq!(code(&o), 0, "stack {kb} KB: {}", err(&o));
    }
}

#[test]
fn verbose_lists_the_locks_in_loops() {
    let dir = scratch("verbose");
    let src = dir.join("a.m31");
    let program = "type B { int n; }\n\
        void add(const B from, B to) { to.n = to.n + from.n; }\n\
        void go(B a, B b) {\n\
            add(a, b);\n\
            for (int i in 0 .. 3) {\n\
                add(a, b);\n\
            }\n\
        }\n\
        go(B(1), B(2));\n";
    std::fs::write(&src, program).unwrap();
    let out = dir.join("a.c");
    let run = |more: &[&str]| {
        let (src, out) = (src.to_str().unwrap(), out.to_str().unwrap());
        let mut args = vec!["-emit-c", src, "--out", out];
        args.extend(more);
        err(&m31c(&args))
    };
    assert_eq!(run(&[]), "");
    assert_eq!(
        run(&["--verbose"]),
        "a.m31:6: `add` is called in a loop, and for each call it locks `from`: \
         another argument could be a second name for a part of that; pass only \
         the part it needs, or put a `const` block around the loop\n"
    );
}

/// Each kind of check, where it is, why it is there and what to do. One that
/// is proven, or not in a loop, is not listed.
#[test]
fn verbose_lists_the_checks_in_loops() {
    let dir = scratch("verbose_checks");
    let src = dir.join("a.m31");
    let program = "type B { int n; }\n\
        void go(List<int> xs, bytes out, int from, int by) {\n\
            for (int i in 0 .. xs.size()) {\n\
                int x = xs[i];\n\
                int y = xs[from];\n\
                int z = xs[x & 7];\n\
                out[i & 3] = x;\n\
                int q = y / by;\n\
                int s = z << by;\n\
                int p = x * y;\n\
            }\n\
            int last = xs[from];\n\
        }\n\
        void touch(List<B> all, B b) {\n\
            const all {\n\
                for (int i in 0 .. 3) {\n\
                    b.n = i;\n\
                    print(i);\n\
                }\n\
            }\n\
        }\n\
        List<int> one = [1];\n\
        int given = one.size();\n\
        go([given, 2], [0; 4], given - 2, given);\n\
        go([given, 2], [0; 4], given - given * 99, given * 70);\n\
        B b = B(1);\n\
        touch([b], b);\n";
    std::fs::write(&src, program).unwrap();
    let out = dir.join("a.c");
    let (src, out) = (src.to_str().unwrap(), out.to_str().unwrap());
    let said = err(&m31c(&["-emit-c", src, "--out", out, "--verbose"]));
    let short: Vec<String> = said
        .lines()
        .map(|l| l.split(" in a loop").next().unwrap().to_string())
        .collect();
    assert_eq!(
        short,
        [
            "a.m31:5: the index is checked",
            "a.m31:6: the index is checked",
            "a.m31:7: the index is checked",
            "a.m31:7: the value is checked to be a byte",
            "a.m31:8: the divisor of `/` is checked",
            "a.m31:9: the count of `<<` is checked",
            "a.m31:10: `*` is checked for overflow",
            "a.m31:17: the object is tested for a `const` lock",
        ],
        "{said}"
    );
    assert!(said.contains("it could be negative; test that it is `>= 0`"));
    assert!(said.contains("compare it with `.size()` of the same collection"));
}

const FIX_MAIN: &str = "import shapes.area;\n\
    \n\
    interface Sink {\n    \
        void take(List<int> xs);\n\
    }\n\
    \n\
    int total(List<int> xs, int from) {\n    \
        int t = from;\n    \
        for (int x in xs) {\n        \
            t = t + x;\n    \
        }\n    \
        return t;\n\
    }\n\
    \n\
    void grow(List<int> xs) {\n    \
        xs.push(total(xs, 0));\n\
    }\n\
    \n\
    void give(Sink s, List<int> xs) {\n    \
        s.take(xs);\n\
    }\n\
    \n\
    int reset(List<int> xs) {\n    \
        xs = [];\n    \
        return xs.size();\n\
    }\n\
    \n\
    Sink s = (List<int> xs) => print(xs.size());\n\
    List<int> xs = [1, 2];\n\
    grow(xs);\n\
    give(s, xs);\n\
    print(reset(xs) + total(xs, 1) + area.of(area.Box(2, 3)));\n";

const FIX_AREA: &str = "pub type Box {\n    \
        pub int w;\n    \
        pub int h;\n\
    }\n\
    \n\
    pub int of(Box b) {\n    \
        return b.w * b.h;\n\
    }\n\
    \n\
    pub void widen(Box b) {\n    \
        b.w = b.w + of(b);\n\
    }\n";

/// `total` and `of` only read. `grow` and `widen` change, `reset` assigns
/// the name, and `give` hands on to an interface that promises nothing.
#[test]
fn fix_writes_const_where_nothing_changes() {
    let dir = scratch("fix");
    std::fs::create_dir(dir.join("shapes")).unwrap();
    let (main, area) = (dir.join("main.m31"), dir.join("shapes/area.m31"));
    std::fs::write(&main, FIX_MAIN).unwrap();
    std::fs::write(&area, FIX_AREA).unwrap();
    let root = dir.to_str().unwrap();

    let o = m31c(&["-fmt", "--fix", "--check", "--recursive", root]);
    assert_eq!(code(&o), 1);
    let told = err(&o);
    assert_eq!(told.lines().count(), 2, "{told}");
    assert!(
        told.contains("main.m31:7:11: the function never changes `xs`")
            && told.contains("area.m31:6:12: the function never changes `b`"),
        "{told}"
    );
    assert_eq!(std::fs::read_to_string(&main).unwrap(), FIX_MAIN);

    // The linter says the same, and the compiler nothing.
    let o = m31c(&["-lint", root]);
    assert_eq!(code(&o), 1);
    let told = out(&o);
    assert!(
        told.contains("main.m31:7:11: the function never changes `xs`")
            && told.contains("area.m31:6:12: the function never changes `b`"),
        "{told}"
    );
    let built = dir.join("main.c");
    let o = m31c(&[
        "-emit-c",
        main.to_str().unwrap(),
        "--out",
        built.to_str().unwrap(),
    ]);
    assert_eq!(code(&o), 0, "{}", err(&o));

    let o = m31c(&["-fmt", "--fix", "--recursive", root]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let fixed = FIX_MAIN.replace("int total(List", "int total(const List");
    assert_eq!(std::fs::read_to_string(&main).unwrap(), fixed);
    let fixed = FIX_AREA.replace("int of(Box", "int of(const Box");
    assert_eq!(std::fs::read_to_string(&area).unwrap(), fixed);
    let o = m31c(&["-fmt", "--fix", "--check", "--recursive", root]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let told = out(&m31c(&["-lint", root]));
    assert!(!told.contains("const"), "{told}");
}

/// A library whose own program could say `const`, and whose test passes a
/// second name for the same page. The linter says so in neither, and still
/// reports names in a file that does not compile.
#[test]
fn lint_asks_every_program_that_has_the_file() {
    let dir = scratch("lint-const");
    let lib = "pub type Page {\n    pub int number;\n}\n\n\
               pub type Editor {\n    pub Page page;\n}\n\n\
               pub void draw(Editor editor, Page page) {\n    \
                   editor.page.number = page.number + 1;\n}\n\n\
               pub int twice(Page page) {\n    return page.number * 2;\n}\n";
    std::fs::write(dir.join("deps"), "name editor\nversion 0.1.0\n").unwrap();
    std::fs::write(dir.join("ED_draw.m31"), lib).unwrap();
    let main = "import ED_draw;\n\nED_draw.Page page = ED_draw.Page(1);\n\
                ED_draw.draw(ED_draw.Editor(ED_draw.Page(2)), ED_draw.Page(3));\n\
                print(ED_draw.twice(page));\n";
    std::fs::write(dir.join("main.m31"), main).unwrap();
    let root = dir.to_str().unwrap();
    let told = out(&m31c(&["-lint", root]));
    assert!(told.contains("changes `page`"), "{told}");
    assert_eq!(told.lines().count(), 2, "{told}");

    std::fs::create_dir(dir.join("tests")).unwrap();
    let test = "import ED_draw;\n\n\
                ED_draw.Editor editor = ED_draw.Editor(ED_draw.Page(2));\n\
                ED_draw.draw(editor, editor.page);\n";
    std::fs::write(dir.join("tests/t_draw.m31"), test).unwrap();
    let told = out(&m31c(&["-lint", root]));
    assert!(told.contains("ED_draw.m31:13:15: "), "{told}");
    assert_eq!(told.lines().count(), 1, "{told}");

    std::fs::write(
        dir.join("tests/t_wrong.m31"),
        "import ABSENT_one;\nint ab = 1;\n",
    )
    .unwrap();
    let o = m31c(&["-lint", root]);
    assert_eq!(out(&o).lines().count(), 2, "{}", out(&o));
    assert!(
        err(&o).contains("not looked for a missing `const` in 1 file(s)"),
        "{}",
        err(&o)
    );
}

/// A method that `Outer` has through the `Inner` in it is written once, in
/// the other file, and that is where the `const` goes. It used to go to the
/// same line and column of the file with `Outer` in it, here into `Error`.
#[test]
fn fix_writes_const_once_for_a_promoted_method() {
    let dir = scratch("fix-promoted");
    let inner = "pub type Inner {\n    \
            pub int n;\n\
        }\n\
        \n\
        pub type Error {\n    \
            pub str text;\n\
        }\n\
        \n\
        pub int Inner.size(List<int> sizes, List<int> more) {\n    \
            return n + sizes.size() + more.size();\n\
        }\n\
        \n\
        pub void Inner.add(int by) {\n    \
            n = n + by;\n\
        }\n";
    let main = "import inner;\n\
        \n\
        type Outer {\n    \
            inner.Inner;\n\
        }\n\
        \n\
        void show(Result<int, inner.Error> got) {\n    \
            match (got) {\n        \
                case Ok(int n): {\n            \
                    print(n);\n        \
                }\n        \
                case Err(inner.Error error): {\n            \
                    print(error.text);\n        \
                }\n    \
            }\n\
        }\n\
        \n\
        Outer outer = Outer(inner.Inner(1));\n\
        outer.add(1);\n\
        show(Result<int, inner.Error>.Ok(outer.size([1], [2])));\n";
    std::fs::write(dir.join("inner.m31"), inner).unwrap();
    std::fs::write(dir.join("main.m31"), main).unwrap();
    let root = dir.to_str().unwrap();
    assert_eq!(code(&m31c(&["-fmt", "--recursive", root])), 0);
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let (inner, main) = (read("inner.m31"), read("main.m31"));

    let o = m31c(&["-fmt", "--fix", "--check", "--recursive", root]);
    let told = err(&o);
    assert!(
        told.contains("`Inner.size` never changes the object"),
        "{told}"
    );
    let o = m31c(&["-fmt", "--fix", "--recursive", root]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let fixed = inner.replace(
        "int Inner.size(List<int> sizes, List<int> more)",
        "const int Inner.size(const List<int> sizes, const List<int> more)",
    );
    assert_eq!(read("inner.m31"), fixed);
    let got = "Result<int, inner.Error> got";
    assert_eq!(read("main.m31"), main.replace(got, &format!("const {got}")));
    let o = m31c(&["-fmt", "--fix", "--check", "--recursive", root]);
    assert_eq!(code(&o), 0, "{}", err(&o));
}

/// The standard library, in a copy: the fixed files compile, which the
/// second run shows, and it changes nothing more.
#[test]
fn fix_reaches_a_fixed_point_on_the_library() {
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let from = e.unwrap().path();
            let to = to.join(from.file_name().unwrap());
            if from.is_dir() {
                copy(&from, &to);
            } else {
                std::fs::copy(&from, &to).unwrap();
            }
        }
    }
    let dir = scratch("fix-lib").join("lib");
    copy(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("lib"), &dir);
    let root = dir.to_str().unwrap();
    let o = m31c(&["-fmt", "--fix", "--recursive", root]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let text = std::fs::read_to_string(dir.join("args.m31")).unwrap();
    assert!(text.contains("(const "), "something was there to fix");
    let o = m31c(&["-fmt", "--fix", "--check", "--recursive", root]);
    assert_eq!(code(&o), 0, "{}", err(&o));
}
