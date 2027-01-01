//! References to the items of a `FlatList` (docs/reference.md §3.9a) or an
//! `Array` of structs (§3.9), checked on the finished program. Below, a list is
//! either; the size of an array never changes, so it needs no mark.
//!
//! An item is inside the list, so a reference to it is good for as long as
//! the list lives and keeps its size. The lowering sees to the first
//! (src/middle/lower/flat.rs). Here:
//!
//!   - **Nobody keeps one.** An item may be read, changed and passed on. It
//!     may not be stored, returned, captured or sent, nor be given to a
//!     function that may do that (src/middle/keeps.rs).
//!   - **The size does not change under one.** In the function that holds the
//!     reference this is an error, if it is the same list for sure and the
//!     reference is used again. Anywhere else it is found out at run time:
//!     around an instruction that may change the size of a list of that type
//!     the list is marked as used (`rt_flat_use`), and every change of size
//!     looks at the mark. Where no such instruction stands between a
//!     reference and its last use, there is no code for this at all.
//!
//! **When unsure, the program is refused or marked.** A wrong no is a
//! reference to memory that is gone.

use std::collections::{HashMap, HashSet};

use super::ir::{without_arena, Func, Inst, IrTy, Module, Rt, Term, Value};
use super::keeps::{calls_reserved, is_lambda, made_here, only_looks, Fate, Keeps, Made};
use super::loops::{inst_dsts, inst_uses_mut, new_value, successors, term_uses_mut};
use super::reach::{Set, Types};
use super::views::called;
use crate::front::diag::{Diag, Span};

pub fn check(m: &mut Module) -> Result<(), Diag> {
    let mut lists = Vec::new();
    for f in &m.funcs {
        lists.extend(f.types.iter().filter_map(|t| flat(*t)));
    }
    lists.sort_unstable();
    lists.dedup();
    if lists.is_empty() {
        return Ok(());
    }
    let types = Types::of(m, false);
    let mut items = Set::default();
    for l in &lists {
        items.join(&types.held(item_of(m, *l)));
    }
    let index = m.funcs.iter().enumerate();
    let index: HashMap<&str, usize> = index.map(|(i, f)| (f.name.as_str(), i)).collect();
    let all = Around {
        keeps: Keeps::stack(m, &types, &items),
        resizes: Resizes::of(m, &types, &index),
        types,
        index,
        m,
    };
    all.reserved(&lists)?;
    let mut marks = Vec::new();
    for (fi, source) in m.sources.iter().enumerate() {
        if !source.items.is_empty() {
            let found = Uses::of(&all, fi)?.marks()?;
            marks.extend(found.into_iter().map(|k| (fi, k)));
        }
    }
    drop(all);
    // From the back, so that a place still says where the one before it is.
    for (fi, mark) in marks.into_iter().rev() {
        mark.write(m, fi);
    }
    Ok(())
}

/// The type of the list, if `t` is one that holds structs themselves.
fn flat(t: IrTy) -> Option<u32> {
    match t {
        IrTy::Ref(Rt::FlatList(l) | Rt::FlatArray(l)) => Some(l),
        _ => None,
    }
}

/// What the program calls it.
fn word(t: IrTy) -> &'static str {
    match t {
        IrTy::Ref(Rt::FlatArray(_)) => "Array",
        _ => "FlatList",
    }
}

fn item_of(m: &Module, list: u32) -> IrTy {
    m.types[list as usize].fields[0].1
}

/// The list whose size a call to the runtime changes.
fn resized(i: &Inst) -> Option<Value> {
    match i {
        Inst::Call { func, args, .. } => matches!(
            func.as_str(),
            "rt_flat_push"
                | "rt_flat_pop"
                | "rt_flat_clear"
                | "rt_flat_truncate"
                | "rt_flat_reserve"
        )
        .then(|| args[0]),
        _ => None,
    }
}

/// The types of the lists, made elsewhere, that code may change the size of.
struct Resizes {
    by_func: Vec<Set>,
    by_slot: Vec<Set>,
    /// By any destructor.
    by_drop: Set,
    /// By any `cmp`, `hash` or `eq`, which the runtime calls.
    by_reserved: Set,
}

