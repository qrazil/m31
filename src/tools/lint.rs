//! `m31c lint` -- naming report. docs/naming-decision.md is the rulebook,
//! and docs/docstrings-decision.md the one for comments: a comment longer
//! than one line must be a block comment.
//!
//! Parse-only, like `fmt`: it has to work on a program that does not
//! typecheck, and on a program whose imports are not on disk (an extracted
//! repo). The one finding that needs the whole program is a missing `const`
//! (src/tools/fix.rs). Where the program does not compile, that one is left
//! out and a note says so; the rest and the exit code do not change.
//!
//! Beside the findings it prints hints (src/tools/hints.rs): a file that is
//! too long, a name that says nothing. They do not change the exit code.
//!
//! It prints findings and an exit code and edits nothing -- except
//! under `--fix`, which rewrites runs of `//` lines into block comments (the
//! only rule that has a mechanical fix) and touches nothing else.
//!
//! Module names (a finding of kind "module name", on line 1) are checked
//! from the file's path, since the rule depends on where the file lives:
//!
//! * under a `lib/` directory (the stdlib): lowercase, one word,
//!   `^[a-z][a-z0-9]*$` -- `io`, `net`, `sha256`. The compiler-internal
//!   seam files `__floatfmt` and `__text` keep their `__` prefix and are
//!   skipped, like every other `__` name;
//! * any other module: `^[A-Z][A-Z0-9]*_[a-z][a-z0-9_]*$` -- `TUI_text`,
//!   `GIT_refs`, `MD_blocks`;
//! * not modules, so exempt: an entry point (a file with top-level
//!   statements, or named `main.m31` -- an imported file may not have
//!   statements, so they identify the program) and anything under a
//!   `tests/`, `corpus/`, `scripts/` or `docs/` directory.

use crate::front::ast::{bare, Args, Expr, Func, MatchArm, Param, Program, Stmt, Ty};
use crate::front::diag::Span;
use crate::tools::{cli, fix::const_params, hints};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Local,
    Param,
    Field,
    MatchBind,
    LoopVar,
    LambdaParam,
    Function,
    Type,
    Variant,
    Const,
    TypeParam,
    ModuleName,
    BooleanName,
    CommentBlock,
    MissingConst,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Local => "local",
            Kind::Param => "parameter",
            Kind::Field => "field",
            Kind::MatchBind => "match binding",
            Kind::LoopVar => "loop variable",
            Kind::LambdaParam => "lambda parameter",
            Kind::Function => "function",
            Kind::Type => "type",
            Kind::Variant => "enum variant",
            Kind::Const => "constant",
            Kind::TypeParam => "type parameter",
            Kind::ModuleName => "module name",
            Kind::BooleanName => "boolean name",
            Kind::CommentBlock => "comment block",
            Kind::MissingConst => "missing const",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub line: u32,
    pub col: u32,
    pub kind: Kind,
    pub name: String,
    pub reason: String,
    pub suggestion: Option<String>,
}

#[derive(Debug, Default)]
pub struct Opts {
    /// Extra names accepted everywhere, on top of the built-in exceptions.
    pub allow: Vec<String>,
    /// Drop the built-in exceptions (`i`/`j` in a counting loop, `id`,
    /// numeric `x`/`y`): every name must clear the length rule.
    pub strict: bool,
}

/// Shortest acceptable name for a value: three characters.
const MIN_LEN: usize = 3;

/// Two-letter English words that read as words at a call site -- `a.eq(b)`,
/// `Point.of(1, 2)`, `grid.at(row, col)` -- and so may name a function.
const SHORT_WORDS: &[&str] = &["at", "by", "eq", "of", "ok", "up"];

/// Predeclared generic containers: `array` for an `Array<int>` says nothing
/// the type does not, so it is never offered as a rename.
const CONTAINERS: &[&str] = &[
    "Array",
    "List",
    "FlatList",
    "Map",
    "OrderedMap",
    "Set",
    "Option",
    "Result",
];

/// Abbreviations that clear the length rule and still say less than the
/// word. Closed and small on purpose -- the length rule does the real work.
const ABBREVIATIONS: &[(&str, &str)] = &[
    ("idx", "index"),
    ("cnt", "count"),
    ("tmp", "temp"),
    ("res", "result"),
    ("ret", "result"),
    ("val", "value"),
    ("msg", "message"),
    ("cfg", "config"),
    ("ctx", "context"),
    ("num", "number"),
    ("pos", "position"),
    ("arr", "array"),
    ("cur", "current"),
    ("prev", "previous"),
    ("src", "source"),
    ("dst", "destination"),
    ("buf", "buffer"),
    ("ptr", "pointer"),
    ("elem", "element"),
    ("args", "arguments"),
    ("param", "parameter"),
    ("params", "parameters"),
    ("tok", "token"),
    ("toks", "tokens"),
    ("err", "error"),
    ("dir", "directory"),
    ("len", "length"),
    ("conn", "connection"),
    ("req", "request"),
    ("resp", "response"),
    ("cols", "columns"),
    ("vis", "visible"),
    ("sym", "symbol"),
    ("sty", "style"),
    ("wid", "width"),
    ("keyw", "keyword"),
    ("rel", "relative"),
    ("hdr", "header"),
    ("oid", "object_id"),
    ("nid", "node_id"),
    ("segs", "segments"),
    ("pat", "pattern"),
    ("rep", "replacement"),
    ("hay", "haystack"),
];

/// Prefixes that mark a name as a yes/no question (naming-decision section 8,
/// item 10): the locked `is_` and `has_`, plus the natural-language ones.
const BOOL_PREFIXES: &[&str] = &[
    "is_", "has_", "can_", "should_", "did_", "was_", "needs_", "will_",
];

/// The entry point, exempt from the boolean rule like it is from every
/// other "reads at the call site" rule.
const ENTRY_NAMES: &[&str] = &["main"];

/// The question every built-in collection answers, so a collection of a
/// library (`SortedMap.contains`) asks it by the same name.
const COLLECTION_QUESTION: &str = "contains";

/// The name with every `_`-separated segment that is a table abbreviation
/// expanded, or `None` when no segment is one. `upper` is for constants:
/// segments are matched lower-cased and the expansion is upper-cased again.
fn expand_abbreviations(name: &str, upper: bool) -> Option<String> {
    let mut hit = false;
    let parts: Vec<String> = name
        .split('_')
        .map(|seg| {
            let low = seg.to_ascii_lowercase();
            match ABBREVIATIONS.iter().find(|(a, _)| *a == low) {
                Some((_, full)) => {
                    hit = true;
                    if upper {
                        full.to_ascii_uppercase()
                    } else {
                        (*full).to_string()
                    }
                }
                None => seg.to_string(),
            }
        })
        .collect();
    hit.then(|| parts.join("_"))
}

fn has_bool_prefix(name: &str) -> bool {
    BOOL_PREFIXES.iter().any(|p| name.starts_with(p))
}

