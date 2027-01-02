//! m31c -- the compiler driver.
//!
//! Usage (the grammar is Oro's `args`, docs/cli-conventions.md; `m31c --help`
//! is generated from the tables below):
//!     m31c -emit-c  <source> [--out <out.c>] [--v]
//!     m31c -emit-ir <source> [--out <out.ir>]
//!     m31c -loops <source> [--links]
//!     m31c -fmt [--check] [--recursive] [--fix] <file|dir>...
//!     m31c -lint <file|dir>... [--allow NAME...] [--strict] [--summary] [--fix]
//!     m31c -doc <file|dir>...
//!     m31c -init [--lib] [--name N] [--prefix P] [dir]
//!     m31c -heapwatch <ledger|pid> [--all] [--trace T...] [--untrace T...] [--depth N] [--paths]
//!
//! Commands may share a line and run in the order typed. The pre-0.6 spellings
//! (`--emit-c`, `fmt`, `-o`, `-r`, ...) still work for one release: each prints
//! one deprecation line on stderr.
//!
//! One error, one line, on stderr, exit 1. The corpus compares diagnostics
//! byte-for-byte, so this is observable surface (src/front/diag.rs).

mod back;
mod front;
mod middle;
mod resolve;
mod tools;

use back::emit_c;
use front::{ast, diag, lexer, parser};
use middle::views::Missing;
use middle::{lower, mono, type_loops};
use resolve::{modules, stdlib};
use tools::cli::{Command, Kind, Need, Operand, Opt, Spec};
use tools::{cli, doc, fix, fmt, heapwatch, init, lint};

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const OUT: Opt = Opt {
    long: "out",
    short: Some('o'),
    kind: Kind::Value,
    placeholder: "PATH",
    help: "write here instead of standard output",
};

const VERBOSE: Opt = Opt {
    long: "verbose",
    short: Some('v'),
    kind: Kind::Flag,
    placeholder: "",
    help: "list on standard error each check and each lock that is left in a loop",
};

static SOURCE_OPERAND: [Operand; 1] = [Operand {
    name: "source",
    need: Need::Required,
    help: "the .m31 file to compile",
}];

static EMIT_C: Spec = Spec {
    prog: "m31c -emit-c",
    summary: "compile to C",
    opts: &[OUT, VERBOSE],
    operands: &SOURCE_OPERAND,
    commands: &[],
    version: None,
    completions: false,
    epilog: "",
};

static EMIT_IR: Spec = Spec {
    prog: "m31c -emit-ir",
    summary: "compile to the IR text",
    opts: &[OUT],
    operands: &SOURCE_OPERAND,
    commands: &[],
    version: None,
    completions: false,
    epilog: "",
};

static LOOPS: Spec = Spec {
    prog: "m31c -loops",
    summary:
        "list the types that can lead back to themselves, and where they are built on the heap",
    opts: &[Opt {
        long: "links",
        short: None,
        kind: Kind::Flag,
        placeholder: "",
        help: "also print every link between the types of a group",
    }],
    operands: &SOURCE_OPERAND,
    commands: &[],
    version: None,
    completions: false,
    epilog: "A later release refuses these programs. See docs/reference.md, 7.5.",
};

static FMT_OPERANDS: [Operand; 2] = [
    Operand {
        name: "path",
        need: Need::Required,
        help: "a source file, or with --recursive a directory",
    },
    Operand {
        name: "more",
        need: Need::Tail,
        help: "",
    },
];

static FMT: Spec = Spec {
    prog: "m31c -fmt",
    summary: "format m31 source in place",
    opts: &[
        Opt {
            long: "check",
            short: Some('c'),
            kind: Kind::Flag,
            placeholder: "",
            help: "report unformatted files instead of rewriting them (exit 1)",
        },
        Opt {
            long: "recursive",
            short: Some('r'),
            kind: Kind::Flag,
            placeholder: "",
            help: "format every .m31 file under each directory",
        },
        Opt {
            long: "fix",
            short: None,
            kind: Kind::Flag,
            placeholder: "",
            help: "also write `const` before each parameter the function never changes",
        },
    ],
    operands: &FMT_OPERANDS,
    commands: &[],
    version: None,
    completions: false,
    epilog: "",
};