impl Resizes {
    fn of(m: &Module, types: &Types, index: &HashMap<&str, usize>) -> Resizes {
        let mut out = Resizes {
            by_func: vec![Set::default(); m.funcs.len()],
            by_slot: vec![Set::default(); m.iface_slots.len()],
            by_drop: Set::default(),
            by_reserved: Set::default(),
        };
        for (fi, f) in m.funcs.iter().enumerate() {
            let made = made_here(m, f);
            for list in f.blocks.iter().flat_map(|b| &b.insts).filter_map(resized) {
                if made[list.0 as usize] == Made::Elsewhere {
                    out.by_func[fi].add(flat(f.ty_of(list)).expect("a FlatList") as usize);
                }
            }
        }
        if out.by_func.iter().all(Set::is_empty) {
            return out;
        }
        loop {
            let mut grew = false;
            for t in &m.types {
                let find = |f: &Option<String>| index.get(f.as_ref()?.as_str()).copied();
                for (s, f) in t.vtable.iter().enumerate() {
                    if let Some(f) = find(f) {
                        grew |= out.by_slot[s].join(&out.by_func[f]);
                    }
                }
                if let Some(f) = find(&t.destructor) {
                    grew |= out.by_drop.join(&out.by_func[f]);
                }
                for f in [&t.cmp, &t.hash, &t.eq].into_iter().filter_map(find) {
                    grew |= out.by_reserved.join(&out.by_func[f]);
                }
            }
            for (fi, f) in m.funcs.iter().enumerate() {
                for i in f.blocks.iter().flat_map(|b| &b.insts) {
                    let more = out.by(m, types, index, f, i);
                    grew |= out.by_func[fi].join(&more);
                }
            }
            if !grew {
                return out;
            }
        }
    }

    /// By one instruction, in what it calls; its own change is `resized`.
    fn by(
        &self,
        m: &Module,
        types: &Types,
        index: &HashMap<&str, usize>,
        f: &Func,
        i: &Inst,
    ) -> Set {
        let mut out = Set::default();
        // What may release the last reference to something.
        let released: &[Value] = match i {
            Inst::RcDec { val } => std::slice::from_ref(val),
            Inst::CallIface { slot, .. } => {
                out.join(&self.by_slot[*slot as usize]);
                &[]
            }
            Inst::Call { func, args, .. } => match index.get(func.as_str()) {
                Some(&c) => {
                    out.join(&self.by_func[c]);
                    &[]
                }
                None => {
                    if calls_reserved(without_arena(func, args).0) {
                        out.join(&self.by_reserved);
                    }
                    args
                }
            },
            _ => &[],
        };
        let resource = |t: usize| m.types.get(t).is_some_and(|t| t.destructor.is_some());
        if !self.by_drop.is_empty()
            && (released.iter()).any(|v| types.released(f.ty_of(*v)).iter().any(resource))
        {
            out.join(&self.by_drop);
        }
        out
    }
}

/// What is known of the whole program.
struct Around<'a> {
    m: &'a Module,
    types: Types,
    keeps: Keeps,
    index: HashMap<&'a str, usize>,
    resizes: Resizes,
}