pub struct Linter<'a> {
    prog: &'a Program,
    lines: Vec<&'a str>,
    opts: &'a Opts,
    out: Vec<Finding>,
}

pub fn lint(prog: &Program, src: &str, opts: &Opts) -> Vec<Finding> {
    let mut l = Linter {
        prog,
        lines: src.lines().collect(),
        opts,
        out: Vec::new(),
    };
    l.run();
    l.comment_blocks(src);
    l.out.sort_by_key(|f| (f.line, f.col));
    l.out
}

/// Parse without typechecking, as `fmt` does.
pub fn parse(src: &str, module: &str) -> Result<Program, crate::front::diag::Diag> {
    let lexed = crate::front::lexer::Lexer::tokenize_for_fmt(src)?;
    let mut p = crate::front::parser::Parser::new(lexed.toks);
    if crate::resolve::stdlib::embedded(module).is_some() {
        p = p.stdlib();
    }
    p.parse_program(module)
}

/// One run of consecutive own-line single-line comments.
struct Run {
    /// 1-based line of the first comment, and how many lines.
    line: u32,
    len: usize,
    /// 1-based column (the indent plus one).
    col: u32,
    /// `///` rather than `//`.
    doc: bool,
    /// The text of some line holds `*/`, which a block comment cannot carry.
    closes: bool,
}

/// A line that is a section divider (`// ---- parsing ----`, `// ====`):
/// three or more of one rule character right after the `//`. A divider is
/// layout, not prose; it neither joins a run nor gets absorbed into one.
/// Only in a plain `//` comment: in a `///` docstring a `---` rule is
/// markdown, text like the rest, and so is a `###` heading (`#` is not a
/// rule character here for the same reason).
fn is_divider(text: &str) -> bool {
    let body = text.trim_start_matches('/').trim_start();
    let mut chars = body.chars();
    match chars.next() {
        Some(c) if "-=*~_+".contains(c) => body.chars().take_while(|&d| d == c).count() >= 3,
        _ => false,
    }
}

/// Every run of two or more consecutive own-line `//` (or `///`) comments
/// at one indent. A trailing comment, a divider, a blank line, a change of
/// indent or a change between `//` and `///` ends a run.
fn comment_runs(src: &str) -> Vec<Run> {
    let Ok(lexed) = crate::front::lexer::Lexer::tokenize_for_fmt(src) else {
        return Vec::new();
    };
    let lines: Vec<&str> = src.split('\n').collect();
    let mut runs: Vec<Run> = Vec::new();
    let mut open: Option<Run> = None;
    let mut last = 0u32;
    for c in &lexed.comments {
        let line_text = lines.get(c.line as usize - 1).copied().unwrap_or("");
        let single = c.own_line && c.text.starts_with("//") && !c.text.contains('\n');
        let doc = c.doc;
        if !single || (!doc && is_divider(&c.text)) {
            runs.extend(open.take().filter(|r| r.len >= 2));
            continue;
        }
        let closes = line_text.contains("*/");
        match open.as_mut() {
            Some(r) if r.doc == doc && r.col == c.col && c.line == last + 1 => {
                r.len += 1;
                r.closes |= closes;
            }
            _ => {
                runs.extend(open.take().filter(|r| r.len >= 2));
                open = Some(Run {
                    line: c.line,
                    len: 1,
                    col: c.col,
                    doc,
                    closes,
                });
            }
        }
        last = c.line;
    }
    runs.extend(open.filter(|r| r.len >= 2));
    runs
}

/// Rewrite every fixable run into one block comment, line for line.
///
/// `// a` / `// b` becomes `/* a` / ` * b */`: the same number of lines, the
/// text at the same column, so nothing after the comment moves and no
/// line:col in a diagnostic or a golden shifts. A `///` run becomes
/// `/** ... */`, which documents the same declaration the run did. A run
/// whose text holds `*/` is left alone (and reported as not fixable).
pub fn fix_comments(src: &str) -> String {
    let runs = comment_runs(src);
    if runs.iter().all(|r| r.closes) {
        return src.to_string();
    }
    let mut lines: Vec<String> = src.split('\n').map(String::from).collect();
    for r in runs.iter().filter(|r| !r.closes) {
        let indent = (r.col - 1) as usize;
        let marker = if r.doc { 3 } else { 2 };
        for k in 0..r.len {
            let at = r.line as usize - 1 + k;
            let cr = lines[at].ends_with('\r');
            let full = lines[at].trim_end_matches('\r').trim_end().to_string();
            let (head, text) = (full[..indent].to_string(), &full[indent + marker..]);
            // A comment opener must not turn into `/***` or a doc comment
            // by accident, and `/*text` reads badly: space the first line.
            let spaced = if k == 0 && !text.is_empty() && !text.starts_with(' ') {
                format!(" {text}")
            } else {
                text.to_string()
            };
            let new = if k == 0 {
                format!("{head}{}{spaced}", if r.doc { "/**" } else { "/*" })
            } else if k + 1 == r.len {
                format!("{head} *{text} */")
            } else {
                format!("{head} *{text}")
            };
            lines[at] = if cr { format!("{new}\r") } else { new };
        }
    }
    lines.join("\n")
}

