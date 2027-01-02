//! `const` parameters and the receivers of `const` methods: deep read-only
//! views (docs/const-decision.md).
//!
//! Two promises, kept here on the IR as the lowering leaves it:
//!
//!   - **The function changes nothing through a view**, does not store it
//!     where something could be changed later, and does not return it
//!     (`check`). The lowering refuses what it can see while it reads the
//!     function; this looks through locals, calls and lambdas, with the
//!     answers of src/middle/keeps.rs.
//!   - **Nobody else changes it during the call.** Everything a function can
//!     change is reached through one of its arguments, since there are no
//!     global variables and another thread shares nothing. So only another
//!     argument can be a second name for a part of the view. Where that
//!     cannot be ruled out, `lock` puts the argument under the deep lock of a
//!     `const` block for the length of the call, and a write through the
//!     second name traps.
//!
//! A `const` local is such a view as well where nothing that runs after its
//! binding can change what it sees (`view_locals`), and a copy otherwise.
//!
//! Every pass after this one, and the lowering itself (`frozen_place`), then
//! reads through a view without holding or checking anything.
//!
//! `drop_checks` is the other half of the same idea: a store into an object
//! tests the lock only if an object of that type can be locked at all.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::hoist;
use super::ir::{
    without_arena, Block, BlockId, Func, Inst, IrTy, Module, ParamSource, Rt, Source, Term, Value,
};
use super::keeps::{
    changes_first, made_here, makes_piece, prim_writes, unknown, Fate, Keeps, Made,
};
use super::loops::{loop_headers, natural_loop, predecessors, Doms};
use super::reach::{Set, Types};
use crate::front::ast::bare;
use crate::front::diag::{Diag, Span};

/// A lock the compiler put around a call, for `-v`.
#[derive(Debug, Clone)]
pub struct Lock {
    pub module: String,
    pub span: Span,
    pub callee: String,
    pub what: String,
    pub in_loop: bool,
}

/// Whether any function of the program has a view, or a `const` local that
/// could be one.
fn any(m: &Module) -> bool {
    let snapshot = |i: &Inst| matches!(i, Inst::Call { func, .. } if func == "rt_snapshot");
    m.funcs.iter().any(|f| {
        !f.frozen_params.is_empty() || f.blocks.iter().flat_map(|b| &b.insts).any(snapshot)
    })
}

/// Everything `const` asks of a program once it is lowered. The inner error
/// names value enums the lowering has to make objects (`lock`). With `ask`,
/// also what could say `const` and does not, those places aside (`missing`).
pub fn settle(
    m: &mut Module,
    ask: Option<&HashSet<Place>>,
) -> Result<Result<(), BTreeSet<String>>, Diag> {
    let types = Types::of(m, false);
    front(m, &types);
    if let Some(not) = ask {
        m.missing = missing(m, not);
    }
    if !any(m) {
        drop_checks(m, &types, None);
        return Ok(Ok(()));
    }
    let keeps = Keeps::views(m, &types, &[]);
    check(m, &types, &keeps)?;
    view_locals(m, &types, &keeps);
    match lock(m, &types, &keeps) {
        Ok(locks) => m.locks = locks,
        Err(names) => return Ok(Err(names)),
    }
    drop_checks(m, &types, Some(&keeps));
    Ok(Ok(()))
}

/// A view may be put into an object the function makes itself: keeps.rs
/// follows that object, and says so if the view leaves with it.
fn breaks(f: Fate) -> bool {
    writes(f) || f.kept() || f.kept_inside() || f.returned_inside()
}

/// A write the function makes, not one a destructor may make: the view keeps
/// alive what it leads to, so releasing a reference to a part of it is never
/// the last release.
fn writes(f: Fate) -> bool {
    f.changed() || f.changed_inside() || f.changed_by_call()
}

/// Refuse a function that breaks the promise of one of its views.
fn check(m: &Module, types: &Types, keeps: &Keeps) -> Result<(), Diag> {
    for (fi, f) in m.funcs.iter().enumerate() {
        for v in &f.frozen_params {
            if types.can_change(f.ty_of(*v)) && breaks(keeps.at(fi, *v)) {
                return Err(Blame::new(m, types, keeps, fi, *v).diag());
            }
        }
    }
    if let Some((fi, p)) = changed_operands(m, types, keeps).first().copied() {
        let s = &m.sources[fi];
        return Err(Diag::new(
            s.params[p].span,
            format!(
                "{}, and this method changes its other operand, which can be \
                 the same object; a comparison changes neither",
                s.params[p].name
            ),
        )
        .in_module(&s.module));
    }
    Ok(())
}

/// The views, as function and parameter, of a `cmp`, `hash` or `eq` that
/// changes its other operand. The runtime calls these itself, and locks
/// nothing.
fn changed_operands(m: &Module, types: &Types, keeps: &Keeps) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for t in &m.types {
        for name in [&t.cmp, &t.hash, &t.eq].into_iter().flatten() {
            let Some(fi) = m.funcs.iter().position(|f| f.name == *name) else {
                continue;
            };
            let f = &m.funcs[fi];
            for (k, v) in f.params.iter().enumerate() {
                let changed = f.frozen_params.contains(v)
                    && f.params.iter().any(|p| {
                        p != v
                            && types.meet(&types.reach(f.ty_of(*p)), &types.reach(f.ty_of(*v)))
                            && (writes(keeps.at(fi, *p)) || keeps.at(fi, *p).changed_by_drop())
                    });
                if changed {
                    out.push((fi, k));
                }
            }
        }
    }
    out
}

/// Finds the line that breaks a view's promise, for the diagnostic.
struct Blame<'a> {
    m: &'a Module,
    types: &'a Types,
    keeps: &'a Keeps,
    index: HashMap<&'a str, usize>,
    fi: usize,
    view: Value,
    /// Values that are the view or a part of it (true), and values that hold
    /// a part of it and may be changed themselves (false).
    part: HashMap<Value, bool>,
    made: Vec<Made>,
}