impl Around<'_> {
    /// What the runtime itself calls with an item: a destructor, and `cmp`
    /// when a list is sorted.
    fn reserved(&self, lists: &[u32]) -> Result<(), Diag> {
        let sorted = |l: u32| {
            let sorts = |f: &Func, i: &Inst| {
                matches!(i, Inst::Call { func, args, .. }
                    if func == "rt_flat_sort" && flat(f.ty_of(args[0])) == Some(l))
            };
            let mut funcs = self.m.funcs.iter();
            funcs.any(|f| f.blocks.iter().flat_map(|b| &b.insts).any(|i| sorts(f, i)))
        };
        for &l in lists {
            let item = item_of(self.m, l).type_id().expect("an item is a struct");
            let t = &self.m.types[item as usize];
            let cmp = t.cmp.as_ref().filter(|_| sorted(l));
            for name in t.destructor.iter().chain(cmp) {
                let Some(&fi) = self.index.get(name.as_str()) else {
                    continue;
                };
                let f = &self.m.funcs[fi];
                let is = |t: &&IrTy| flat(**t) == Some(l);
                let mut all = self.m.funcs.iter().flat_map(|f| &f.types);
                let word = word(*all.find(is).expect("it came from there"));
                if let Some(k) = f.params.iter().position(|p| self.keeps.at(fi, *p).kept()) {
                    let source = &self.m.sources[fi];
                    return Err(Diag::new(
                        source.params[k].span,
                        format!(
                            "`{}` may keep the object it is called for, and a {word} in this \
                             program holds such objects itself: a reference to one cannot be \
                             kept",
                            called(name)
                        ),
                    )
                    .in_module(&source.module));
                }
            }
        }
        Ok(())
    }

    fn fate(&self, i: &Inst, k: usize) -> Option<Fate> {
        match i {
            Inst::CallIface { slot, .. } => Some(self.keeps.slot(*slot as usize, k)),
            Inst::Call { func, .. } if self.index.contains_key(func.as_str()) => {
                Some(self.keeps.param(func, k))
            }
            _ => None,
        }
    }
}

/// The items one function refers to.
struct Uses<'a> {
    all: &'a Around<'a>,
    fi: usize,
    f: &'a Func,
    /// Each value that is an item, and the `rt_flat_at` it is from.
    item: HashMap<Value, Value>,
    /// The list each of those is in.
    list: HashMap<Value, Value>,
    /// What the program calls it, and where it does.
    shown: HashMap<Value, (&'a str, Span)>,
    made: Vec<Made>,
}

/// An instruction that may change the size of the lists that some items are
/// in, and what the program calls each.
struct Mark {
    block: usize,
    at: usize,
    items: Vec<(Value, String)>,
}