impl Linter<'_> {
    /// "A comment longer than one line must be a block comment."
    fn comment_blocks(&mut self, src: &str) {
        let prog = self.prog;
        let mut decl_lines: std::collections::HashSet<u32> = std::collections::HashSet::new();
        for t in &prog.types {
            decl_lines.insert(t.span.line);
            decl_lines.extend(t.variants.iter().map(|v| v.span.line));
            decl_lines.extend(t.fields.iter().map(|f| f.span.line));
            decl_lines.extend(t.methods.iter().map(|m| m.span.line));
        }
        decl_lines.extend(prog.funcs.iter().map(|f| f.span.line));
        decl_lines.extend(prog.consts.iter().map(|c| c.span.line));
        for s in &prog.toplevel {
            if let Stmt::Decl { span, .. } = s {
                decl_lines.insert(span.line);
            }
        }
        for r in comment_runs(src) {
            let open = if r.doc { "///" } else { "//" };
            let above_decl = decl_lines.contains(&(r.line + r.len as u32));
            let suggestion = if r.closes {
                None
            } else if r.doc || above_decl {
                Some("/** ... */".to_string())
            } else {
                Some("/* ... */".to_string())
            };
            let why = if r.closes {
                "; it holds `*/`, so `--fix` leaves it"
            } else if above_decl && !r.doc {
                "; /** ... */ also documents the declaration below"
            } else {
                ""
            };
            self.out.push(Finding {
                line: r.line,
                col: r.col,
                kind: Kind::CommentBlock,
                name: format!("{open} x{}", r.len),
                reason: format!(
                    "a comment longer than one line must be a block comment: \
                     {} consecutive `{open}` lines{why}",
                    r.len
                ),
                suggestion,
            });
        }
    }

    fn run(&mut self) {
        let prog = self.prog;
        for t in &prog.types {
            let name = bare(&t.name);
            self.check_case(Kind::Type, name, t.span);
            for tp in &t.tparams {
                self.check_case(Kind::TypeParam, tp, t.span);
            }
            for f in &t.fields {
                if !f.embedded {
                    self.value(Kind::Field, f);
                }
            }
            for v in &t.variants {
                self.check_case(Kind::Variant, &v.name, v.span);
            }
            for m in &t.methods {
                self.func(m);
            }
        }
        for f in &prog.funcs {
            self.func(f);
        }
        for c in &prog.consts {
            self.check_case(Kind::Const, bare(&c.name), c.span);
            self.expr(&c.init);
        }
        self.block(&prog.toplevel);
    }

    fn func(&mut self, f: &Func) {
        let name = bare(&f.name);
        let flagged = self.check_case(Kind::Function, name, f.span);
        if !flagged && f.ret == Ty::Bool && !self.bool_function_ok(name) {
            self.report_boolean(Kind::Function, name, f.span);
        }
        for tp in f.tparams.iter().chain(&f.recv_tparams) {
            self.check_case(Kind::TypeParam, tp, f.span);
        }
        for p in &f.params {
            self.value(Kind::Param, p);
        }
        self.block(&f.body);
    }

    fn block(&mut self, body: &[Stmt]) {
        for s in body {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Decl {
                ty,
                name,
                init,
                span,
                ..
            } => {
                self.name(Kind::Local, name, *ty, *span, false);
                self.expr(init);
            }
            Stmt::Assign { value, .. } => self.expr(value),
            Stmt::SetIndex {
                obj, index, value, ..
            } => {
                self.expr(obj);
                self.expr(index);
                self.expr(value);
            }
            Stmt::SetField { obj, value, .. } => {
                self.expr(obj);
                self.expr(value);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    self.expr(v);
                }
            }
            Stmt::Eval { expr, .. } => self.expr(expr),
            Stmt::Spawn { args, .. } => self.args(args),
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::ForRange {
                ty,
                name,
                from,
                to,
                body,
                span,
            } => {
                self.name(Kind::LoopVar, name, *ty, *span, true);
                self.expr(from);
                self.expr(to);
                self.block(body);
            }
            Stmt::ForIn {
                ty,
                name,
                iter,
                body,
                span,
            } => {
                self.name(Kind::LoopVar, name, *ty, *span, false);
                self.expr(iter);
                self.block(body);
            }
            Stmt::ForMap {
                key,
                val,
                iter,
                body,
                ..
            } => {
                for v in [key, val].into_iter().flatten() {
                    self.name(Kind::LoopVar, &v.name, v.ty, v.span, false);
                }
                self.expr(iter);
                self.block(body);
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                self.expr(scrutinee);
                for a in arms {
                    self.arm(a);
                }
            }
            Stmt::If {
                cond, then, els, ..
            } => {
                self.expr(cond);
                self.block(then);
                if let Some(e) = els {
                    self.block(e);
                }
            }
            Stmt::ConstBlock { body, .. } => self.block(body),
        }
    }

    fn arm(&mut self, a: &MatchArm) {
        for b in a.binds.iter().flatten() {
            self.bind(Kind::MatchBind, b, Some(&a.variant));
        }
        self.block(&a.body);
    }

    fn args(&mut self, a: &Args) {
        for e in &a.pos {
            self.expr(e);
        }
        for (_, e) in &a.named {
            self.expr(e);
        }
    }

    fn expr(&mut self, e: &Expr) {
        match e {
            Expr::Int(..)
            | Expr::Float(..)
            | Expr::Bool(..)
            | Expr::Str(..)
            | Expr::Var(..)
            | Expr::This(_) => {}
            Expr::Bin(_, a, b, _) | Expr::Index(a, b, _) | Expr::RepeatLit(a, b, _) => {
                self.expr(a);
                self.expr(b);
            }
            Expr::Un(_, a, _) | Expr::Field(a, _, _) | Expr::Try(a, _) => self.expr(a),
            Expr::Call(_, args, _) | Expr::EnumNew(_, _, args, _) | Expr::New(_, args, _) => {
                self.args(args)
            }
            Expr::MethodCall(recv, _, args, _) => {
                self.expr(recv);
                self.args(args);
            }
            Expr::SeqLit(items, _) => {
                for i in items {
                    self.expr(i);
                }
            }
            Expr::MapLit(pairs, _) => {
                for (k, v) in pairs {
                    self.expr(k);
                    self.expr(v);
                }
            }
            Expr::Lambda(params, body, _) => {
                for p in params {
                    self.bind(Kind::LambdaParam, p, None);
                }
                self.expr(body);
            }
        }
    }

    fn value(&mut self, kind: Kind, p: &Param) {
        self.bind(kind, p, None);
    }

    fn bind(&mut self, kind: Kind, p: &Param, variant: Option<&str>) {
        if let Some(def) = &p.default {
            self.expr(def);
        }
        self.name_in(kind, &p.name, p.ty, p.span, false, variant);
    }

    fn name(&mut self, kind: Kind, name: &str, ty: Ty, span: Span, counting: bool) {
        self.name_in(kind, name, ty, span, counting, None);
    }

    /// The checks every value name gets: casing, then length, then the
    /// abbreviation table. At most one finding per name, because three
    /// findings on `e` is noise and the first one already says "rename it".
    fn name_in(
        &mut self,
        kind: Kind,
        name: &str,
        ty: Ty,
        span: Span,
        counting: bool,
        variant: Option<&str>,
    ) {
        if name.starts_with("__") || self.opts.allow.iter().any(|a| a == name) {
            return;
        }
        let suggestion = self.suggest(name, ty, variant);
        if !is_snake(name) {
            let fix = to_snake(name);
            let reason = format!("{} `{name}` is not snake_case", kind.label());
            return self.report(kind, name, span, reason, Some(fix));
        }
        if name.len() < MIN_LEN && !self.builtin_ok(name, ty, counting) {
            let reason = format!(
                "{} `{name}` is too short; a name needs {MIN_LEN} or more characters",
                kind.label()
            );
            return self.report(kind, name, span, reason, suggestion);
        }
        if let Some(full) = expand_abbreviations(name, false) {
            return self.report_abbreviation(kind, name, span, full);
        }
        let is_value = matches!(
            kind,
            Kind::Local | Kind::Param | Kind::Field | Kind::LambdaParam
        );
        if is_value && ty == Ty::Bool && !has_bool_prefix(name) {
            self.report_boolean(kind, name, span);
        }
    }

    /// A whole-name abbreviation (`buf`) or one segment of a longer name
    /// (`msg_buf`); the suggestion is the full name either way.
    fn report_abbreviation(&mut self, kind: Kind, name: &str, span: Span, full: String) {
        let reason = if name.contains('_') {
            format!("{} `{name}` contains an abbreviation", kind.label())
        } else {
            format!("{} `{name}` is an abbreviation", kind.label())
        };
        self.report(kind, name, span, reason, Some(full));
    }

    /// A value or function that answers a yes/no question and does not say
    /// so. `kind` only words the reason; the finding is a "boolean name".
    fn report_boolean(&mut self, what: Kind, name: &str, span: Span) {
        let reason = format!(
            "{} `{name}` is a bool; a yes/no name starts with is_, has_, can_, should_, did_, was_, needs_ or will_",
            what.label()
        );
        let fix = format!("is_{name}");
        self.report(Kind::BooleanName, name, span, reason, Some(fix));
    }

    /// Functions the boolean rule leaves alone: the entry point, the
    /// two-letter words (`a.eq(b)`), the seam, and anything in `--allow`.
    fn bool_function_ok(&self, name: &str) -> bool {
        has_bool_prefix(name)
            || name.starts_with("__")
            || self.opts.allow.iter().any(|a| a == name)
            || ENTRY_NAMES.contains(&name)
            || name == COLLECTION_QUESTION
            || (!self.opts.strict && SHORT_WORDS.contains(&name))
    }

    fn builtin_ok(&self, name: &str, ty: Ty, counting: bool) -> bool {
        if self.opts.strict {
            return false;
        }
        match name {
            "i" | "j" => counting,
            "id" => true,
            "x" | "y" => matches!(ty, Ty::Int | Ty::Float),
            _ => false,
        }
    }

    /// A mechanical suggestion where one exists: an `Err` payload is an
    /// `error`; any other named type is its own name in snake_case.
    fn suggest(&self, name: &str, ty: Ty, variant: Option<&str>) -> Option<String> {
        if variant == Some("Err") {
            return Some("error".to_string());
        }
        let Ty::User(i) = ty else { return None };
        let full = bare(&self.prog.ty_exprs.get(i as usize)?.name);
        let tname = full.rsplit('.').next().unwrap_or(full).to_string();
        if CONTAINERS.contains(&tname.as_str()) {
            return None;
        }
        let snake = to_snake(&tname);
        (snake.len() >= MIN_LEN && snake != name && is_snake(&snake)).then_some(snake)
    }

    /// True when it reported something, so the caller can skip its own
    /// checks: one finding per name.
    fn check_case(&mut self, kind: Kind, name: &str, span: Span) -> bool {
        if name.starts_with("__") || self.opts.allow.iter().any(|a| a == name) {
            return false;
        }
        let (ok, want, fixed) = match kind {
            Kind::Type | Kind::Variant | Kind::TypeParam => {
                (is_pascal(name), "PascalCase", to_pascal(name))
            }
            Kind::Const => (
                is_screaming(name),
                "SCREAMING_SNAKE_CASE",
                to_snake(name).to_uppercase(),
            ),
            _ => (is_snake(name), "snake_case", to_snake(name)),
        };
        if !ok {
            let reason = format!("{} `{name}` is not {want}", kind.label());
            self.report(kind, name, span, reason, Some(fixed));
            return true;
        }
        let valued = matches!(kind, Kind::Function | Kind::Const);
        if valued
            && name.len() < MIN_LEN
            && !(kind == Kind::Function && !self.opts.strict && SHORT_WORDS.contains(&name))
        {
            let reason = format!(
                "{} `{name}` is too short; a name needs {MIN_LEN} or more characters",
                kind.label()
            );
            self.report(kind, name, span, reason, None);
            return true;
        }
        if valued {
            if let Some(full) = expand_abbreviations(name, kind == Kind::Const) {
                self.report_abbreviation(kind, name, span, full);
                return true;
            }
        }
        false
    }

    /// Spans point at the start of the declaration, not the name, so find
    /// the name as a whole word on that line, after the span's column.
    fn locate(&self, span: Span, name: &str) -> (u32, u32) {
        let Some(text) = self.lines.get(span.line as usize - 1) else {
            return (span.line, span.col);
        };
        let chars: Vec<char> = text.chars().collect();
        let want: Vec<char> = name.chars().collect();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut at = (span.col as usize).saturating_sub(1);
        while at + want.len() <= chars.len() {
            if chars[at..at + want.len()] == want[..]
                && (at == 0 || !word(chars[at - 1]))
                && chars.get(at + want.len()).is_none_or(|c| !word(*c))
            {
                return (span.line, at as u32 + 1);
            }
            at += 1;
        }
        (span.line, span.col)
    }

    fn report(
        &mut self,
        kind: Kind,
        name: &str,
        span: Span,
        reason: String,
        suggestion: Option<String>,
    ) {
        let (line, col) = self.locate(span, name);
        self.out.push(Finding {
            line,
            col,
            kind,
            name: name.to_string(),
            reason,
            suggestion,
        });
    }
}