static ROOT: Spec = Spec {
    prog: "m31c",
    summary: "the m31 compiler",
    opts: &[],
    operands: &[],
    commands: &[
        Command {
            word: "emit-c",
            short: None,
            spec: &EMIT_C,
        },
        Command {
            word: "emit-ir",
            short: None,
            spec: &EMIT_IR,
        },
        Command {
            word: "loops",
            short: None,
            spec: &LOOPS,
        },
        Command {
            word: "fmt",
            short: None,
            spec: &FMT,
        },
        Command {
            word: "lint",
            short: None,
            spec: &lint::SPEC,
        },
        Command {
            word: "doc",
            short: None,
            spec: &doc::SPEC,
        },
        Command {
            word: "init",
            short: None,
            spec: &init::SPEC,
        },
        Command {
            word: "heapwatch",
            short: None,
            spec: &heapwatch::SPEC,
        },
    ],
    version: Some(env!("CARGO_PKG_VERSION")),
    completions: true,
    epilog: "Commands share a line and run in the order typed: m31c -fmt --check lib -lint lib.\nOne error, one line, on stderr; exit 0 ok, 1 failure, 2 usage error.\nThe old spellings (--emit-c, fmt, -o, -r, ...) still work for one release and warn.",
};

/// The pre-0.6 spellings, accepted for one release (docs/cli-conventions.md).
const OLD_FIRST_WORDS: &[&str] = &["fmt", "lint", "init"];
const OLD_SPELLINGS: &[(&str, &str)] = &[
    ("--emit-c", "-emit-c"),
    ("--emit-ir", "-emit-ir"),
    ("-o", "--out"),
    ("-r", "--recursive"),
];

/// The compiler's passes recurse on the shape of the program, and the
/// nesting limit (`MAX_DEPTH`) is measured against an 8 MB main-thread stack
/// -- which macOS arm64 frames overflowed at the limit, with no diagnostic.
/// The work runs on a thread with a stack far larger than any limit needs
/// (the memory is reserved, not touched, until used), so `nesting too deep`
/// fires first on every host, whatever the OS gives the main thread.
const WORK_STACK: usize = 256 * 1024 * 1024;

fn main() -> ExitCode {
    match std::thread::Builder::new()
        .stack_size(WORK_STACK)
        .spawn(real_main)
    {
        Ok(handle) => handle.join().unwrap_or(ExitCode::FAILURE),
        // No such thread: run on this one rather than not at all.
        Err(_) => real_main(),
    }
}

fn real_main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    // Hidden, for test harnesses, which compile the compiler's real output
    // rather than a copy of it (docs/simd-decision.md).
    if raw == ["--print-simd-prelude"] {
        print!("{}", emit_c::simd::PRELUDE);
        return ExitCode::SUCCESS;
    }
    let args = cli::migrate("m31c", &raw, OLD_SPELLINGS, OLD_FIRST_WORDS);
    match cli::parse(&ROOT, &args) {
        Err(message) => cli::fail(&ROOT, &message),
        Ok(cli::Line::Help(text)) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Ok(cli::Line::Version(text)) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Ok(cli::Line::Script(text)) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Ok(cli::Line::Run(commands)) => {
            let mut status = ExitCode::SUCCESS;
            let mut failed = false;
            for (word, parsed) in &commands {
                let code = match word.as_str() {
                    "emit-c" => {
                        let verbose = parsed.flag("verbose");
                        emit_main("c", &parsed.operands[0], parsed.value("out"), verbose)
                    }
                    "emit-ir" => emit_main("ir", &parsed.operands[0], parsed.value("out"), false),
                    "loops" => loops_main(&parsed.operands[0], parsed.flag("links")),
                    "fmt" => fmt_main(parsed),
                    "lint" => lint::run(parsed),
                    "doc" => doc::run(parsed),
                    "heapwatch" => heapwatch::run(parsed),
                    _ => init::run(parsed),
                };
                if !failed && code != ExitCode::SUCCESS {
                    status = code;
                    failed = true;
                }
            }
            status
        }
    }
}