impl<'a> Uses<'a> {
    fn of(all: &'a Around<'a>, fi: usize) -> Result<Uses<'a>, Diag> {
        let f = &all.m.funcs[fi];
        let source = &all.m.sources[fi];
        let mut u = Uses {
            all,
            fi,
            f,
            item: HashMap::new(),
            list: HashMap::new(),
            shown: HashMap::new(),
            made: made_here(all.m, f),
        };
        for (v, name, span) in &source.items {
            u.shown.insert(*v, (name, *span));
        }
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            if let Inst::Call {
                dst: Some(d),
                func,
                args,
            } = i
            {
                if func == "rt_flat_at" {
                    u.item.insert(*d, *d);
                    u.list.insert(*d, args[0]);
                }
            }
        }
        // An item seen as an interface value, which is defined before it is
        // used in some other block.
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            if let Inst::ToIface { dst, src } = i {
                if let Some(item) = u.item.get(src).copied() {
                    u.item.insert(*dst, item);
                }
            }
        }
        for (b, block) in f.blocks.iter().enumerate() {
            for (k, i) in block.insts.iter().enumerate() {
                if let Some((v, why)) = u.keeps(i) {
                    return Err(u.kept(v, why, source.insts[b][k]));
                }
            }
            let mut used = Vec::new();
            term_uses_mut(&mut block.term.clone(), |v| used.push(*v));
            if let Some(v) = used.iter().find(|v| u.item.contains_key(v)) {
                let why = match &block.term {
                    Term::Ret { .. } => "is returned here",
                    _ => "is given to another variable here",
                };
                return Err(u.kept(*v, why.to_string(), source.terms[b]));
            }
        }
        Ok(u)
    }

    fn kept(&self, v: Value, why: String, at: Span) -> Diag {
        let (name, span) = self.shown[&self.item[&v]];
        let of = if span.line == at.line {
            String::new()
        } else {
            format!(" (line {})", span.line)
        };
        let goes = match self.f.ty_of(self.list[&self.item[&v]]) {
            IrTy::Ref(Rt::FlatArray(_)) => "an Array and {why}; it ends with the array",
            _ => "a FlatList and {why}; the list may move or drop it",
        };
        let goes = goes.replace("{why}", &why);
        Diag::new(
            at,
            format!("{name}{of} is an item inside {goes}, so keep a copy: `clone(..)`"),
        )
        .in_module(&self.all.m.sources[self.fi].module)
    }

    /// The item that `i` may keep, and how.
    fn keeps(&self, i: &Inst) -> Option<(Value, String)> {
        let is = |v: &&Value| self.item.contains_key(v);
        let say = |v: &Value, why: &str| Some((*v, why.to_string()));
        match i {
            Inst::ToIface { .. } | Inst::LoadField { .. } | Inst::RcInc { .. } => None,
            Inst::RcDec { .. } => None,
            Inst::StoreField { val, tid, .. } => {
                let why = if is_lambda(&self.all.m.types[*tid as usize]) {
                    "is captured by this lambda"
                } else {
                    "is stored in another object here"
                };
                Some(val).filter(is).and_then(|v| say(v, why))
            }
            Inst::EnumPack { args, .. } => {
                let v = args.iter().find(is)?;
                say(v, "is put in an enum here")
            }
            Inst::Spawn { args, .. } => {
                let v = args.iter().find(is)?;
                say(v, "is handed to another thread here")
            }
            Inst::Call { func, args, .. }
            | Inst::CallIface {
                name: func, args, ..
            } => {
                for (k, a) in args.iter().enumerate().filter(|(_, a)| is(a)) {
                    if let Some(fate) = self.all.fate(i, k) {
                        if fate.kept() {
                            return say(a, &format!("`{}` may keep it", called(func)));
                        }
                        if fate.returned() {
                            return say(a, &format!("`{}` may give it back", called(func)));
                        }
                        continue;
                    }
                    let (func, rest) = without_arena(func, args);
                    let k = k - (args.len() - rest.len());
                    if only_looks(func, k) {
                        continue;
                    }
                    let why = match func {
                        "rt_check_unique" | "rt_hw_send" | "rt_chan_send" => {
                            "is handed to another thread here"
                        }
                        _ => "is put in a collection here",
                    };
                    return say(a, why);
                }
                None
            }
            other => {
                let used = uses(other);
                let v = used.iter().find(is)?;
                say(v, "may be kept here")
            }
        }
    }

    /// The items that are used after each instruction, or refuse a change of
    /// size that one of them would not survive.
    fn marks(&self) -> Result<Vec<Mark>, Diag> {
        let source = &self.all.m.sources[self.fi];
        let n = self.f.blocks.len();
        let place: HashMap<_, _> = (self.f.blocks.iter().enumerate())
            .map(|(i, b)| (b.id, i))
            .collect();
        let after = |b: usize, live: &[HashSet<Value>]| -> HashSet<Value> {
            let next = successors(&self.f.blocks[b].term);
            next.iter().flat_map(|s| live[place[s]].clone()).collect()
        };
        let mut live: Vec<HashSet<Value>> = vec![HashSet::new(); n];
        loop {
            let mut grew = false;
            for b in (0..n).rev() {
                let mut now = after(b, &live);
                for i in self.f.blocks[b].insts.iter().rev() {
                    self.before(i, &mut now);
                }
                grew |= now.len() > live[b].len();
                live[b] = now;
            }
            if !grew {
                break;
            }
        }
        let mut out = Vec::new();
        for b in 0..n {
            let mut now = after(b, &live);
            let mut here = Vec::new();
            for (k, i) in self.f.blocks[b].insts.iter().enumerate().rev() {
                let items = self.across(i, &now, source.insts[b][k])?;
                if !items.is_empty() {
                    here.push(Mark {
                        block: b,
                        at: k,
                        items,
                    });
                }
                self.before(i, &mut now);
            }
            here.reverse();
            out.append(&mut here);
        }
        Ok(out)
    }

    fn before(&self, i: &Inst, live: &mut HashSet<Value>) {
        for d in inst_dsts(i) {
            live.remove(&d);
        }
        live.extend(uses(i).iter().filter_map(|v| self.item.get(v)));
    }

    /// The items that `i` may pull the list away from: those used `later`,
    /// and those it is given itself.
    fn across(
        &self,
        i: &Inst,
        later: &HashSet<Value>,
        at: Span,
    ) -> Result<Vec<(Value, String)>, Diag> {
        let mut out = Vec::new();
        let given: HashSet<Value> = uses(i)
            .iter()
            .filter_map(|v| self.item.get(v).copied())
            .collect();
        let own = resized(i);
        let sent = match i {
            Inst::Call { func, args, .. } if func == "rt_check_unique" => Some(args[0]),
            _ => None,
        };
        if later.is_empty() && given.is_empty() {
            return Ok(out);
        }
        let all = self.all;
        let called = all.resizes.by(all.m, &all.types, &all.index, self.f, i);
        let dsts = inst_dsts(i);
        let mut items: Vec<Value> = later.union(&given).copied().collect();
        items.retain(|v| !dsts.contains(v));
        items.sort_unstable_by_key(|v| v.0);
        for item in items {
            let list = self.list[&item];
            let (name, span) = self.shown[&item];
            let t = self.f.ty_of(list);
            let refuse = |what: &str| {
                Err(Diag::new(
                    at,
                    format!(
                        "this {what} the {} that {name} (line {}) is an item of, and it is \
                         used after this; use a copy, `clone(..)`, or do this when it is not \
                         used any more",
                        if word(t) == "Array" { "array" } else { "list" },
                        span.line
                    ),
                )
                .in_module(&all.m.sources[self.fi].module))
            };
            if sent.is_some_and(|x| self.same(x, list)) {
                return refuse("sends away");
            }
            let mut may = called.has(flat(t).expect("a FlatList") as usize);
            if let Some(x) = own.filter(|x| self.f.ty_of(*x) == t) {
                if self.same(x, list) {
                    return refuse("changes the size of");
                }
                let here = |v: Value| self.made[v.0 as usize] == Made::Here;
                may |= !(here(x) && here(list));
            }
            if may {
                out.push((item, format!("{name} (line {})", span.line)));
            }
        }
        Ok(out)
    }

    /// Whether both are the same list: one value, or read out of the same
    /// field, which the function does not set.
    fn same(&self, a: Value, b: Value) -> bool {
        if a == b {
            return true;
        }
        let read = |v: Value| {
            let insts = self.f.blocks.iter().flat_map(|b| &b.insts);
            insts.clone().find_map(|i| match i {
                Inst::LoadField { dst, obj, tid, idx } if *dst == v => {
                    let set = |i: &Inst| {
                        matches!(i, Inst::StoreField { tid: t, idx: x, .. } if t == tid && x == idx)
                    };
                    (!insts.clone().any(set)).then_some((*obj, *tid, *idx))
                }
                _ => None,
            })
        };
        match (read(a), read(b)) {
            (Some((a, t, i)), Some((b, u, k))) => t == u && i == k && self.same(a, b),
            _ => false,
        }
    }
}

