//! `const` in the source: what could say it and does not. `m31c -lint` reports
//! it and `m31c -fmt --fix` writes it.
//!
//! A parameter could say `const` when the function never changes what it
//! leads to, does not keep it and does not return it, and when no call would
//! need a lock for it (src/middle/views.rs, `missing`). That is a question
//! about the whole program a file is part of, so unlike the formatter and the
//! other findings of the linter this loads what the file imports.
//!
//! Once it is written a second run finds nothing more.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::front::diag::Span;
use crate::middle::views::{Missing, Place};
use crate::resolve::{modules, stdlib};

/// What each file could say.
pub type Found = BTreeMap<PathBuf, Vec<Missing>>;

/// A file, a line and a column.
type At = (PathBuf, u32, u32);

/// One program, from the file where it starts.
struct Entry {
    path: String,
    text: Option<String>,
    /// What it could say in the files asked about, by file.
    lists: HashMap<PathBuf, Vec<Missing>>,
}

/// The parameters and methods of each file that could say `const`, and the
/// files that are part of no program that compiles, with the reason.
///
/// A file can be part of several of the programs: a library and the tests of
/// it. If one of them would need a lock, the place is left out for all.
pub fn const_params(files: &[PathBuf]) -> (Found, Vec<(PathBuf, modules::Located)>) {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let wanted: HashMap<PathBuf, &PathBuf> = files.iter().map(|f| (real(f), f)).collect();
    let mut entries: Vec<Entry> = Vec::new();
    let mut failed = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut not: HashSet<At> = HashSet::new();

    // Files of the standard library: as they are on disk, all in one program.
    let lib: BTreeMap<&str, PathBuf> = (files.iter())
        .filter_map(|f| Some((lib_module(f)?, real(f))))
        .collect();
    if !lib.is_empty() {
        let mut text = String::from("print(1.5);\nprint(\"a\".chars().size());\n");
        for (module, file) in &lib {
            stdlib::replace(module, std::fs::read_to_string(file).unwrap_or_default());
            if let Some(path) = stdlib::path_of(module) {
                text.insert_str(0, &format!("import {path};\n"));
            }
        }
        let mut entry = Entry {
            path: "<fix>".to_string(),
            text: Some(text),
            lists: HashMap::new(),
        };
        let file_of = |module: &str, _: &str| lib.get(module).cloned();
        match entry.ask(&file_of, &mut not) {
            Ok(()) => entries.push(entry),
            Err(e) => failed.extend(lib.values().map(|f| (f.clone(), e.clone()))),
        }
        seen.extend(lib.values().cloned());
    }

    // The rest: a file is looked at in the first program that has it. Those
    // at the top of the tree come first, since that is where imports start.
    let file_of = |_: &str, path: &str| {
        let path = real(Path::new(path));
        wanted.contains_key(&path).then_some(path)
    };
    let mut order: Vec<&PathBuf> = files.iter().collect();
    order.sort_by_key(|f| (f.components().count(), *f));
    for f in order {
        if seen.contains(&real(f)) {
            continue;
        }
        let mut entry = Entry {
            path: f.to_string_lossy().into_owned(),
            text: None,
            lists: HashMap::new(),
        };
        match entry.ask(&file_of, &mut not) {
            Ok(()) => {
                seen.extend(entry.lists.keys().cloned());
                entries.push(entry);
            }
            Err(e) => failed.push((real(f), e)),
        }
    }

    // What one program rules out can need a lock for something else in
    // another that has the same file.
    while let Some(entry) = entries.iter_mut().find(|e| e.says_one_of(&not)) {
        if entry.ask(&file_of, &mut not).is_err() {
            break; // a file has changed in between
        }
    }

    let mut found = Found::new();
    for entry in entries {
        for (file, list) in entry.lists {
            if let Some(file) = wanted.get(&file) {
                found.entry((*file).clone()).or_insert(list);
            }
        }
    }
    failed.retain(|(f, _)| lib.values().any(|l| l == f) || !seen.contains(f));
    (found, failed)
}

impl Entry {
    /// Ask what the program could say, but for the places in `not`, and add
    /// those to them that need a lock here. `file_of` gives the file asked
    /// about, if any, for a module and the path it was loaded from.
    fn ask(
        &mut self,
        file_of: &dyn Fn(&str, &str) -> Option<PathBuf>,
        not: &mut HashSet<At>,
    ) -> Result<(), modules::Located> {
        let loaded = modules::load_text(&self.path, self.text.as_deref())?;
        let files: HashMap<&str, PathBuf> = (loaded.paths.iter())
            .filter_map(|(module, path)| Some((module.as_str(), file_of(module, path)?)))
            .collect();
        let mut places: HashSet<Place> = HashSet::new();
        for (module, file) in &files {
            let here = not.iter().filter(|(f, ..)| f == file);
            places.extend(here.map(|(_, line, col)| (module.to_string(), *line, *col)));
        }
        let all = crate::missing_const(loaded.program, &places)
            .map_err(|d| crate::locate(d, &loaded.paths, &self.path))?;
        self.lists = files.values().map(|f| (f.clone(), Vec::new())).collect();
        for x in all {
            let Some(file) = files.get(x.module.as_str()) else {
                continue;
            };
            if x.locks {
                not.insert((file.clone(), x.span.line, x.span.col));
            } else {
                self.lists.entry(file.clone()).or_default().push(x);
            }
        }
        Ok(())
    }

    fn says_one_of(&self, not: &HashSet<At>) -> bool {
        self.lists.iter().any(|(file, list)| {
            (list.iter()).any(|x| not.contains(&(file.clone(), x.span.line, x.span.col)))
        })
    }
}

/// The module of the standard library a file is, by where it lies:
/// `.../lib/crypto/sha256.m31` is `sha256`.
fn lib_module(file: &Path) -> Option<&'static str> {
    stdlib::all().into_iter().find_map(|(path, name)| {
        let rel = format!("lib/{}.m31", path.replace('.', "/"));
        file.ends_with(rel).then_some(name)
    })
}

/// `src` with `const ` written at each place.
pub fn insert(src: &str, at: &[Missing]) -> String {
    let places: BTreeSet<(u32, u32)> = at
        .iter()
        .map(|m| {
            let Span { line, col } = m.span;
            (line, col)
        })
        .collect();
    let mut out = String::with_capacity(src.len() + 6 * places.len());
    for (n, line) in src.split_inclusive('\n').enumerate() {
        for (k, c) in line.chars().enumerate() {
            if places.contains(&(n as u32 + 1, k as u32 + 1)) {
                out.push_str("const ");
            }
            out.push(c);
        }
    }
    out
}