impl<'a> Blame<'a> {
    fn new(m: &'a Module, types: &'a Types, keeps: &'a Keeps, fi: usize, view: Value) -> Self {
        let index = m.funcs.iter().enumerate();
        let mut b = Blame {
            m,
            types,
            keeps,
            index: index.map(|(i, f)| (f.name.as_str(), i)).collect(),
            fi,
            view,
            part: HashMap::from([(view, true)]),
            made: made_here(m, &m.funcs[fi]),
        };
        b.spread();
        b
    }

    fn func(&self) -> &'a Func {
        &self.m.funcs[self.fi]
    }

    /// Whether the function did not make the object itself.
    fn elsewhere(&self, obj: &Value) -> bool {
        self.made[obj.0 as usize] == Made::Elsewhere
    }

    fn mark(&mut self, v: Value, part: bool) -> bool {
        if !self.types.can_change(self.func().ty_of(v)) {
            return false;
        }
        let old = self
            .part
            .insert(v, part || self.part.get(&v) == Some(&true));
        old != self.part.get(&v).copied()
    }

    /// What a call does with argument `i`.
    fn fate(&self, i: &Inst, arg: usize) -> Option<Fate> {
        match i {
            Inst::CallIface { slot, .. } => Some(self.keeps.slot(*slot as usize, arg)),
            Inst::Call { func, .. } if self.index.contains_key(func.as_str()) => {
                Some(self.keeps.param(func, arg))
            }
            _ => None,
        }
    }

    fn spread(&mut self) {
        let f = self.func();
        loop {
            let mut grew = false;
            for b in &f.blocks {
                for i in &b.insts {
                    match i {
                        Inst::LoadField { dst, obj, .. } | Inst::EnumPayload { dst, obj, .. }
                            if self.part.contains_key(obj) =>
                        {
                            grew |= self.mark(*dst, true);
                        }
                        Inst::ToIface { dst, src } => {
                            if let Some(p) = self.part.get(src).copied() {
                                grew |= self.mark(*dst, p);
                            }
                        }
                        Inst::EnumClone { dst, src, .. } if self.part.contains_key(src) => {
                            grew |= self.mark(*dst, false);
                        }
                        Inst::EnumPack { dst, args, .. }
                            if args.iter().any(|a| self.part.contains_key(a)) =>
                        {
                            grew |= self.mark(*dst, false);
                        }
                        Inst::StoreField { obj, val, .. }
                            if !self.elsewhere(obj) && self.part.contains_key(val) =>
                        {
                            grew |= self.mark(*obj, false);
                        }
                        Inst::Call { dst, args, func } if func.as_str() != "rt_snapshot" => {
                            let (func, args) = without_arena(func, args);
                            for (k, a) in args.iter().enumerate() {
                                if !self.part.contains_key(a) {
                                    continue;
                                }
                                let put = k > 0
                                    && changes_first(func)
                                    && !func.starts_with("rt_bytes_")
                                    && !self.elsewhere(&args[0]);
                                if put {
                                    grew |= self.mark(args[0], false);
                                }
                                let Some(dst) = dst else { continue };
                                match self.fate(i, k) {
                                    Some(fate) if fate.returned_inside() => {
                                        let (d, a) = (f.ty_of(*dst), f.ty_of(*a));
                                        let same = self
                                            .types
                                            .meet(&self.types.held(d), &self.types.reach(a));
                                        grew |= self.mark(*dst, same);
                                    }
                                    Some(_) => {}
                                    None => {
                                        let read = matches!(
                                            func,
                                            "rt_index_get"
                                                | "rt_map_get"
                                                | "rt_map_key_at"
                                                | "rt_map_val_at"
                                                | "rt_flat_at"
                                        );
                                        let copy = matches!(
                                            func,
                                            "rt_clone"
                                                | "rt_seq_clone"
                                                | "rt_map_clone"
                                                | "rt_map_values"
                                                | "rt_map_keys"
                                                | "rt_seq_slice"
                                                | "rt_flat_slice"
                                                | "rt_array_new"
                                                | "rt_list_repeat"
                                        );
                                        if read || copy || (makes_piece(func) && k == 0) {
                                            grew |= self.mark(*dst, read);
                                        }
                                    }
                                }
                            }
                        }
                        Inst::CallIface {
                            dst: Some(dst),
                            args,
                            ..
                        } => {
                            for (k, a) in args.iter().enumerate() {
                                if self.part.contains_key(a)
                                    && self.fate(i, k).is_some_and(|x| x.returned_inside())
                                {
                                    grew |= self.mark(*dst, true);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                for (to, args) in edges(&b.term) {
                    for (p, a) in f.block(to).params.iter().zip(args) {
                        if let Some(part) = self.part.get(a).copied() {
                            grew |= self.mark(*p, part);
                        }
                    }
                }
            }
            if !grew {
                return;
            }
        }
    }

    /// Why this instruction breaks the promise, if it does.
    fn reason(&self, i: &Inst) -> Option<String> {
        let within = |v: &Value| self.part.contains_key(v);
        let is_part = |v: &Value| self.part.get(v) == Some(&true);
        let changes = || "and this changes it".to_string();
        let stores = || "and this stores it where it could be changed later".to_string();
        match i {
            Inst::StoreField { obj, .. } if is_part(obj) => Some(changes()),
            Inst::StoreField { obj, val, .. } if within(val) && self.elsewhere(obj) => {
                Some(stores())
            }
            Inst::Spawn { args, .. } if args.iter().any(within) => {
                Some("and this hands it to another thread".to_string())
            }
            Inst::Call { args, .. } | Inst::CallIface { args, .. } => {
                for (k, a) in args.iter().enumerate().filter(|(_, a)| within(a)) {
                    if let Some(fate) = self.fate(i, k) {
                        let name = self.callee(i);
                        let (own, inside) = (fate.changed(), fate.changed_inside());
                        if (own && is_part(a)) || inside || fate.changed_by_call() {
                            return Some(format!("and `{name}` may change what it is given here"));
                        }
                        if fate.kept() || fate.kept_inside() {
                            return Some(format!("and `{name}` may keep what it is given here"));
                        }
                        continue;
                    }
                    let Inst::Call { func, .. } = i else { continue };
                    if k == 0 && changes_first(func) {
                        if is_part(a) {
                            return Some(changes());
                        }
                        continue;
                    }
                    if changes_first(func) && k > 0 {
                        // `bytes.extend` copies what it is given.
                        if !func.starts_with("rt_bytes_") && self.elsewhere(&args[0]) {
                            return Some(stores());
                        }
                        continue;
                    }
                    let prim = self.m.prim_targets.contains(func);
                    let native = self.m.natives.contains_key(func);
                    if prim || native {
                        if prim_writes(func).is_none_or(|w| w.contains(&k)) {
                            return Some("and this writes into it".to_string());
                        }
                        continue;
                    }
                    if func == "rt_chan_send" {
                        return Some(stores());
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn callee(&self, i: &Inst) -> String {
        match i {
            Inst::CallIface { name, .. } => name.clone(),
            Inst::Call { func, .. } => called(func),
            _ => String::new(),
        }
    }

    fn diag(&self) -> Diag {
        let f = self.func();
        let src = &self.m.sources[self.fi];
        let p = f.params.iter().position(|p| *p == self.view);
        let p = &src.params[p.expect("a view is a parameter")];
        let mut found: Option<(Span, String)> = None;
        let mut see = |at: Span, why: String| {
            let first = found
                .as_ref()
                .is_none_or(|(s, _)| (at.line, at.col) < (s.line, s.col));
            if first {
                found = Some((at, why));
            }
        };
        for (b, block) in f.blocks.iter().enumerate() {
            for (k, i) in block.insts.iter().enumerate() {
                if let Some(why) = self.reason(i) {
                    see(src.insts[b][k], why);
                }
            }
            if let Term::Ret { val: Some(v) } = &block.term {
                if self.part.contains_key(v) {
                    see(
                        src.terms[b],
                        "and this returns it, or a part of it, to a caller that could \
                         change it; return a `clone`"
                            .to_string(),
                    );
                }
            }
        }
        let (at, why) = found.unwrap_or_else(|| {
            let why = "and the function may change it, keep it or return it";
            (p.span, why.to_string())
        });
        Diag::new(at, format!("{}, a deep read-only view, {why}", p.name)).in_module(&src.module)
    }
}

fn edges(t: &Term) -> Vec<(super::ir::BlockId, &Vec<Value>)> {
    match t {
        Term::Jump { to, args } => vec![(*to, args)],
        Term::Brif {
            then,
            then_args,
            els,
            els_args,
            ..
        } => vec![(*then, then_args), (*els, els_args)],
        Term::Ret { .. } => Vec::new(),
    }
}

/// A function as a reader calls it: `f` for `lib#f`, `Box.get` for
/// `lib#Box.get`, and without the types of an instantiation.
pub fn called(func: &str) -> String {
    let plain = |s: &str| s.split('$').next().unwrap_or(s).to_string();
    match func.split_once('.') {
        Some((t, name)) => format!("{}.{}", plain(bare(t)), plain(name)),
        None => plain(bare(func)),
    }
}

/// The types of the objects each function may write to, by itself or in what
/// it calls, other than the objects it makes.
pub(super) struct Written {
    by_func: Vec<Set>,
    by_slot: Vec<Set>,
    /// By any destructor.
    by_drop: Set,
    /// By any `cmp`, `hash` or `eq`, which the runtime calls.
    by_reserved: Set,
}

impl Written {
    pub(super) fn of(m: &Module, types: &Types, index: &HashMap<&str, usize>) -> Written {
        let n = m.funcs.len();
        let mut own = vec![Set::default(); n];
        let mut calls: Vec<HashSet<usize>> = vec![HashSet::new(); n];
        let mut slots: Vec<HashSet<usize>> = vec![HashSet::new(); n];
        for (fi, f) in m.funcs.iter().enumerate() {
            for i in f.blocks.iter().flat_map(|b| &b.insts) {
                own[fi].join(&writes_itself(m, types, f, i, index));
                match i {
                    Inst::CallIface { slot, .. } => {
                        slots[fi].insert(*slot as usize);
                    }
                    Inst::Call { func, .. } => {
                        calls[fi].extend(index.get(func.as_str()));
                    }
                    _ => {}
                }
            }
        }
        // The runtime calls a type's own comparisons: as if every function
        // did, since they hardly ever write.
        let reserved: Vec<usize> = m
            .types
            .iter()
            .flat_map(|t| [&t.cmp, &t.hash, &t.eq])
            .filter_map(|f| index.get(f.as_ref()?.as_str()).copied())
            .collect();
        let mut by_slot = vec![Set::default(); m.iface_slots.len()];
        let mut by_func = own;
        loop {
            let mut grew = false;
            for t in &m.types {
                for (s, f) in t.vtable.iter().enumerate() {
                    if let Some(&f) = f.as_ref().and_then(|f| index.get(f.as_str())) {
                        grew |= by_slot[s].join(&by_func[f]);
                    }
                }
            }
            let mut always = Set::default();
            for &r in &reserved {
                always.join(&by_func[r]);
            }
            for fi in 0..n {
                let mut all = always.clone();
                for &c in &calls[fi] {
                    all.join(&by_func[c]);
                }
                for &s in &slots[fi] {
                    all.join(&by_slot[s]);
                }
                grew |= by_func[fi].join(&all);
            }
            if !grew {
                break;
            }
        }
        let mut by_drop = Set::default();
        for t in &m.types {
            let d = t.destructor.as_ref().and_then(|d| index.get(d.as_str()));
            if let Some(&d) = d {
                by_drop.join(&by_func[d]);
            }
        }
        let mut by_reserved = Set::default();
        for &r in &reserved {
            by_reserved.join(&by_func[r]);
        }
        Written {
            by_func,
            by_slot,
            by_drop,
            by_reserved,
        }
    }

    /// The types of the objects one instruction may write to, what it calls
    /// included.
    pub(super) fn by(
        &self,
        m: &Module,
        types: &Types,
        f: &Func,
        i: &Inst,
        index: &HashMap<&str, usize>,
    ) -> Set {
        let mut out = writes_itself(m, types, f, i, index);
        match i {
            Inst::CallIface { slot, .. } => {
                out.join(&self.by_slot[*slot as usize]);
            }
            Inst::Call { func, .. } => {
                let callee = index.get(func.as_str());
                out.join(callee.map_or(&self.by_reserved, |&c| &self.by_func[c]));
            }
            _ => {}
        }
        if out.has(drops(m)) {
            out.join(&self.by_drop);
        }
        out
    }
}

/// Stands in a set of written types for "a destructor may run". No object is
/// of this type, so it meets nothing (src/middle/reach.rs has the two before).
fn drops(m: &Module) -> usize {
    m.types.len() + 2
}

/// The same for the instruction alone, without the functions it calls. An
/// object sent to another thread counts with all it leads to: the thread may
/// write to it, and to be sent it must have no second name.
fn writes_itself(
    m: &Module,
    types: &Types,
    f: &Func,
    i: &Inst,
    index: &HashMap<&str, usize>,
) -> Set {
    let mut out = Set::default();
    // What may release the last reference to something: a count going down,
    // and whatever the runtime lets go of in a collection.
    let released: &[Value] = match i {
        Inst::RcDec { val } => std::slice::from_ref(val),
        Inst::Call { func, args, .. } if !index.contains_key(func.as_str()) => args,
        _ => &[],
    };
    let resource = |t: usize| m.types.get(t).is_some_and(|t| t.destructor.is_some());
    if (released.iter()).any(|v| types.released(f.ty_of(*v)).iter().any(resource)) {
        out.add(drops(m));
    }
    match i {
        Inst::StoreField { obj, .. } => {
            out.join(&types.held(f.ty_of(*obj)));
        }
        Inst::Spawn { args, .. } => {
            for a in args {
                out.join(&types.released(f.ty_of(*a)));
            }
        }
        Inst::EnumTake { obj, .. } => {
            out.join(&types.released(f.ty_of(*obj)));
        }
        Inst::Call { func, args, .. } if func == "rt_check_unique" || func == "rt_chan_send" => {
            for a in args {
                out.join(&types.released(f.ty_of(*a)));
            }
        }
        Inst::Call { func, args, .. } if !index.contains_key(func.as_str()) => {
            let (func, args) = without_arena(func, args);
            for (k, a) in args.iter().enumerate() {
                if (k == 0 && changes_first(func)) || unknown(func) {
                    out.join(&types.held(f.ty_of(*a)));
                }
            }
            // An item is an object with other names, and gets new content.
            if matches!(func, "rt_flat_set" | "rt_flat_sort" | "rt_flat_reverse") {
                if let Some(list) = f.ty_of(args[0]).type_id() {
                    out.join(&types.held(m.types[list as usize].fields[0].1));
                }
            }
        }
        _ => {}
    }
    out
}

/// A `const` local of something that others hold is a deep copy, so that no
/// later change reaches it (`rt_snapshot`). Where no such change can come,
/// the local is a view of the object itself and nothing is copied or frozen:
/// the function does with it only what it could do with a `const` parameter,
/// and nothing that runs from the binding to the end of the function writes
/// to an object of a type the local leads to. That last is asked of the
/// types, since the local's object may have any number of names.
///
/// A type with a destructor keeps the snapshot, which traps on it. So does one
/// that may lead into an arena: a second name for an object there keeps the
/// whole arena from ending, and from being sent.
fn view_locals(m: &mut Module, types: &Types, keeps: &Keeps) {
    let index: HashMap<&str, usize> = (m.funcs.iter().enumerate())
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    let mut written: Option<Written> = None;
    let mut todo = Vec::new();
    for (fi, f) in m.funcs.iter().enumerate() {
        for (bi, b) in f.blocks.iter().enumerate() {
            for (k, i) in b.insts.iter().enumerate() {
                let Inst::Call {
                    dst: Some(d), func, ..
                } = i
                else {
                    continue;
                };
                let ty = f.ty_of(*d);
                if func != "rt_snapshot" || !types.can_change(ty) || breaks(keeps.at(fi, *d)) {
                    continue;
                }
                let seen = types.reach(ty);
                let resource = |t: usize| m.types.get(t).is_some_and(|t| t.destructor.is_some());
                if types.open(&seen)
                    || seen.iter().any(resource)
                    || types.meet(&seen, types.arenas())
                {
                    continue;
                }
                let w = written.get_or_insert_with(|| Written::of(m, types, &index));
                let mut after = after(f, bi, k);
                if after.all(|i| !types.meet(&w.by(m, types, f, i, &index), &seen)) {
                    todo.push((fi, bi, k));
                }
            }
        }
    }
    for (fi, bi, k) in todo {
        if let Inst::Call { func, .. } = &mut m.funcs[fi].blocks[bi].insts[k] {
            *func = "rt_view".to_string();
        }
    }
}

/// Every instruction that can run after number `k` of block `b`: the whole
/// of a loop around it, too.
fn after(f: &Func, b: usize, k: usize) -> impl Iterator<Item = &Inst> {
    let mut seen = HashSet::new();
    let mut todo = vec![&f.blocks[b]];
    let mut blocks = Vec::new();
    while let Some(block) = todo.pop() {
        for (to, _) in edges(&block.term) {
            if seen.insert(to) {
                blocks.push(f.block(to));
                todo.push(f.block(to));
            }
        }
    }
    let rest = f.blocks[b].insts[k + 1..].iter();
    rest.chain(blocks.into_iter().flat_map(|b| &b.insts))
}

/// Whether `v` is an object this function makes and nothing else refers to,
/// from its construction to the end of the function: every use of it reads
/// it, changes it, counts it or lends it to a callee that gives no reference
/// away. Without `keeps`, no callee is known not to.
fn private(f: &Func, v: Value, keeps: Option<&Keeps>, index: &HashMap<&str, usize>) -> bool {
    let fresh = |i: &Inst| match i {
        Inst::Alloc { dst, .. } => *dst == v,
        Inst::Call {
            dst: Some(d), func, ..
        } => {
            *d == v
                && matches!(
                    without_arena(func, &[v]).0,
                    "rt_clone"
                        | "rt_list_new"
                        | "rt_flat_new"
                        | "rt_flat_array"
                        | "rt_flat_slice"
                        | "rt_list_repeat"
                        | "rt_array_new"
                        | "rt_array_blank"
                        | "rt_map_new"
                        | "rt_map_clone"
                        | "rt_map_keys"
                        | "rt_map_values"
                        | "rt_seq_clone"
                        | "rt_seq_slice"
                        | "rt_bytes_new"
                        | "rt_bytes_fill"
                        | "rt_bytes_clone"
                        | "rt_bytes_repeat"
                        | "rt_bytes_join"
                        | "rt_bytes_case"
                        | "rt_str_to_bytes"
                )
        }
        _ => false,
    };
    if !f.blocks.iter().flat_map(|b| &b.insts).any(fresh) {
        return false;
    }
    let lent = |x: Fate| !(x.stored() || x.returned());
    let ok = |i: &Inst| match i {
        _ if fresh(i) => true,
        Inst::LoadField { .. }
        | Inst::RcInc { .. }
        | Inst::RcDec { .. }
        | Inst::StackEnd { .. }
        | Inst::Site { .. } => true,
        Inst::StoreField { val, .. } => *val != v,
        Inst::CallIface { slot, args, .. } => args
            .iter()
            .enumerate()
            .all(|(k, a)| *a != v || keeps.is_some_and(|x| lent(x.slot(*slot as usize, k)))),
        Inst::Call { func, args, .. } => {
            let user = index.contains_key(func.as_str());
            let (func, args) = without_arena(func, args);
            args.iter().enumerate().all(|(k, a)| {
                *a != v
                    || if user {
                        keeps.is_some_and(|x| lent(x.param(func, k)))
                    } else {
                        // The runtime: as the thing changed or read, not as
                        // something put into another or referred to by a
                        // piece, and not locked here.
                        (k == 0 || func.starts_with("rt_bytes_"))
                            && !(makes_piece(func) && k == 0)
                            && !matches!(
                                func,
                                "rt_freeze_enter"
                                    | "rt_snapshot"
                                    | "rt_view"
                                    | "rt_array_new"
                                    | "rt_list_repeat"
                            )
                            && !func.starts_with("rt_chan_")
                    }
            })
        }
        other => {
            let mut used = false;
            super::loops::inst_uses_mut(&mut other.clone(), |u| used |= *u == v);
            !used
        }
    };
    f.blocks.iter().all(|b| {
        b.insts.iter().all(ok)
            && match &b.term {
                Term::Ret { val } => *val != Some(v),
                t => edges(t).iter().all(|(_, args)| !args.contains(&v)),
            }
    })
}

/// What a function's own views and constants lead to: nothing changes it
/// while the function runs, whoever it is handed to. A `const` block's name
/// is added by `in_block`.
fn steady(f: &Func) -> HashSet<Value> {
    let mut out: HashSet<Value> = f.frozen_params.iter().copied().collect();
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        match i {
            Inst::KConst { dst, .. } => {
                out.insert(*dst);
            }
            Inst::Call {
                dst: Some(d), func, ..
            } if func == "rt_snapshot" || func == "rt_view" => {
                out.insert(*d);
            }
            _ => {}
        }
    }
    hoist::close_over_loads(f, &mut out, None);
    out
}

/// In the name of a function `front` makes, before the slot's number.
const FRONT: &str = "$view";

/// Give a method that says `const` where its interface does not a function to
/// stand in front of it: dispatch reaches that one, and the call in it is
/// where `lock` locks. The caller cannot, since another type's method may be
/// one that changes the argument.
fn front(m: &mut Module, types: &Types) {
    let index: HashMap<String, usize> = (m.funcs.iter().enumerate())
        .filter(|(_, f)| !f.frozen_params.is_empty())
        .map(|(i, f)| (f.name.clone(), i))
        .collect();
    if index.is_empty() {
        return;
    }
    let mut made: HashMap<(usize, usize), String> = HashMap::new();
    let mut fronts = Vec::new();
    for t in 0..m.types.len() {
        for s in 0..m.types[t].vtable.len() {
            let Some(&fi) = m.types[t].vtable[s].as_ref().and_then(|f| index.get(f)) else {
                continue;
            };
            let (f, said) = (&m.funcs[fi], &m.slot_const[s]);
            let more = |(v, c): (&Value, &bool)| {
                !c && f.frozen_params.contains(v) && types.can_change(f.ty_of(*v))
            };
            if !f.params.iter().zip(said).any(more) {
                continue;
            }
            let name = made.entry((fi, s)).or_insert_with(|| {
                let n = f.params.len() as u32;
                let params: Vec<Value> = (0..n).map(Value).collect();
                let mut types: Vec<IrTy> = f.params.iter().map(|p| f.ty_of(*p)).collect();
                types.extend(f.ret);
                let dst = f.ret.map(|_| Value(n));
                let name = format!("{}{FRONT}{s}", f.name);
                let call = Inst::Call {
                    dst,
                    func: f.name.clone(),
                    args: params.clone(),
                };
                let block = Block {
                    id: BlockId(0),
                    params: params.clone(),
                    insts: vec![call],
                    term: Term::Ret { val: dst },
                };
                let said = params.iter().zip(said).filter(|(_, c)| **c);
                let front = Func {
                    name: name.clone(),
                    frozen_params: said.map(|(p, _)| *p).collect(),
                    params,
                    ret: f.ret,
                    blocks: vec![block],
                    types,
                    entry: BlockId(0),
                };
                let old = &m.sources[fi];
                let at = old.params[0].span;
                let source = Source {
                    module: old.module.clone(),
                    insts: vec![vec![at]],
                    terms: vec![at],
                    params: old.params.clone(),
                    ..Source::default()
                };
                fronts.push((front, source));
                name
            });
            m.types[t].vtable[s] = Some(name.clone());
        }
    }
    for (f, source) in fronts {
        m.funcs.push(f);
        m.sources.push(source);
    }
}

/// An argument that a call lends to a view while another argument could be a
/// second name for a part of it, and changed by the call.
struct Clash {
    /// The call, by function, block and instruction.
    at: (usize, usize, usize),
    /// The function called, unless it is behind an interface.
    callee: Option<usize>,
    /// The parameter that is the view.
    param: usize,
    arg: Value,
}

/// Every call that needs a lock, in the order of the program.
fn clashes(m: &Module, types: &Types, keeps: &Keeps) -> Vec<Clash> {
    let index: HashMap<&str, usize> = m
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    // The arguments each body trusts. Behind an interface, those it says
    // `const` for: `front` takes care of what a body adds to that.
    let views = |f: &Func| -> Vec<bool> {
        let is = |p: &Value| f.frozen_params.contains(p) && types.can_change(f.ty_of(*p));
        f.params.iter().map(is).collect()
    };
    let by_func: Vec<Vec<bool>> = m.funcs.iter().map(views).collect();
    let mut written: Option<Written> = None;
    let mut out = Vec::new();
    for (fi, f) in m.funcs.iter().enumerate() {
        let mut calm: Option<HashSet<Value>> = None;
        for (bi, b) in f.blocks.iter().enumerate() {
            for (k, i) in b.insts.iter().enumerate() {
                let (args, trusted) = match i {
                    Inst::Call { func, args, .. } => match index.get(func.as_str()) {
                        Some(&c) => (args, &by_func[c]),
                        None => continue,
                    },
                    Inst::CallIface { slot, args, .. } => (args, &m.slot_const[*slot as usize]),
                    _ => continue,
                };
                if !trusted.contains(&true) {
                    continue;
                }
                let fate = |k: usize| match i {
                    Inst::CallIface { slot, .. } => keeps.slot(*slot as usize, k),
                    Inst::Call { func, .. } => keeps.param(func, k),
                    _ => unreachable!("matched above"),
                };
                // What the call can change, and through which argument.
                let changed: Vec<usize> = (0..args.len())
                    .filter(|&j| {
                        let x = fate(j);
                        types.can_change(f.ty_of(args[j]))
                            && !trusted[j]
                            && (writes(x) || x.changed_by_drop())
                    })
                    .collect();
                if changed.is_empty() {
                    continue;
                }
                let w = written.get_or_insert_with(|| Written::of(m, types, &index));
                let reached = match i {
                    Inst::CallIface { slot, .. } => &w.by_slot[*slot as usize],
                    Inst::Call { func, .. } => &w.by_func[index[func.as_str()]],
                    _ => unreachable!("matched above"),
                };
                for (v, a) in args.iter().enumerate().filter(|(v, _)| trusted[*v]) {
                    let clash = changed.iter().any(|&j| {
                        if j == v {
                            return false;
                        }
                        let (x, b) = (fate(j), args[j]);
                        let (ta, tb) = (f.ty_of(*a), f.ty_of(b));
                        // An object made here has one name, unless that name
                        // is given twice.
                        let twice = object(f, *a) == object(f, b);
                        let own = |v| !twice && private(f, v, Some(keeps), &index);
                        let mut out = Set::default();
                        if x.changed() && !own(b) {
                            out.join(&types.held(tb));
                        }
                        if x.changed_inside() {
                            out.join(&types.below(tb));
                        }
                        if x.changed_by_call() {
                            out.join(&types.reach(tb));
                        }
                        let mut out = narrowed(types, &out, reached);
                        // What is set to something else may have been the last
                        // reference to an arena, whatever its type.
                        let ends_arena = writes(x) && !types.arenas().is_empty();
                        if x.changed_by_drop() || ends_arena {
                            out.join(&w.by_drop);
                        }
                        let seen = if own(*a) {
                            types.below(ta)
                        } else {
                            types.reach(ta)
                        };
                        types.meet(&out, &seen)
                    });
                    if !clash {
                        continue;
                    }
                    let calm = calm.get_or_insert_with(|| steady(f));
                    let root = object(f, *a);
                    if calm.contains(&root) || in_block(f, bi, k, root) {
                        continue;
                    }
                    out.push(Clash {
                        at: (fi, bi, k),
                        callee: match i {
                            Inst::Call { func, .. } => index.get(func.as_str()).copied(),
                            _ => None,
                        },
                        param: v,
                        arg: *a,
                    });
                }
            }
        }
    }
    out
}

/// Put the lock of a `const` block around every call that needs one
/// (`clashes`). `Err` names value enums that have to be objects first, to be
/// locked.
fn lock(m: &mut Module, types: &Types, keeps: &Keeps) -> Result<Vec<Lock>, BTreeSet<String>> {
    let mut todo: Vec<(usize, usize, usize, Vec<Value>)> = Vec::new();
    let mut boxed = BTreeSet::new();
    for Clash { at, arg, .. } in clashes(m, types, keeps) {
        let (fi, bi, k) = at;
        if let IrTy::Val(t) = m.funcs[fi].ty_of(arg) {
            boxed.insert(m.types[t as usize].name.clone());
            continue;
        }
        match todo.last_mut() {
            Some((f, b, i, locks)) if (*f, *b, *i) == at => {
                if !locks.contains(&arg) {
                    locks.push(arg);
                }
            }
            _ => todo.push((fi, bi, k, vec![arg])),
        }
    }
    if !boxed.is_empty() {
        return Err(boxed);
    }
    let index: HashMap<&str, usize> = (m.funcs.iter().enumerate())
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    let hot = if todo.is_empty() {
        HashSet::new()
    } else {
        fronts_in_loops(m)
    };
    let mut out = Vec::new();
    for (fi, bi, k, locks) in todo.iter() {
        let f = &m.funcs[*fi];
        let src = &m.sources[*fi];
        out.push(Lock {
            module: src.module.clone(),
            span: src.insts[*bi][*k],
            callee: match &f.blocks[*bi].insts[*k] {
                Inst::CallIface { name, .. } => name.clone(),
                Inst::Call { func, .. } => called(func),
                _ => unreachable!("a call"),
            },
            what: what(m, &f.blocks[*bi].insts[*k], locks, &index),
            in_loop: in_loop(f, *bi) || hot.contains(f.name.as_str()),
        });
    }
    // From the back, so that the positions in front stay right.
    for (fi, bi, k, locks) in todo.into_iter().rev() {
        let f = &mut m.funcs[fi];
        let at = m.sources[fi].insts[bi][k];
        let (mut before, mut after) = (Vec::new(), Vec::new());
        for v in locks {
            let took = super::loops::new_value(f, IrTy::I64);
            before.push(Inst::Call {
                dst: Some(took),
                func: "rt_freeze_enter".to_string(),
                args: vec![v],
            });
            after.insert(
                0,
                Inst::Call {
                    dst: None,
                    func: "rt_freeze_leave".to_string(),
                    args: vec![v, took],
                },
            );
        }
        let n = before.len();
        let (insts, spans) = (&mut f.blocks[bi].insts, &mut m.sources[fi].insts[bi]);
        insts.splice(k + 1..k + 1, after);
        insts.splice(k..k, before);
        spans.splice(k..k, std::iter::repeat_n(at, 2 * n));
    }
    Ok(out)
}

/// `out`, without what the callee's whole call tree never writes.
fn narrowed(types: &Types, out: &Set, reached: &Set) -> Set {
    if types.open(out) || types.open(reached) {
        return out.clone();
    }
    out.and(reached)
}

/// The names of the parameters the locked arguments go to.
fn what(m: &Module, call: &Inst, locks: &[Value], index: &HashMap<&str, usize>) -> String {
    let (args, src): (_, Option<&Source>) = match call {
        Inst::Call { func, args, .. } => (args, index.get(func.as_str()).map(|i| &m.sources[*i])),
        Inst::CallIface { args, .. } => (args, None),
        _ => unreachable!("a call"),
    };
    let names: Vec<String> = locks
        .iter()
        .map(|v| {
            let k = args.iter().position(|a| a == v).expect("an argument");
            match src.map(|s| s.params[k].name.split('`').nth(1).unwrap_or_default()) {
                Some(name) if !name.contains('.') => format!("`{name}`"),
                _ if k == 0 => "the receiver".to_string(),
                _ => format!("argument {k}"),
            }
        })
        .collect();
    names.join(" and ")
}

/// The value an interface value was made from.
fn object(f: &Func, v: Value) -> Value {
    let made = f
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .find_map(|i| match i {
            Inst::ToIface { dst, src } if *dst == v => Some(*src),
            _ => None,
        });
    made.unwrap_or(v)
}

/// Whether instruction `k` of block `b` runs inside a `const` block that
/// locks `v`.
fn in_block(f: &Func, b: usize, k: usize, v: Value) -> bool {
    let mut doms: Option<Doms> = None;
    for (bi, block) in f.blocks.iter().enumerate() {
        for (n, i) in block.insts.iter().enumerate() {
            let Inst::Call {
                dst: Some(took),
                func,
                args,
            } = i
            else {
                continue;
            };
            if func != "rt_freeze_enter" {
                continue;
            }
            let doms = doms.get_or_insert_with(|| Doms::new(f));
            let region = hoist::freeze_region(f, f.blocks[bi].id, n, *took, doms);
            let here = region.get(&f.blocks[b].id);
            if here.is_some_and(|(lo, hi)| (*lo..*hi).contains(&k)) {
                let mut held = HashSet::from([args[0]]);
                hoist::close_over_loads(f, &mut held, Some(&region));
                if held.contains(&v) {
                    return true;
                }
            }
        }
    }
    false
}

/// The functions `front` made that some loop calls through their interface:
/// a lock in one is a lock in that loop.
fn fronts_in_loops(m: &Module) -> HashSet<&str> {
    let mut slots = HashSet::new();
    for f in &m.funcs {
        for (bi, b) in f.blocks.iter().enumerate() {
            let called = b.insts.iter().filter_map(|i| match i {
                Inst::CallIface { slot, .. } => Some(*slot as usize),
                _ => None,
            });
            let mut called = called.peekable();
            if called.peek().is_some() && in_loop(f, bi) {
                slots.extend(called);
            }
        }
    }
    let of = |t: &'_ super::ir::TypeDef| -> Vec<usize> {
        (0..t.vtable.len()).filter(|s| slots.contains(s)).collect()
    };
    (m.types.iter())
        .flat_map(|t| of(t).into_iter().filter_map(|s| t.vtable[s].as_deref()))
        .filter(|f| f.contains(FRONT))
        .collect()
}

fn in_loop(f: &Func, b: usize) -> bool {
    let (preds, doms) = (predecessors(f), Doms::new(f));
    let id = f.blocks[b].id;
    loop_headers(f, &doms)
        .iter()
        .flat_map(|(h, latches)| latches.iter().map(move |l| (*h, *l)))
        .any(|(h, l)| natural_loop(&preds, h, l).contains(&id))
}

/// Take out the test of a field store whose object can never be locked:
/// nothing in the program locks an object of its type, or the function made
/// the object itself and never gave a reference to it away.
///
/// A struct is never marked as being sorted or searched, so the lock is all
/// the test is for. A collection's test sits in the runtime and stays.
fn drop_checks(m: &mut Module, types: &Types, keeps: Option<&Keeps>) {
    let mut locked = Set::default();
    for f in &m.funcs {
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            match i {
                Inst::KConst { dst, .. } => {
                    locked.join(&types.reach(f.ty_of(*dst)));
                }
                Inst::Call { func, args, .. } => {
                    let (func, args) = without_arena(func, args);
                    if !matches!(func, "rt_freeze_enter" | "rt_snapshot" | "rt_stack_freeze") {
                        continue;
                    }
                    locked.join(&types.reach(f.ty_of(args[0])));
                }
                _ => {}
            }
        }
    }
    let index: HashMap<String, usize> = (m.funcs.iter().enumerate())
        .map(|(i, f)| (f.name.clone(), i))
        .collect();
    let index: HashMap<&str, usize> = index.iter().map(|(n, i)| (n.as_str(), *i)).collect();
    for f in &mut m.funcs {
        let mut free: HashMap<Value, bool> = HashMap::new();
        for bi in 0..f.blocks.len() {
            let mut k = 0;
            while k < f.blocks[bi].insts.len() {
                let obj = match &f.blocks[bi].insts[k] {
                    Inst::Call { func, args, .. } if func == "rt_check_mutable" => args[0],
                    _ => {
                        k += 1;
                        continue;
                    }
                };
                let t = f.ty_of(obj);
                let plain = matches!(t, IrTy::Ref(Rt::User(_)));
                let never = plain && !types.meet(&types.held(t), &locked);
                let drop = never
                    || (plain
                        && *free
                            .entry(obj)
                            .or_insert_with(|| private(f, obj, keeps, &index)));
                let Inst::Call { func, .. } = &mut f.blocks[bi].insts[k] else {
                    unreachable!("this is the check");
                };
                if drop && !super::prove::unneeded(func) {
                    f.blocks[bi].insts.remove(k);
                } else {
                    k += 1;
                }
            }
        }
    }
}

/// Where a `const` can be written: module, line and column.
pub type Place = (String, u32, u32);

/// A parameter or a method that could say `const` and does not.
#[derive(Debug, Clone)]
pub struct Missing {
    pub module: String,
    /// Where `const` belongs: the start of the parameter's type, or of the
    /// method's result type.
    pub span: Span,
    /// The parameter, or the method whose receiver it is.
    pub name: String,
    pub is_receiver: bool,
    /// With it some call would need a lock, so nobody is asked to write it.
    pub locks: bool,
}

impl Missing {
    /// What a person reads.
    pub fn text(&self) -> String {
        let name = &self.name;
        if self.is_receiver {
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
}

fn place(module: &str, at: Span) -> Place {
    (module.to_string(), at.line, at.col)
}

/// Every parameter and method that could say `const`, in the order of the
/// source.
///
/// Those with which the compiler would have to lock an argument at some call
/// it sees have `locks` set. Each mark has an effect on the others: a view
/// handed on needs no lock where it is handed on, and an argument that is a
/// view changes nothing. Both only ever take a lock away, and a new one is
/// always for the mark that asks for it. So the search starts with every
/// mark, takes away those that need a lock, and looks again, until none
/// does. What is left is the largest set without a new lock, whatever the
/// order, and once it is written there is nothing more to find.
///
/// The places in `not` are taken as needing a lock: another program with the
/// same file has said so.
fn missing(m: &Module, not: &HashSet<Place>) -> Vec<Missing> {
    let types = Types::of(m, true);
    // An interface method promises what it says and nothing else, whatever
    // the types of this program happen to do.
    let mut unknown: Vec<(usize, usize)> = Vec::new();
    for (s, said) in m.slot_const.iter().enumerate() {
        let quiet = said.iter().enumerate().filter(|(_, said)| !**said);
        unknown.extend(quiet.map(|(i, _)| (s, i)));
    }
    let keeps = Keeps::views(m, &types, &unknown);
    // A function can be here twice: with a place for its result
    // (src/middle/stack_calls.rs), or behind a `front`.
    let mut found: BTreeMap<Place, Missing> = BTreeMap::new();
    let mut broken: HashSet<Place> = HashSet::new();
    for (fi, f) in m.funcs.iter().enumerate() {
        let src = &m.sources[fi];
        for (v, p) in f.params.iter().zip(&src.params) {
            if !p.may_be_const || !types.can_change(f.ty_of(*v)) {
                continue;
            }
            let at = place(&src.module, p.span);
            if breaks(keeps.at(fi, *v)) {
                broken.insert(at);
                continue;
            }
            let locks = not.contains(&at);
            found.entry(at).or_insert_with(|| Missing {
                module: src.module.clone(),
                span: p.span,
                name: p.name.split('`').nth(1).unwrap_or_default().to_string(),
                is_receiver: p.is_receiver,
                locks,
            });
        }
    }
    found.retain(|at, _| !broken.contains(at));
    loop {
        let asked = found.iter().filter(|(_, x)| !x.locks);
        let asked: HashSet<Place> = asked.map(|(at, _)| at.clone()).collect();
        if asked.is_empty() {
            break;
        }
        let locking = locking(m, &asked);
        if locking.is_empty() {
            break;
        }
        for at in locking {
            found.get_mut(&at).expect("it was asked about").locks = true;
        }
    }
    found.into_values().collect()
}

/// Those of the places in `asked` that need a lock if `const` stands at all
/// of them: what `settle` would do with that program.
fn locking(m: &Module, asked: &HashSet<Place>) -> HashSet<Place> {
    let mut m = m.clone();
    let mut marks: Vec<Vec<Option<Place>>> = Vec::new();
    for src in &m.sources {
        let mark = |p: &ParamSource| {
            let at = place(&src.module, p.span);
            (p.may_be_const && asked.contains(&at)).then_some(at)
        };
        marks.push(src.params.iter().map(mark).collect());
    }
    // A method that a type has through an embedded one says what that says.
    let index: HashMap<&str, usize> = (m.funcs.iter().enumerate())
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    let forwards = |f: &Func| {
        let mut insts = f.blocks.iter().flat_map(|b| &b.insts);
        insts.find_map(|i| match i {
            Inst::Call { func, .. } => index.get(func.as_str()).copied(),
            _ => None,
        })
    };
    let forwarders: Vec<(usize, usize)> = (m.funcs.iter().enumerate())
        .filter(|(fi, _)| m.sources[*fi].forwards)
        .filter_map(|(fi, f)| Some((fi, forwards(f)?)))
        .collect();
    loop {
        let mut grew = false;
        for &(from, to) in &forwarders {
            if marks[from] != marks[to] {
                marks[from] = marks[to].clone();
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    for (f, marks) in m.funcs.iter_mut().zip(&marks) {
        for (v, mark) in f.params.iter().zip(marks) {
            if mark.is_some() {
                f.frozen_params.push(*v);
            }
        }
    }
    let types = Types::of(&m, false);
    front(&mut m, &types);
    let keeps = Keeps::views(&m, &types, &[]);
    let locked = clashes(&m, &types, &keeps).into_iter();
    let locked = locked.filter_map(|c| Some((c.callee?, c.param)));
    locked
        .chain(changed_operands(&m, &types, &keeps))
        // One that `front` made is not in `marks`, and says what the
        // interface says.
        .filter_map(|(fi, p)| marks.get(fi)?.get(p)?.clone())
        .collect()
}