fn is_snake(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !name.contains("__")
        && !name.ends_with('_')
}

fn is_pascal(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_alphanumeric())
}

fn is_screaming(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !name.contains("__")
        && !name.ends_with('_')
}

/// `ParseError` -> `parse_error`, `HTTPServer` -> `http_server`.
pub fn to_snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev_lower =
                i > 0 && (chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit());
            let acronym_end = i > 0
                && chars[i - 1].is_ascii_uppercase()
                && chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if (prev_lower || acronym_end) && !out.ends_with('_') {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else if c == '_' && (out.is_empty() || out.ends_with('_')) {
            continue;
        } else {
            out.push(c);
        }
    }
    out.trim_end_matches('_').to_string()
}

fn to_pascal(name: &str) -> String {
    name.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut cs = w.chars();
            match cs.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + cs.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

/// Directories whose files are not imported modules.
const EXEMPT_DIRS: &[&str] = &["tests", "corpus", "scripts", "docs"];

/// `^[a-z][a-z0-9]*$`: the stdlib shape.
fn is_stdlib_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// `^[A-Z][A-Z0-9]*_[a-z][a-z0-9_]*$`: `PREFIX_name`.
fn is_prefixed_name(name: &str) -> bool {
    let Some((prefix, rest)) = name.split_once('_') else {
        return false;
    };
    prefix
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_uppercase())
        && prefix
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && rest.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && rest
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The module-name rule (docs/naming-decision.md section 8, item 6). Needs
/// the file's path because the rule depends on where the file lives, so it
/// is separate from `lint`, which sees only a parsed program.
pub fn check_module_name(path: &str, prog: &Program, opts: &Opts) -> Option<Finding> {
    let path = std::path::Path::new(path);
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    if stem.starts_with("__") || opts.allow.contains(&stem) {
        return None;
    }
    let dirs: Vec<String> = path
        .parent()
        .map(|p| {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    if dirs.iter().any(|d| EXEMPT_DIRS.contains(&d.as_str())) {
        return None;
    }
    if !prog.toplevel.is_empty() || stem == "main" {
        return None;
    }
    let (reason, suggestion) = if dirs.iter().any(|d| d == "lib") {
        if is_stdlib_name(&stem) {
            return None;
        }
        let one_word: String = stem
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        (
            format!("module `{stem}` is not lowercase, one word (stdlib)"),
            is_stdlib_name(&one_word).then_some(one_word),
        )
    } else {
        if is_prefixed_name(&stem) {
            return None;
        }
        // Derivable only when the name already has a PREFIX_ shape in the
        // wrong case: `git_refs` -> `GIT_refs`.
        let fixed = stem.split_once('_').and_then(|(prefix, rest)| {
            let fixed = format!(
                "{}_{}",
                prefix.to_ascii_uppercase(),
                rest.to_ascii_lowercase()
            );
            is_prefixed_name(&fixed).then_some(fixed)
        });
        let reason = if fixed.is_some() {
            format!("module `{stem}` is not PREFIX_name")
        } else {
            format!("module `{stem}` is not PREFIX_name; needs a PREFIX_ and a descriptive part")
        };
        (reason, fixed)
    };
    Some(Finding {
        line: 1,
        col: 1,
        kind: Kind::ModuleName,
        name: stem,
        reason,
        suggestion,
    })
}

/// Per-kind tallies, for `--summary`.
pub fn tally(findings: &[Finding]) -> BTreeMap<Kind, usize> {
    let mut m = BTreeMap::new();
    for f in findings {
        *m.entry(f.kind).or_insert(0) += 1;
    }
    m
}

static LINT_OPERANDS: [cli::Operand; 2] = [
    cli::Operand {
        name: "path",
        need: cli::Need::Required,
        help: "a source file, or a directory searched for .m31 files",
    },
    cli::Operand {
        name: "more",
        need: cli::Need::Tail,
        help: "",
    },
];

pub static SPEC: cli::Spec = cli::Spec {
    prog: "m31c -lint",
    summary: "check names and style in m31 source (exit 0 clean, 1 findings, 2 usage)",
    opts: &[
        cli::Opt {
            long: "allow",
            short: None,
            kind: cli::Kind::Values,
            placeholder: "NAME",
            help: "do not report these names; greedy, so give the paths first",
        },
        cli::Opt {
            long: "strict",
            short: None,
            kind: cli::Kind::Flag,
            placeholder: "",
            help: "also report the softer findings",
        },
        cli::Opt {
            long: "fix",
            short: None,
            kind: cli::Kind::Flag,
            placeholder: "",
            help: "rewrite runs of // comment lines into block comments, in place",
        },
        cli::Opt {
            long: "summary",
            short: None,
            kind: cli::Kind::Flag,
            placeholder: "",
            help: "print a count per kind and the most common names",
        },
    ],
    operands: &LINT_OPERANDS,
    commands: &[],
    version: None,
    completions: false,
    epilog: HELP,
};

/// Printed after the options by `lint --help`.
const HELP: &str = "module names (finding kind \"module name\", reported on line 1):
  lib/ (stdlib)     lowercase, one word: io, net, sha256
  any other module  PREFIX_name: TUI_text, GIT_refs, MD_blocks
  exempt            entry points (top-level statements, or main.m31) and
                    files under tests/, corpus/, scripts/, docs/

abbreviations (reported under the kind of the name that holds them):
  a name is flagged when it is a table abbreviation or when any
  `_`-separated segment is: header_len -> header_length, MAX_LEN ->
  MAX_LENGTH. Types and variants are not checked; --allow NAME silences
  the whole name

boolean names (finding kind \"boolean name\"):
  a local, parameter, lambda parameter or field of type bool, and a function
  or method returning bool, starts with is_, has_, can_, should_, did_,
  was_, needs_ or will_; suggestion is_<name>. Exempt: main, contains, the
  two-letter function words (at, by, eq, of, ok, up) and --allow names

comment blocks (finding kind \"comment block\"):
  a comment longer than one line must be a block comment: two or more
  consecutive own-line `//` lines at one indent are a finding, suggesting
  /* ... */ (/** ... */ when directly above a declaration, or for a `///`
  run). One line, a trailing comment and a `// ----` divider are fine.
  --fix rewrites the runs in place, line for line

missing const (finding kind \"missing const\"):
  a parameter that the function never changes, keeps or returns says const,
  and so does a method that never changes its object. Needs the program the
  file is part of: give the whole project, m31c -lint . and a file that is
  part of no program that compiles is named in a note instead. No finding
  where a call passes something that could be a second name for the
  argument, which the compiler would have to lock. m31c -fmt --fix writes it

hints (printed as `path: hint: ..`, counted apart, never in the exit code):
  a file with more than 1000 lines may hold a second job. Generated lines do
  not count: from a comment line `generated by <what>; do not edit` to a line
  `// END TABLE`, or to the end of the file
  a file or folder named utils, helpers or common does not tell what is
  inside; --allow NAME silences it

--summary prints a count per kind (\"boolean name\" included) and the
twelve most common names";

/// The `lint` subcommand. Exit 0 clean, 1 findings or a file that does not
/// parse, 2 bad usage.
pub fn run(parsed: &cli::Parsed) -> std::process::ExitCode {
    let mut opts = Opts::default();
    for list in parsed.values("allow") {
        opts.allow
            .extend(list.split(',').filter(|s| !s.is_empty()).map(String::from));
    }
    opts.strict = parsed.flag("strict");
    let summary = parsed.flag("summary");
    check(opts, summary, parsed.flag("fix"), &parsed.operands)
}

/// Lint these paths with default options (what a test wants).
#[cfg(test)]
pub fn run_paths(paths: &[String]) -> std::process::ExitCode {
    check(Opts::default(), false, false, paths)
}

fn check(opts: Opts, summary: bool, fix: bool, inputs: &[String]) -> std::process::ExitCode {
    use std::process::ExitCode;
    let mut files = Vec::new();
    let mut vague = std::collections::BTreeSet::new();
    for input in inputs {
        let first = files.len();
        if let Err(e) = collect(std::path::Path::new(input), &mut files) {
            eprintln!("cannot read {input}: {e}");
            return ExitCode::from(2);
        }
        vague.extend(hints::names(input, &files[first..], &opts.allow));
    }
    let mut long: Vec<(&str, String)> = Vec::new();

    let mut all: Vec<Finding> = Vec::new();
    let mut unparsed = 0;
    if fix {
        // Before anything else is asked, which goes by line and column.
        for path in &files {
            let Ok(src) = std::fs::read_to_string(path) else {
                continue; // reported below
            };
            let fixed = fix_comments(&src);
            if fixed != src {
                if let Err(e) = std::fs::write(path, &fixed) {
                    eprintln!("cannot write {path}: {e}");
                    unparsed += 1;
                }
            }
        }
    }
    let paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    let (mut missing, failed) = const_params(&paths);
    for (path, file) in files.iter().zip(&paths) {
        let Ok(src) = std::fs::read_to_string(path) else {
            eprintln!("cannot read {path}");
            unparsed += 1;
            continue;
        };
        long.extend(hints::size(&src).map(|text| (path.as_str(), text)));
        let module = crate::resolve::modules::module_name(path);
        let prog = match parse(&src, &module) {
            Ok(p) => p,
            Err(d) => {
                eprintln!("{}", d.render(path));
                unparsed += 1;
                continue;
            }
        };
        let named = check_module_name(path, &prog, &opts);
        let consts = missing.remove(file).unwrap_or_default();
        let consts = consts.into_iter().map(|m| Finding {
            line: m.span.line,
            col: m.span.col,
            kind: Kind::MissingConst,
            reason: m.text(),
            name: m.name,
            suggestion: None,
        });
        for f in (named.into_iter())
            .chain(lint(&prog, &src, &opts))
            .chain(consts)
        {
            let hint = f
                .suggestion
                .as_ref()
                .map(|s| format!(" (try `{s}`)"))
                .unwrap_or_default();
            println!("{path}:{}:{}: {}{hint}", f.line, f.col, f.reason);
            all.push(f);
        }
    }
    for (path, text) in &long {
        println!("{path}: hint: {text}");
    }
    for (path, text) in &vague {
        println!("{path}: hint: {text}");
    }
    if summary {
        for (kind, n) in tally(&all) {
            eprintln!("  {:<18}{n}", kind.label());
        }
        let mut names: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &all {
            *names.entry(f.name.as_str()).or_insert(0) += 1;
        }
        let mut top: Vec<_> = names.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let shown: Vec<String> = top
            .iter()
            .take(12)
            .map(|(n, c)| format!("{n}:{c}"))
            .collect();
        eprintln!("  most common: {}", shown.join(" "));
    }
    if let Some((_, first)) = failed.first() {
        eprintln!(
            "not looked for a missing `const` in {} file(s), which are part of no program \
             that compiles; the first: {}:{}:{}: {}",
            failed.len(),
            first.path,
            first.diag.span.line,
            first.diag.span.col,
            first.diag.msg
        );
    }
    if !long.is_empty() || !vague.is_empty() {
        eprintln!(
            "{} hint(s), not in the exit code: {} about size, {} about names",
            long.len() + vague.len(),
            long.len(),
            vague.len()
        );
    }
    eprintln!(
        "{} finding(s) in {} file(s); {unparsed} file(s) did not parse",
        all.len(),
        files.len()
    );
    if all.is_empty() && unparsed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub(crate) fn collect(path: &std::path::Path, out: &mut Vec<String>) -> std::io::Result<()> {
    if path.is_dir() {
        let mut entries: Vec<_> = std::fs::read_dir(path)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        entries.sort();
        for e in entries {
            let hidden = e
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'));
            if !hidden && (e.is_dir() || e.extension().is_some_and(|x| x == "m31")) {
                collect(&e, out)?;
            }
        }
    } else {
        out.push(path.to_string_lossy().into_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str, opts: &Opts) -> Vec<String> {
        let prog = parse(src, "sample").expect("parses");
        lint(&prog, src, opts)
            .into_iter()
            .map(|f| format!("{}:{} {}", f.line, f.col, f.name))
            .collect()
    }

    #[test]
    fn short_locals_and_params_are_reported_with_the_name_column() {
        let src = "int add(int a, int count) {\n    int s = a + count;\n    return s;\n}\n";
        assert_eq!(run(src, &Opts::default()), ["1:13 a", "2:9 s"]);
    }

    #[test]
    fn counting_loops_may_use_i_and_j_but_for_in_may_not() {
        let src = "for (int i in 0 .. 3) {\n    for (int j in 0 .. 3) {\n    }\n}\nList<int> items = [1];\nfor (int i in items) {\n}\n";
        assert_eq!(run(src, &Opts::default()), ["6:10 i"]);
        assert_eq!(
            run(
                src,
                &Opts {
                    strict: true,
                    ..Opts::default()
                }
            )
            .len(),
            3
        );
    }

    #[test]
    fn numeric_x_and_y_and_id_are_allowed_but_strict_drops_them() {
        let src = "type Point {\n    int x;\n    int y;\n    int id;\n}\n";
        assert!(run(src, &Opts::default()).is_empty());
        assert_eq!(
            run(
                src,
                &Opts {
                    strict: true,
                    ..Opts::default()
                }
            )
            .len(),
            3
        );
    }

    #[test]
    fn match_payloads_get_a_type_derived_suggestion() {
        let src = "type Config {\n    int size;\n}\nResult<Config, str> load() {\n    return Result<Config, str>.Ok(Config(size: 1));\n}\nmatch (load()) {\n    case Ok(Config c): {\n    }\n    case Err(str e): {\n    }\n}\n";
        let prog = parse(src, "sample").expect("parses");
        let found = lint(&prog, src, &Opts::default());
        let hints: Vec<_> = found.iter().map(|f| f.suggestion.clone()).collect();
        assert_eq!(
            hints,
            [Some("config".to_string()), Some("error".to_string())]
        );
    }

    #[test]
    fn allow_list_and_abbreviation_table() {
        let src = "int f(int idx, int n) {\n    return idx + n;\n}\n";
        let found = run(src, &Opts::default());
        assert!(found.iter().any(|f| f.ends_with(" idx")));
        let allowed = Opts {
            allow: vec!["n".into(), "idx".into(), "f".into()],
            ..Opts::default()
        };
        assert!(run(src, &allowed).is_empty());
    }

    #[test]
    fn casing_is_checked_per_kind() {
        assert!(is_snake("parse_error") && !is_snake("parseError") && !is_snake("a__b"));
        assert!(is_pascal("ParseError") && !is_pascal("parse_error"));
        assert!(is_screaming("MAX_SIZE") && !is_screaming("MaxSize"));
        assert_eq!(to_snake("HTTPServer"), "http_server");
        assert_eq!(to_snake("parseError"), "parse_error");
        assert_eq!(to_pascal("parse_error"), "ParseError");
    }

    #[test]
    fn seam_names_with_a_double_underscore_prefix_are_exempt() {
        let src = "int __o(int q) {\n    return q;\n}\n";
        let prog = parse(src, "text").expect("parses as stdlib");
        let found = lint(&prog, src, &Opts::default());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "q");
    }

    fn module_name(path: &str, src: &str, opts: &Opts) -> Option<(String, Option<String>)> {
        let prog = parse(src, "sample").expect("parses");
        check_module_name(path, &prog, opts).map(|f| (f.name, f.suggestion))
    }

    const DECLS: &str = "int double_it(int value) {\n    return value + value;\n}\n";

    #[test]
    fn stdlib_names_are_lowercase_one_word() {
        let o = Opts::default();
        for ok in [
            "lib/io.m31",
            "lib/crypto/sha256.m31",
            "./lib/crypto/chacha20poly1305.m31",
        ] {
            assert_eq!(module_name(ok, DECLS, &o), None, "{ok}");
        }
        assert_eq!(
            module_name("lib/my_mod.m31", DECLS, &o),
            Some(("my_mod".into(), Some("mymod".into())))
        );
        assert_eq!(
            module_name("lib/Sha256.m31", DECLS, &o),
            Some(("Sha256".into(), Some("sha256".into())))
        );
        // the compiler-internal seam files keep their `__` prefix
        assert_eq!(module_name("lib/__floatfmt.m31", DECLS, &o), None);
    }

    #[test]
    fn other_modules_need_a_prefix_and_a_descriptive_part() {
        let o = Opts::default();
        for ok in [
            "TUI_text.m31",
            "app/GIT_refs.m31",
            "MD_blocks.m31",
            "A1_b2_c.m31",
        ] {
            assert_eq!(module_name(ok, DECLS, &o), None, "{ok}");
        }
        assert_eq!(
            module_name("git_refs.m31", DECLS, &o),
            Some(("git_refs".into(), Some("GIT_refs".into())))
        );
        assert_eq!(
            module_name("TUI_Text.m31", DECLS, &o),
            Some(("TUI_Text".into(), Some("TUI_text".into())))
        );
        // not derivable: no way to know the prefix or the descriptive part
        for bad in ["tuitext", "text", "Text", "TUI", "TUI_", "TuiText"] {
            let path = format!("{bad}.m31");
            assert_eq!(
                module_name(&path, DECLS, &o),
                Some((bad.into(), None)),
                "{bad}"
            );
        }
        let prog = parse(DECLS, "sample").expect("parses");
        let f = check_module_name("tuitext.m31", &prog, &o).expect("flagged");
        assert_eq!((f.line, f.col, f.kind), (1, 1, Kind::ModuleName));
        assert!(f.reason.contains("needs a PREFIX_ and a descriptive part"));
    }

    #[test]
    fn entry_points_and_non_module_directories_are_exempt() {
        let o = Opts::default();
        // statements at the top level make a file the program
        assert_eq!(module_name("server.m31", "int a = 1;\n", &o), None);
        assert_eq!(module_name("main.m31", DECLS, &o), None);
        for dir in ["tests", "corpus", "scripts", "docs"] {
            let path = format!("repo/{dir}/helper.m31");
            assert_eq!(module_name(&path, DECLS, &o), None, "{dir}");
        }
        assert!(module_name("repo/helper.m31", DECLS, &o).is_some());
    }

    #[test]
    fn module_name_follows_allow_and_ignores_strict() {
        let allowed = Opts {
            allow: vec!["tuitext".into()],
            ..Opts::default()
        };
        assert_eq!(module_name("tuitext.m31", DECLS, &allowed), None);
        let strict = Opts {
            strict: true,
            ..Opts::default()
        };
        assert_eq!(module_name("TUI_text.m31", DECLS, &strict), None);
        assert!(module_name("tuitext.m31", DECLS, &strict).is_some());
    }

    fn kinds(src: &str, opts: &Opts) -> Vec<(String, Kind, Option<String>)> {
        let prog = parse(src, "sample").expect("parses");
        lint(&prog, src, opts)
            .into_iter()
            .map(|f| (f.name, f.kind, f.suggestion))
            .collect()
    }

    #[test]
    fn new_table_entries_are_abbreviations() {
        for (short, full) in [
            ("cols", "columns"),
            ("vis", "visible"),
            ("sym", "symbol"),
            ("sty", "style"),
            ("wid", "width"),
            ("keyw", "keyword"),
            ("rel", "relative"),
            ("hdr", "header"),
            ("oid", "object_id"),
            ("nid", "node_id"),
            ("segs", "segments"),
            ("pat", "pattern"),
            ("rep", "replacement"),
            ("hay", "haystack"),
        ] {
            let src = format!("int use_it(int {short}) {{\n    return {short};\n}}\n");
            assert_eq!(
                kinds(&src, &Opts::default()),
                [(short.to_string(), Kind::Param, Some(full.to_string()))]
            );
        }
    }

    #[test]
    fn any_segment_of_a_name_may_be_an_abbreviation() {
        let src = "type Frame {\n    int header_len;\n    int base_off;\n    int end;\n}\nint read_it(int msg_buf, int hex_val) {\n    int src_dst_len = msg_buf + hex_val;\n    return src_dst_len;\n}\n";
        let found = kinds(src, &Opts::default());
        let got: Vec<_> = found
            .iter()
            .map(|(n, k, s)| (n.as_str(), *k, s.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(
            got,
            [
                ("header_len", Kind::Field, "header_length"),
                ("msg_buf", Kind::Param, "message_buffer"),
                ("hex_val", Kind::Param, "hex_value"),
                ("src_dst_len", Kind::Local, "source_destination_length"),
            ]
        );
    }

    #[test]
    fn segment_rule_matches_whole_segments_and_honours_allow() {
        // `length`, `bufferize`, `plan` and `repeat` contain table entries
        // as substrings only; `off`, `end`, `on`, `of` and `by` are words.
        let src = "int plan_it(int bufferize, int repeat_by, int base_off, int on_end) {\n    return bufferize;\n}\n";
        assert!(kinds(src, &Opts::default()).is_empty());
        let src = "int use_it(int header_len) {\n    return header_len;\n}\n";
        assert_eq!(kinds(src, &Opts::default()).len(), 1);
        let allowed = Opts {
            allow: vec!["header_len".into()],
            ..Opts::default()
        };
        assert!(kinds(src, &allowed).is_empty());
    }

    #[test]
    fn functions_and_constants_get_the_segment_rule_but_types_do_not() {
        let src = "const int MAX_LEN = 4;\nconst int LIMIT = 4;\ntype Msg_Buf {\n    int size;\n}\ntype Args {\n    int size;\n}\nint Args.read_buf() {\n    return 1;\n}\nint parse_hdr() {\n    return 1;\n}\n";
        let got: Vec<_> = kinds(src, &Opts::default())
            .into_iter()
            .map(|(n, k, s)| (n, k, s.unwrap_or_default()))
            .collect();
        let want = |n: &str, k, s: &str| (n.to_string(), k, s.to_string());
        // `Msg_Buf` is not PascalCase, but that is the casing rule's finding
        // (a type) and not an abbreviation finding.
        assert!(got.contains(&want("MAX_LEN", Kind::Const, "MAX_LENGTH")));
        assert!(got.contains(&want("parse_hdr", Kind::Function, "parse_header")));
        assert!(got.contains(&want("read_buf", Kind::Function, "read_buffer")));
        assert!(!got.iter().any(|(n, _, _)| n == "LIMIT" || n == "Args"));
        let types: Vec<_> = got.iter().filter(|(_, k, _)| *k == Kind::Type).collect();
        assert_eq!(types.len(), 1);
        assert_eq!(types[0].2, "MsgBuf");
    }

    #[test]
    fn module_qualified_uses_of_args_are_not_declarations() {
        let src = "import args;\nint run_it() {\n    int count = args.count();\n    List<str> rest = args.rest();\n    return count + rest.size();\n}\n";
        assert!(kinds(src, &Opts::default()).is_empty());
    }

    #[test]
    fn bool_values_and_functions_need_a_question_prefix() {
        let src = "type Cell {\n    bool dirty;\n    bool is_empty;\n    bool can_wrap;\n    int count;\n}\nbool visible(bool done, bool has_more, bool should_stop, bool did_fail, bool was_hit, bool needs_ink, bool will_run, int amount) {\n    bool found = done;\n    bool is_last = found;\n    return is_last;\n}\n";
        let got: Vec<_> = kinds(src, &Opts::default())
            .into_iter()
            .map(|(n, k, s)| (n, k, s.unwrap_or_default()))
            .collect();
        let b = |n: &str| (n.to_string(), Kind::BooleanName, format!("is_{n}"));
        assert_eq!(got, [b("dirty"), b("visible"), b("done"), b("found")]);
    }

    #[test]
    fn boolean_rule_exemptions_and_non_bool_types() {
        // eq/ok are function words, main is the entry, contains is what a
        // built-in collection answers, --allow is honoured,
        // and only the exact type `bool` counts: a List<bool> or an int is
        // not a yes/no answer.
        let src = "bool eq(int left, int right) {\n    return left == right;\n}\nbool ok(int code) {\n    return code == 0;\n}\nbool main() {\n    return true;\n}\nbool contains(int wanted) {\n    return wanted == 1;\n}\nbool enabled(List<bool> flags, int mask) {\n    return true;\n}\nint flag_count(int total) {\n    return total;\n}\n";
        let got = kinds(src, &Opts::default());
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "enabled");
        let allowed = Opts {
            allow: vec!["enabled".into()],
            ..Opts::default()
        };
        assert!(kinds(src, &allowed).is_empty());
        // strict drops the function words, as it does for the length rule:
        // `eq` is then too short, which is the one finding it gets
        let strict = Opts {
            strict: true,
            ..Opts::default()
        };
        assert!(kinds(src, &strict).iter().any(|(n, _, _)| n == "eq"));
    }

    #[test]
    fn a_bad_name_gets_one_finding_not_two() {
        // `ok` as a bool parameter is too short; it is not also a boolean
        // name. `done_buf` is an abbreviation and not also a boolean name.
        let src = "int use_it(bool ok, bool done_buf) {\n    return 1;\n}\n";
        let got = kinds(src, &Opts::default());
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|(_, k, _)| *k == Kind::Param));
    }

    #[test]
    fn boolean_prefixes_need_the_underscore() {
        // `island` starts with `is` and `hash` with `has`, but neither says
        // `is_`/`has_`.
        let src = "int use_it(bool island, bool hash) {\n    return 1;\n}\n";
        assert_eq!(kinds(src, &Opts::default()).len(), 2);
    }

    // ---- the comment rule -------------------------------------------------

    fn comment_findings(src: &str) -> Vec<String> {
        let prog = parse(src, "sample").expect("parses");
        lint(&prog, src, &Opts::default())
            .into_iter()
            .filter(|f| f.kind == Kind::CommentBlock)
            .map(|f| format!("{}:{} {}", f.line, f.col, f.suggestion.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn a_run_of_line_comments_is_a_finding_and_one_line_is_not() {
        assert!(comment_findings("// one\nint answer = 1;\n").is_empty());
        assert_eq!(
            comment_findings("// one\n// two\nint answer = 1;\n"),
            ["1:1 /** ... */"]
        );
        assert_eq!(
            comment_findings("int answer = 1;\n// one\n// two\nprint(answer);\n"),
            ["2:1 /* ... */"]
        );
        assert_eq!(
            comment_findings("/// one\n/// two\nint answer = 1;\n"),
            ["1:1 /** ... */"]
        );
    }

    #[test]
    fn trailing_dividers_blank_lines_and_indent_changes_end_a_run() {
        // trailing comments never count, even stacked under a line of code
        assert!(comment_findings("int a_b = 1;  // x\n// y\nint c_d = 2;  // z\n").is_empty());
        // a divider is its own line, and so is what follows it
        assert!(comment_findings("// ---- parts ----\n// text\nint answer = 1;\n").is_empty());
        assert!(comment_findings("// ==== a\n// ---- b\nint answer = 1;\n").is_empty());
        // a blank line, a different indent, `//` against `///`
        assert!(comment_findings("// a\n\n// b\nint answer = 1;\n").is_empty());
        assert!(comment_findings("// a\n/// b\nint answer = 1;\n").is_empty());
        let src = "void work() {\n    int value = 1;\n    // a\n  // b\n}\n";
        assert!(comment_findings(src).is_empty());
        // a block comment is already what is asked for
        assert!(comment_findings("/* a\n * b */\nint answer = 1;\n").is_empty());
    }

    #[test]
    fn markdown_rules_and_headings_in_a_docstring_are_text_not_dividers() {
        let src = "/// intro\n///\n/// ### Heading\n///\n/// ---\n/// text\nint answer = 1;\n";
        assert_eq!(comment_findings(src).len(), 1);
        assert_eq!(
            fix_comments(src),
            "/** intro\n *\n * ### Heading\n *\n * ---\n * text */\nint answer = 1;\n"
        );
        // but a `//` divider is layout
        assert!(comment_findings("// ### one\n// two\nint answer = 1;\n").len() == 1);
    }

    #[test]
    fn fix_turns_a_run_into_one_block_line_for_line() {
        let src = "// a\n// b\n//\n// c\nint answer = 1;\n";
        assert_eq!(
            fix_comments(src),
            "/* a\n * b\n *\n * c */\nint answer = 1;\n"
        );
        let doc = "/// a\n/// b\nint answer = 1;\n";
        assert_eq!(fix_comments(doc), "/** a\n * b */\nint answer = 1;\n");
        // indentation, CRLF, text with no space after the slashes
        let nested = "void work() {\r\n    //x\r\n    //  y\r\n}\r\n";
        assert_eq!(
            fix_comments(nested),
            "void work() {\r\n    /* x\r\n     *  y */\r\n}\r\n"
        );
        // a first line that starts with `*` must not open a doc comment
        assert_eq!(
            fix_comments("//* a\n// b\nint answer = 1;\n"),
            "/* * a\n * b */\nint answer = 1;\n"
        );
    }

    #[test]
    fn fix_leaves_a_closer_dividers_and_single_lines_alone_and_is_idempotent() {
        let src = "// has */ in it\n// second\nint answer = 1;\n";
        assert_eq!(fix_comments(src), src);
        assert_eq!(comment_findings(src).len(), 1);
        let divided = "// ---- x ----\n// text\n// ====\nint answer = 1;\n";
        assert_eq!(fix_comments(divided), divided);
        let once = fix_comments("// a\n// b\nint answer = 1;\n");
        assert_eq!(fix_comments(&once), once);
        assert!(comment_findings(&once).is_empty());
    }

    #[test]
    fn a_doc_run_and_its_fix_say_the_same_text() {
        use crate::front::lexer::Lexer;
        let run = "/// a\n///   b\n///\n/// c\nint answer = 1;\n";
        let text = |s: &str| {
            Lexer::new(s).tokenize().unwrap()[0]
                .doc
                .clone()
                .map(|d| d.text)
        };
        assert_eq!(text(run), text(&fix_comments(run)));
    }
}