/// `-emit-c` and `-emit-ir`: compile `path`, to `out` or standard output.
fn emit_main(mode: &str, path: &str, output: Option<&str>, verbose: bool) -> ExitCode {
    if let Err(e) = std::fs::read_to_string(path) {
        eprintln!("cannot read {path}: {e}");
        return ExitCode::FAILURE;
    }
    if let Err(e) = emit_c::memory_return_env() {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    let out = match compile(path, mode, verbose) {
        Ok(s) => s,
        Err(modules::Located { path: p, diag }) => {
            // The diagnostic has to name the file it came from: with several
            // modules, a bare line:col is not enough to find anything.
            let text = modules::read_source(&p);
            eprintln!("{}", diag.render_with_source(&p, &text));
            return ExitCode::FAILURE;
        }
    };
    match output {
        Some(o) => {
            if let Err(e) = std::fs::write(o, out) {
                eprintln!("cannot write {o}: {e}");
                return ExitCode::FAILURE;
            }
        }
        None => print!("{out}"),
    }
    ExitCode::SUCCESS
}

/// `-loops <source> [--links]`: the types that can lead back to themselves
/// and are built on the heap (src/middle/type_loops.rs). Exit 0 whenever the
/// program compiles: this lists, and refuses nothing.
fn loops_main(path: &str, links: bool) -> ExitCode {
    if let Err(e) = std::fs::read_to_string(path) {
        eprintln!("cannot read {path}: {e}");
        return ExitCode::FAILURE;
    }
    let report = modules::load(path).and_then(|loaded| {
        let files = site_files(path, &loaded.paths);
        let mut graph = type_loops::Graph::default();
        lower_stage(loaded.program, Some(&mut graph), false)
            .map_err(|d| locate(d, &loaded.paths, path))?;
        Ok(graph.report(&|at| shown_place(&files, at), links))
    });
    match report {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(modules::Located { path: p, diag }) => {
            let text = modules::read_source(&p);
            eprintln!("{}", diag.render_with_source(&p, &text));
            ExitCode::FAILURE
        }
    }
}

/// `ui/form.m31:12`, with the file named as `site_files` names it.
fn shown_place(
    files: &std::collections::HashMap<String, String>,
    (module, span): &type_loops::Place,
) -> String {
    let file = files.get(module).unwrap_or(module);
    format!("{file}:{}", span.line)
}

/// `-fmt [--check] [--recursive] <file|dir>...`.
fn fmt_main(parsed: &cli::Parsed) -> ExitCode {
    let check = parsed.flag("check");
    let recursive = parsed.flag("recursive");
    let mut files = Vec::new();
    for path in &parsed.operands {
        if recursive {
            match source_files(Path::new(path)) {
                Ok(found) => files.extend(found),
                Err(e) => {
                    eprintln!("cannot read {path}: {e}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            files.push(PathBuf::from(path));
        }
    }
    let found = if parsed.flag("fix") {
        match fix::const_params(&files) {
            Ok(found) => found,
            Err(modules::Located { path, diag }) => {
                let text = modules::read_source(&path);
                eprintln!("{}", diag.render_with_source(&path, &text));
                return ExitCode::FAILURE;
            }
        }
    } else {
        fix::Found::new()
    };
    // Every file is attempted, so one run reports everything wrong rather
    // than the first thing.
    let mut ok = true;
    for f in &files {
        let missing = found.get(f).map_or(&[][..], Vec::as_slice);
        ok &= format_file(&f.to_string_lossy(), check, missing);
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Format one file in place, or with `check` only report whether it already is
/// formatted. True when the file is fine (and, without `check`, was written).
/// `missing`: the parameters to write `const` before, first.
fn format_file(path: &str, check: bool, missing: &[Missing]) -> bool {
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot read {path}: {e}");
            return false;
        }
    };
    if check && !missing.is_empty() {
        for m in missing {
            let (line, col) = (m.span.line, m.span.col);
            eprintln!("{path}:{line}:{col}: {}", missing_const(m));
        }
        return false;
    }
    let fixed = fix::insert(&src, missing);
    let formatted = match reformat(&fixed, &modules::module_name(path)) {
        Ok(s) => s,
        Err(d) => {
            eprintln!("{}", d.render_with_source(path, &fixed));
            return false;
        }
    };
    if check {
        if formatted != src {
            eprintln!("{path}: not formatted");
            return false;
        }
        return true;
    }
    // Untouched files keep their modification time, so a recursive run over a
    // formatted tree does not look like a change to anything watching it.
    if formatted != src {
        if let Err(e) = std::fs::write(path, formatted) {
            eprintln!("cannot write {path}: {e}");
            return false;
        }
    }
    true
}

fn missing_const(m: &Missing) -> String {
    let name = &m.name;
    if m.is_receiver {
        return format!(
            "`{name}` never changes the object it is called for, so write `const` before \
             its result type; m31c -fmt --fix does"
        );
    }
    format!(
        "the function never changes `{name}`, so write `const` before it; \
         m31c -fmt --fix does"
    )
}

/// Every `.m31` file under `root`, sorted, for `fmt -r`. A file given
/// directly is returned as is. Directories that are not the project's own
/// source are skipped: `.m31-deps` (fetched dependencies), `.git` and
/// `target`. Symbolic links are not followed, so a loop cannot trap the walk.
fn source_files(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if root.is_file() {
        out.push(root.to_path_buf());
        return Ok(out);
    }
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                let skip = matches!(
                    entry.file_name().to_str(),
                    Some(".m31-deps" | ".git" | "target")
                );
                if !skip {
                    dirs.push(path);
                }
            } else if kind.is_file() && path.extension().is_some_and(|e| e == "m31") {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Format a source file. Parses only -- it must work on a program that does
/// not typecheck, because that is exactly when you reach for the formatter.
fn reformat(src: &str, module: &str) -> Result<String, diag::Diag> {
    let lexed = lexer::Lexer::tokenize_for_fmt(src)?;
    let mut p = parser::Parser::new(lexed.toks.clone());
    // The formatter must be able to read the standard library's own source,
    // which is the only source that may write `prim`. Deciding that by module
    // name is right here and nowhere else: this reads a file to print it back,
    // it never compiles it, so a program called `math.m31` gets a formatter
    // that is one keyword too permissive and no more.
    if stdlib::embedded(module).is_some() {
        p = p.stdlib();
    }
    let prog = p.parse_program(module)?;
    fmt::set_type_names(&prog);
    Ok(fmt::format(&prog, lexed, &p.parens))
}

fn compile(entry: &str, mode: &str, verbose: bool) -> Result<String, modules::Located> {
    // One program, assembled from however many files it imports. Cycles are
    // refused here -- see docs/modules-decision.md.
    let loaded = modules::load(entry)?;
    let paths = loaded.paths;
    let files = site_files(entry, &paths);
    finish_in(loaded.program, mode, &files, verbose).map_err(|d| locate(d, &paths, entry))
}

/// A diagnostic raised after the merge knows which MODULE it is in, not which
/// file -- so resolve it here. Without this every type, name and privacy
/// error was blamed on the entry file, quoting an innocent line at the same
/// number.
fn locate(
    d: diag::Diag,
    paths: &std::collections::HashMap<String, String>,
    entry: &str,
) -> modules::Located {
    let path = d
        .module
        .as_ref()
        .and_then(|m| paths.get(m))
        .cloned()
        .unwrap_or_else(|| entry.to_string());
    modules::Located { path, diag: d }
}

/// The file each module's allocation sites are reported in, by heap watch
/// (docs/heap-watch-design.md): the entry file by its own name, a module of
/// the program by its path from the entry file's directory, and a module of
/// the standard library as `net/http.m31`. Never a path on this machine, so
/// the emitted C is the same wherever it is compiled.
fn site_files(
    entry: &str,
    paths: &std::collections::HashMap<String, String>,
) -> std::collections::HashMap<String, String> {
    let dir = Path::new(entry).parent().unwrap_or(Path::new(""));
    paths
        .iter()
        .map(|(module, path)| {
            let shown = if path.starts_with('<') {
                format!("{}.m31", module.replace('.', "/"))
            } else {
                let p = Path::new(path);
                p.strip_prefix(dir)
                    .ok()
                    .filter(|r| !r.as_os_str().is_empty())
                    .or_else(|| p.file_name().map(Path::new))
                    .map(|r| r.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone())
            };
            (module.clone(), shown)
        })
        .collect()
}

/// Everything after the source has been assembled into one program. Split out
/// so the unit tests can drive it from a string without touching the
/// filesystem -- they test the compiler, not the loader.
#[cfg(test)]
fn finish(prog: ast::Program, mode: &str) -> Result<String, diag::Diag> {
    finish_in(prog, mode, &std::collections::HashMap::new(), false)
}

/// `finish`, with the file each module's allocation sites are reported in
/// (`site_files`); a module missing from it is named after itself.
fn finish_in(
    prog: ast::Program,
    mode: &str,
    files: &std::collections::HashMap<String, String>,
    verbose: bool,
) -> Result<String, diag::Diag> {
    // Hidden, for tests, until the loop error is on for everybody (L1e).
    let refuse = std::env::var_os("M31C_LOOPS").is_some_and(|v| v == "error");
    let mut graph = type_loops::Graph::default();
    let mut module = lower_stage(prog, refuse.then_some(&mut graph), verbose)?;
    if let Some(d) = loop_error(&graph, files) {
        return Err(d);
    }
    if verbose {
        eprint!("{}", locks_in_loops(&module.locks, files));
        eprint!("{}", checks_in_loops(&module.kept, files));
    }
    module.name_site_files(files);
    Ok(match mode {
        "ir" => module.to_string(),
        _ => emit_c::emit(&module),
    })
}

/// From the assembled program to the IR, and the type graph when asked for.
fn lower_stage(
    prog: ast::Program,
    graph: Option<&mut type_loops::Graph>,
    verbose: bool,
) -> Result<middle::ir::Module, diag::Diag> {
    let prog = one_of_each(prog)?;
    // Hidden, for tests, until the fixer has been over every program: a
    // parameter that could say `const` has to. The library is not asked,
    // since a program cannot change it.
    if std::env::var_os("M31C_CONST").is_some_and(|v| v == "error") {
        let found = middle::views::missing(&lower::lower_checked(&prog, None)?);
        let mut own = (found.iter()).filter(|m| stdlib::embedded(&m.module).is_none());
        if let Some(m) = own.next() {
            return Err(diag::Diag::new(m.span, missing_const(m)).in_module(&m.module));
        }
    }
    lower::lower_program(&prog, graph, verbose)
}

/// The IR as src/middle/views.rs leaves it, before any pass over loops.
fn checked_stage(prog: ast::Program) -> Result<middle::ir::Module, diag::Diag> {
    lower::lower_checked(&one_of_each(prog)?, None)
}

/// Generics are erased before lowering, which is why the IR has never
/// needed to know about them. See src/middle/mono/.
fn one_of_each(prog: ast::Program) -> Result<ast::Program, diag::Diag> {
    lower::check_destructor_decls(&prog)?;
    lower::check_reserved_decls(&prog)?;
    mono::Mono::run(prog)
}

/// One line for each check the compiler had to leave in a loop, in the order
/// of the source. Not those of the library, which a program cannot change.
fn checks_in_loops(
    kept: &middle::kept::Kept,
    files: &std::collections::HashMap<String, String>,
) -> String {
    let own = kept
        .iter()
        .filter(|(module, ..)| stdlib::embedded(module).is_none());
    own.map(|(module, line, text)| {
        let file = files.get(module).unwrap_or(module);
        format!("{file}:{line}: {text}\n")
    })
    .collect()
}

/// One line for each lock that src/middle/views.rs put around a call in a
/// loop: it walks all the argument leads to, every time.
fn locks_in_loops(
    locks: &[middle::views::Lock],
    files: &std::collections::HashMap<String, String>,
) -> String {
    let lines = locks.iter().filter(|l| l.in_loop).map(|l| {
        format!(
            "{}: `{}` is called in a loop, and for each call it locks {}: another argument \
             could be a second name for a part of that; pass only the part it needs, or put \
             a `const` block around the loop\n",
            shown_place(files, &(l.module.clone(), l.span)),
            l.callee,
            l.what
        )
    });
    lines.collect()
}

/// The refusal of a program that builds a type on the heap that can lead
/// back to itself: one diagnostic at the first group, with the text of every
/// group in it.
fn loop_error(
    graph: &type_loops::Graph,
    files: &std::collections::HashMap<String, String>,
) -> Option<diag::Diag> {
    let show = |at: &type_loops::Place| shown_place(files, at);
    let mut groups = graph.groups().into_iter().map(|g| graph.error(&g, &show));
    let ((module, span), mut text) = groups.next()?;
    for (at, more) in groups {
        text.push_str(&format!("\n{}: {more}", show(&at)));
    }
    let mut d = diag::Diag::new(span, text).in_module(&module);
    d.excerpt = false;
    Some(d)
}

/// Compile one source string as a single-module program.
///
/// The module name is empty, which turns module qualification off: with one
/// module there is nothing to collide with, and the tests then assert on the
/// names someone actually wrote. Real programs always go through the loader
/// and are always qualified, so the qualified path is what the corpus
/// exercises.
#[cfg(test)]
fn compile_str(src: &str, mode: &str) -> Result<String, diag::Diag> {
    let toks = lexer::Lexer::new(src).tokenize()?;
    let prog = parser::Parser::new(toks).parse_program("")?;
    finish(prog, mode)
}
