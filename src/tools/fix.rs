//! `m31c -fmt --fix`: write `const` before the parameters and methods that could
//! say it.
//!
//! A parameter could say `const` when the function never changes what it
//! leads to, does not keep it and does not return it (src/middle/views.rs,
//! `missing`). That is a question about the whole program a file is part of,
//! so unlike the formatter this loads what the file imports.
//!
//! The answer does not depend on the marks that are there already, so a
//! second run finds nothing more.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::front::diag::Span;
use crate::middle::views::{missing, Missing};
use crate::resolve::{modules, stdlib};

/// The parameters and methods of each file that could say `const`. A file that is not
/// part of any program that compiles gives an error.
pub type Found = BTreeMap<PathBuf, Vec<Missing>>;

pub fn const_params(files: &[PathBuf]) -> Result<Found, modules::Located> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let wanted: HashMap<PathBuf, &PathBuf> = files.iter().map(|f| (real(f), f)).collect();
    let mut found = Found::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    // Files of the standard library: as they are on disk, all in one program.
    let lib: BTreeMap<&str, &PathBuf> = files
        .iter()
        .filter_map(|f| Some((lib_module(f)?, f)))
        .collect();
    if !lib.is_empty() {
        let mut entry = String::from("print(1.5);\nprint(\"a\".chars().size());\n");
        for (module, file) in &lib {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            stdlib::replace(module, text);
            if let Some(path) = stdlib::path_of(module) {
                entry.insert_str(0, &format!("import {path};\n"));
            }
        }
        for (module, list) in of_program("<fix>", Some(&entry))?.1 {
            if let Some(file) = lib.get(module.as_str()) {
                found.insert((*file).clone(), list);
            }
        }
        seen.extend(lib.values().map(|f| real(f)));
    }

    // The rest: a file is looked at in the first program that has it. Those
    // at the top of the tree come first, since that is where imports start.
    let mut order: Vec<&PathBuf> = files.iter().collect();
    order.sort_by_key(|f| (f.components().count(), *f));
    let mut failed = Vec::new();
    for f in order {
        if seen.contains(&real(f)) {
            continue;
        }
        let (paths, mut lists) = match of_program(&f.to_string_lossy(), None) {
            Ok(x) => x,
            Err(e) => {
                failed.push((real(f), e));
                continue;
            }
        };
        for (module, path) in paths {
            let path = real(Path::new(&path));
            let Some(file) = wanted.get(&path) else {
                continue;
            };
            if seen.insert(path) {
                let list = lists.remove(&module).unwrap_or_default();
                found.insert((*file).clone(), list);
            }
        }
    }
    match failed.into_iter().find(|(f, _)| !seen.contains(f)) {
        Some((_, e)) => Err(e),
        None => Ok(found),
    }
}

/// The files of a program by module, and what is missing in each module.
type OfProgram = (HashMap<String, String>, HashMap<String, Vec<Missing>>);

fn of_program(entry: &str, text: Option<&str>) -> Result<OfProgram, modules::Located> {
    let loaded = modules::load_text(entry, text)?;
    let m =
        crate::checked_stage(loaded.program).map_err(|d| crate::locate(d, &loaded.paths, entry))?;
    let mut lists: HashMap<String, Vec<Missing>> = HashMap::new();
    for x in missing(&m) {
        lists.entry(x.module.clone()).or_default().push(x);
    }
    Ok((loaded.paths, lists))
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