impl Mark {
    fn write(self, m: &mut Module, fi: usize) {
        let call = |dst, func: &str, args| Inst::Call {
            dst,
            func: func.to_string(),
            args,
        };
        let (mut before, mut after) = (Vec::new(), Vec::new());
        for (item, who) in self.items {
            let idx = match m.strings.iter().position(|s| *s == who) {
                Some(i) => i,
                None => {
                    m.strings.push(who);
                    m.strings.len() - 1
                }
            };
            let f = &mut m.funcs[fi];
            let who = new_value(f, IrTy::Ref(Rt::Str));
            let old = new_value(f, IrTy::I64);
            before.push(Inst::SConst {
                dst: who,
                idx: idx as u32,
            });
            before.push(call(Some(old), "rt_flat_use", vec![item, who]));
            // The last mark goes first.
            after.insert(0, call(None, "rt_flat_done", vec![item, old]));
        }
        let n = before.len() + after.len();
        let insts = &mut m.funcs[fi].blocks[self.block].insts;
        insts.splice(self.at + 1..self.at + 1, after);
        insts.splice(self.at..self.at, before);
        let spans = &mut m.sources[fi].insts[self.block];
        let span = spans[self.at];
        spans.splice(self.at..self.at, std::iter::repeat_n(span, n));
    }
}

fn uses(i: &Inst) -> Vec<Value> {
    let mut out = Vec::new();
    inst_uses_mut(&mut i.clone(), |v| out.push(*v));
    out
}
