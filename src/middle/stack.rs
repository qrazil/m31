//! Nothing may refer to an object built by `stack(..)` once its block has
//! ended (docs/reference.md §7.7). Checked here on the finished program.
//!
//! Two questions, for each such object:
//!
//!   - Can it outlive the FUNCTION? `Keeps::stack` knows, with everything
//!     the function calls: whether the object, or something it is put in, may
//!     be returned, stored in an object that was not made here, sent, or
//!     kept by a callee.
//!   - Can it outlive its BLOCK within the function? `Inst::StackEnd` says
//!     where it ends, on each way out. No value that may be the object, or
//!     lead to it, may be used after that.
//!
//! A value "leads to" the object when following references from it can reach
//! the object. Which values do is found without regard to order: a list that
//! held the object once counts as holding it for good.
//!
//! **When unsure, the program is refused.** A wrong yes is a reference into
//! a frame that is gone.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use super::ir::{
    without_arena, Assigned, Func, Inst, IrTy, Module, Rt, Source, StackSite, Term, Value, IN_ROOM,
};
use super::keeps::{
    gives_parts, made_here, made_in_arena, made_in_room, unknown, Fate, Keeps, Made,
};
use super::loops::{inst_uses_mut, successors, term_uses_mut};
use super::reach::{Set, Types};
use super::views::called;
use crate::front::diag::{Diag, Span};

pub fn check(m: &mut Module) -> Result<(), Diag> {
    if m.sources.iter().all(|s| s.stack.is_empty()) {
        return Ok(());
    }
    // From the back, so that a place still says where the one before it is.
    for (f, b, i) in settled(m)?.into_iter().rev() {
        m.funcs[f].blocks[b].insts.remove(i);
        m.sources[f].insts[b].remove(i);
    }
    Ok(())
}

/// Every object checked, and the instructions that release something nobody
/// counts: the function, the block, and the place in it.
fn settled(m: &Module) -> Result<BTreeSet<(usize, usize, usize)>, Diag> {
    let mut idle = BTreeSet::new();
    let types = Types::of(m, false);
    let mut built = Set::default();
    for (f, s) in m.funcs.iter().zip(&m.sources) {
        for site in &s.stack {
            built.join(&types.held(f.ty_of(site.val)));
        }
    }
    let keeps = Keeps::stack(m, &types, &built);
    let index = m.funcs.iter().enumerate();
    let index: HashMap<&str, usize> = index.map(|(i, f)| (f.name.as_str(), i)).collect();
    for (fi, (f, source)) in m.funcs.iter().zip(&m.sources).enumerate() {
        if source.stack.is_empty() {
            continue;
        }
        let made = made_by(m, f);
        let around = Around {
            m,
            types: &types,
            keeps: &keeps,
            index: &index,
        };
        for site in &source.stack {
            let life = Life::of_site(&around, fi, site, &made);
            let fate = keeps.at(fi, site.val);
            // What leads to itself cannot move.
            if fate.kept() || fate.returned() || (site.moved.is_some() && life.looped) {
                return Err(life.outlives_function().in_module(&source.module));
            }
            if let Some(d) = life.outlives_block() {
                return Err(d.in_module(&source.module));
            }
            idle.extend(life.idle().into_iter().map(|(b, i)| (fi, b, i)));
        }
    }
    Ok(idle)
}

/// What is known of the whole program.
#[derive(Clone, Copy)]
struct Around<'a> {
    m: &'a Module,
    types: &'a Types,
    keeps: &'a Keeps,
    index: &'a HashMap<&'a str, usize>,
}

/// What `f` makes and can answer for: an arena may outlive it.
fn made_by(m: &Module, f: &Func) -> Vec<Made> {
    let mut made = made_here(m, f);
    let insts = f.blocks.iter().flat_map(|b| &b.insts);
    for v in insts.filter_map(made_in_arena) {
        made[v.0 as usize] = Made::Elsewhere;
    }
    made
}

/// What a value may be to the object in question.
#[derive(Clone, Copy, Default, PartialEq)]
struct Part {
    /// The object itself.
    is: bool,
    /// Something that refers to it, at any depth.
    leads: bool,
}

impl Part {
    fn any(self) -> bool {
        self.is || self.leads
    }
}

/// Where the object stands on some way through the function, both at once
/// where two ways meet.
#[derive(Clone, Copy, Default, PartialEq)]
struct State {
    /// Its destructor has run and what it holds is being released.
    dying: bool,
    dead: bool,
}

/// One object, in the function that builds it.
struct Life<'a> {
    m: &'a Module,
    /// The function and its number.
    f: &'a Func,
    fi: usize,
    source: &'a Source,
    site: &'a StackSite,
    types: &'a Types,
    keeps: &'a Keeps,
    index: &'a HashMap<&'a str, usize>,
    made: &'a [Made],
    /// The object's type.
    is: Set,
    part: HashMap<Value, Part>,
    /// The object leads to itself.
    looped: bool,
}

fn uses(i: &Inst) -> Vec<Value> {
    let mut out = Vec::new();
    inst_uses_mut(&mut i.clone(), |v| out.push(*v));
    out
}

impl<'a> Life<'a> {
    fn of_site(all: &Around<'a>, fi: usize, site: &'a StackSite, made: &'a [Made]) -> Life<'a> {
        let f = &all.m.funcs[fi];
        let itself = Part {
            is: true,
            leads: false,
        };
        let mut life = Life {
            m: all.m,
            f,
            fi,
            source: &all.m.sources[fi],
            site,
            types: all.types,
            keeps: all.keeps,
            index: all.index,
            made,
            is: all.types.held(f.ty_of(site.val)),
            part: HashMap::from([(site.val, itself)]),
            looped: false,
        };
        // The function that builds it may have put it in something it leads to.
        let calls = f.blocks.iter().flat_map(|b| &b.insts);
        life.looped = calls.filter(|i| life.builds(i)).any(|i| {
            let k = uses(i).len() - 1;
            life.fate(i, k).is_none_or(|fate| fate.stored())
        });
        life.spread();
        life
    }

    /// Whether `i` calls the function that builds the object here.
    fn builds(&self, i: &Inst) -> bool {
        builds(i, self.site.val)
    }

    fn of(&self, v: Value) -> Part {
        let mut p = self.part.get(&v).copied().unwrap_or_default();
        p.leads |= p.is && self.looped;
        p
    }

    /// `v` may be what `p` says, as far as its type allows that.
    fn mark(&mut self, v: Value, p: Part) -> bool {
        let t = self.f.ty_of(v);
        let old = self.of(v);
        let new = Part {
            is: old.is || (p.is && self.types.meet(&self.types.held(t), &self.is)),
            leads: old.leads || (p.leads && self.types.meet(&self.types.below(t), &self.is)),
        };
        if new.is && new.leads && !self.looped && v == self.site.val {
            self.looped = true;
            return true;
        }
        if new != old {
            self.part.insert(v, new);
        }
        new != old
    }

    /// `v` was put into `obj`.
    fn put(&mut self, obj: Value, v: Value) -> bool {
        if !self.of(v).any() {
            return false;
        }
        if self.of(obj).is && !self.looped {
            self.looped = true;
            return true;
        }
        let leads = Part {
            is: false,
            leads: true,
        };
        self.mark(obj, leads)
    }

    /// What the callee of `i` does with argument `k`; `None` for a function
    /// of the runtime.
    fn fate(&self, i: &Inst, k: usize) -> Option<Fate> {
        match i {
            Inst::CallIface { slot, .. } => Some(self.keeps.slot(*slot as usize, k)),
            Inst::Call { func, .. } if self.index.contains_key(func.as_str()) => {
                Some(self.keeps.param(func, k))
            }
            _ => None,
        }
    }

    /// Find every value that may be the object or lead to it.
    fn spread(&mut self) {
        let f = self.f;
        loop {
            let mut grew = false;
            for b in &f.blocks {
                for i in &b.insts {
                    grew |= self.step(i);
                }
                for (to, args) in edges(&b.term) {
                    for (p, a) in f.block(to).params.iter().zip(args) {
                        let a = self.of(*a);
                        grew |= a.any() && self.mark(*p, a);
                    }
                }
            }
            if !grew {
                return;
            }
        }
    }

    fn step(&mut self, i: &Inst) -> bool {
        let inside = Part {
            is: true,
            leads: true,
        };
        if let Some((dst, room)) = made_in_room(i) {
            let p = self.of(room);
            if p.any() && self.mark(dst, p) {
                return true;
            }
        }
        match i {
            Inst::ToIface { dst, src } => {
                let p = self.of(*src);
                p.any() && self.mark(*dst, p)
            }
            Inst::LoadField { dst, obj, .. } | Inst::EnumPayload { dst, obj, .. } => {
                self.of(*obj).leads && self.mark(*dst, inside)
            }
            Inst::StoreField { obj, val, .. } => self.put(*obj, *val),
            Inst::EnumPack { dst, args, .. } => {
                args.iter().fold(false, |grew, a| self.put(*dst, *a) | grew)
            }
            Inst::EnumClone { dst, src, .. } => {
                let p = self.of(*src);
                p.leads && self.mark(*dst, Part { is: false, ..p })
            }
            Inst::CallIface { dst, args, .. } | Inst::Call { dst, args, .. } => {
                let mut grew = false;
                let built = self.builds(i);
                for (k, a) in args.iter().enumerate() {
                    let p = self.of(*a);
                    if built && k + 1 == args.len() {
                        // The object, or an `Option` with it.
                        let d = dst.expect("it gives back what it built");
                        let leads = matches!(self.f.ty_of(d), IrTy::Val(_));
                        grew |= self.mark(d, Part { is: true, leads });
                        continue;
                    }
                    if !p.any() {
                        continue;
                    }
                    if let Some(fate) = self.fate(i, k) {
                        let back = fate.returned() || (p.leads && fate.returned_inside());
                        if let Some(d) = dst.filter(|_| back) {
                            grew |= self.mark(d, inside);
                        }
                        continue;
                    }
                    let Inst::Call { func, .. } = i else { continue };
                    let (func, rest) = without_arena(func, args);
                    if let Some(d) = dst.filter(|_| p.leads || !gives_parts(func)) {
                        grew |= self.mark(d, inside);
                    }
                    if k > 0 && (puts(func) || (moves(func) && p.leads)) {
                        grew |= self.put(rest[0], *a);
                    }
                }
                grew
            }
            _ => false,
        }
    }

    fn at(&self) -> String {
        format!(
            "the `{}` built on the stack at line {}",
            self.site.shown, self.site.span.line
        )
    }

    /// "cannot `verb` the object `to`", and what to do about it.
    fn refuse(&self, verb: &str, v: Value, to: &str) -> String {
        if self.of(v).is {
            format!(
                "cannot {verb} {}{to}: it ends with its block; {verb} `clone(..)` of it, or \
                 build it without `stack`",
                self.at()
            )
        } else {
            format!(
                "cannot {verb} this{to}: it leads to {}, which ends with its block; put \
                 `clone(..)` of that object in it, or build the object without `stack`",
                self.at()
            )
        }
    }

    /// The line that lets the object out of the function.
    fn outlives_function(&self) -> Diag {
        if let Some((span, msg)) = self.line_out() {
            return Diag::new(span, msg);
        }
        for (b, span) in self.f.blocks.iter().zip(&self.source.terms) {
            if let Term::Ret { val: Some(v) } = &b.term {
                if self.of(*v).any() {
                    return Diag::new(*span, self.refuse("return", *v, ""));
                }
            }
        }
        Diag::new(self.site.span, self.too_unclear())
    }

    fn too_unclear(&self) -> String {
        if let Some(into) = self.site.moved {
            return format!(
                "this `{}` cannot be built in {into}: the function that returns it may keep it",
                self.site.shown
            );
        }
        format!(
            "this `{}` cannot be built on the stack: a method or a destructor that is called for \
             it may keep it after its block has ended",
            self.site.shown
        )
    }

    /// The first instruction that lets it out, other than a `return`.
    fn line_out(&self) -> Option<(Span, String)> {
        for (b, spans) in self.f.blocks.iter().zip(&self.source.insts) {
            for (i, span) in b.insts.iter().zip(spans) {
                if let Some(msg) = self.lets_out(i) {
                    return Some((*span, msg));
                }
            }
        }
        None
    }

    fn lets_out(&self, i: &Inst) -> Option<String> {
        let held = |v: &Value| self.of(*v).any();
        let stored = |v: Value| self.refuse("store", v, " in an object that may live longer");
        let sent = |v: Value| self.refuse("send", v, " to another thread");
        let may_keep = |who: String, v: Value| {
            let of = if self.of(v).is {
                ""
            } else {
                "what this leads to, "
            };
            format!(
                "{who} may keep {of}{}, which ends with its block; give it `clone(..)` of the \
                 object, or build it without `stack`",
                self.at()
            )
        };
        let elsewhere = |v: Value| self.made[v.0 as usize] == Made::Elsewhere;
        match i {
            Inst::StoreField { obj, val, .. } if held(val) && elsewhere(*obj) => Some(stored(*val)),
            Inst::EnumPack { args, .. } if made_in_arena(i).is_some() => {
                args.iter().find(|a| held(a)).map(|a| stored(*a))
            }
            Inst::Spawn { args, .. } => args.iter().find(|a| held(a)).map(|a| sent(*a)),
            Inst::Call { args, .. } | Inst::CallIface { args, .. } => {
                for (k, a) in args.iter().enumerate().filter(|(_, a)| held(a)) {
                    let p = self.of(*a);
                    let who = match i {
                        Inst::CallIface { name, .. } => format!("the method behind `{name}`"),
                        Inst::Call { func, .. } => format!("`{}`", called(func)),
                        _ => unreachable!("matched above"),
                    };
                    if let Some(fate) = self.fate(i, k) {
                        let kept = fate.kept() || (self.site.moved.is_some() && fate.stored());
                        if kept && self.builds(i) && k + 1 == args.len() {
                            return Some(self.maker_keeps(i));
                        }
                        if (p.is && fate.kept()) || (p.leads && fate.kept_inside()) {
                            return Some(may_keep(who, *a));
                        }
                        continue;
                    }
                    let Inst::Call { func, .. } = i else { continue };
                    let (func, rest) = without_arena(func, args);
                    if func == "rt_chan_send" {
                        return Some(sent(*a));
                    }
                    if func == "rt_snapshot" {
                        return Some(format!(
                            "a `const` needs a copy of {}, which is not made; write \
                             `clone(..)`, or build the object without `stack`",
                            self.at()
                        ));
                    }
                    if unknown(func) {
                        return Some(may_keep(who, *a));
                    }
                    let put = puts(func) || (moves(func) && p.leads);
                    if k > 0 && rest[0] != *a && elsewhere(rest[0]) && put {
                        return Some(stored(*a));
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// The function that builds the object here keeps it as well: where.
    fn maker_keeps(&self, i: &Inst) -> String {
        let all = Around {
            m: self.m,
            types: self.types,
            keeps: self.keeps,
            index: self.index,
        };
        let makers: Vec<&str> = match i {
            Inst::CallIface { slot, .. } => {
                let tables = self.m.types.iter().map(|t| &t.vtable);
                tables
                    .filter_map(|t| t.get(*slot as usize)?.as_deref())
                    .collect()
            }
            Inst::Call { func, .. } => vec![func.as_str()],
            _ => unreachable!("not a call"),
        };
        for name in makers {
            let fi = self.index[name];
            let f = &self.m.funcs[fi];
            let room = *f.params.last().expect("the place it builds in");
            let fate = self.keeps.at(fi, room);
            if !(fate.kept() || (self.site.moved.is_some() && fate.stored())) {
                continue;
            }
            let site = StackSite {
                val: room,
                ..self.site.clone()
            };
            let made = made_by(self.m, f);
            let life = Life::of_site(&all, fi, &site, &made);
            let out = life.line_out();
            if let Some(into) = self.site.moved.filter(|_| out.is_none()) {
                return format!(
                    "the `{}` that `{}` returns may be put in something it leads to itself, so \
                     it cannot be moved into {into}; put a copy in it with `clone(..)`",
                    self.site.shown,
                    called(name)
                );
            }
            let line = out.map_or(0, |(span, _)| span.line);
            let module = &self.m.sources[fi].module;
            let of = if *module == self.source.module || module.is_empty() {
                String::new()
            } else {
                format!(" of module `{module}`")
            };
            let (name, shown) = (called(name), &self.site.shown);
            if let Some(into) = self.site.moved {
                return format!(
                    "`{name}` may keep the `{shown}` it returns (line {line}{of}), so it cannot \
                     be built in {into}; put a copy in it with `clone(..)`"
                );
            }
            return format!(
                "`{name}` may keep the `{shown}` it returns (line {line}{of}), so it cannot be \
                 built on the stack here; leave out `stack`, or build a copy with \
                 `stack(clone(..))`"
            );
        }
        self.too_unclear()
    }

    /// Follow every way through the function for a use after the end.
    fn outlives_block(&self) -> Option<Diag> {
        let f = self.f;
        let number: HashMap<_, _> = f
            .blocks
            .iter()
            .enumerate()
            .map(|(n, b)| (b.id, n))
            .collect();
        let mut into: Vec<Option<State>> = vec![None; f.blocks.len()];
        let first = number[&f.entry];
        into[first] = Some(State::default());
        let mut todo = VecDeque::from([first]);
        while let Some(n) = todo.pop_front() {
            let mut s = into[n].expect("only what was reached is looked at");
            for i in &f.blocks[n].insts {
                s = self.after(i, s);
            }
            for to in successors(&f.blocks[n].term) {
                let to = number[&to];
                let old = into[to];
                let met = State {
                    dying: s.dying || old.is_some_and(|o| o.dying),
                    dead: s.dead || old.is_some_and(|o| o.dead),
                };
                if old != Some(met) {
                    into[to] = Some(met);
                    todo.push_back(to);
                }
            }
        }
        for (n, b) in f.blocks.iter().enumerate() {
            let Some(mut s) = into[n] else { continue };
            for (k, i) in b.insts.iter().enumerate() {
                if self.late(i, s).is_some() {
                    return Some(self.too_late(s, self.source.insts[n][k]));
                }
                s = self.after(i, s);
            }
            if s.dying || s.dead {
                let mut found = false;
                term_uses_mut(&mut b.term.clone(), |v| found |= self.of(*v).any());
                if found {
                    return Some(self.too_late(s, self.source.terms[n]));
                }
            }
        }
        None
    }

    fn after(&self, i: &Inst, s: State) -> State {
        match i {
            Inst::StackEnd { vals, dead } if vals.contains(&self.site.val) => State {
                dying: !dead,
                dead: *dead,
            },
            _ if super::loops::inst_dsts(i).contains(&self.site.val) => State::default(),
            _ => s,
        }
    }

    /// What `i` uses of the object that it must not use any more.
    fn late(&self, i: &Inst, s: State) -> Option<Value> {
        if !s.dying && !s.dead {
            return None;
        }
        if let Inst::StackEnd { vals, .. } = i {
            // The end of something that still refers to it: too late too.
            return vals
                .iter()
                .copied()
                .find(|v| s.dead && *v != self.site.val && self.of(*v).any());
        }
        let v = uses(i).into_iter().find(|v| self.of(*v).any())?;
        if s.dead {
            return Some(v);
        }
        match i {
            // Its memory is there until the whole block is released.
            Inst::LoadField { .. } | Inst::EnumPayload { .. } => None,
            Inst::RcDec { .. } => self.may_look(v).then_some(v),
            // Its own destructor is meant to see it, one of a part is not.
            Inst::Call { func, .. } if func == "rt_stack_drop" => {
                let t = self.f.ty_of(v);
                let parts = match t {
                    IrTy::Ref(Rt::User(t)) => {
                        let t = &self.m.types[t as usize];
                        let payload = t.variants.iter().flat_map(|v| v.payload.iter().copied());
                        t.fields.iter().map(|(_, t)| *t).chain(payload).collect()
                    }
                    t => vec![t],
                };
                parts.into_iter().any(|t| self.sees(t)).then_some(v)
            }
            _ => Some(v),
        }
    }

    /// Whether releasing `v` may run a destructor that can see the object.
    fn may_look(&self, v: Value) -> bool {
        self.sees(self.f.ty_of(v))
    }

    fn sees(&self, t: IrTy) -> bool {
        self.types.released(t).iter().any(|t| {
            self.m.types.get(t).is_some_and(|d| {
                d.destructor.is_some()
                    && self
                        .types
                        .meet(&self.types.below(IrTy::Val(t as u32)), &self.is)
            })
        })
    }

    /// The releases at the end of this object that do nothing: what the field
    /// holds is in the frame as well, or a constant, and nobody can have put
    /// something else there.
    fn idle(&self) -> Vec<(usize, usize)> {
        let insts = || self.f.blocks.iter().flat_map(|b| &b.insts);
        let site = self.site.val;
        let fate = self.keeps.at(self.fi, site);
        if fate.changed() || fate.changed_by_call() || insts().any(|i| self.builds(i)) {
            return Vec::new();
        }
        let mut free: HashSet<Value> = self.source.stack.iter().map(|s| s.val).collect();
        for i in insts() {
            match i {
                Inst::SConst { dst, .. } | Inst::KConst { dst, .. } => {
                    free.insert(*dst);
                }
                Inst::ToIface { dst, src } if free.contains(src) => {
                    free.insert(*dst);
                }
                _ => {}
            }
        }
        // Every value that may be in a field, or in a place of the payload.
        let counted = |at: u32| {
            insts().any(|i| match i {
                Inst::StoreField { obj, val, idx, .. } => {
                    *idx == at && self.of(*obj).is && !free.contains(val)
                }
                Inst::EnumPack { dst, args, .. } => {
                    *dst == site && !free.contains(&args[at as usize])
                }
                Inst::EnumClone { dst, .. } => *dst == site,
                _ => false,
            })
        };
        let mut out = Vec::new();
        for (b, block) in self.f.blocks.iter().enumerate() {
            let mut dying = false;
            for (i, pair) in block.insts.windows(2).enumerate() {
                match pair {
                    [Inst::StackEnd { vals, dead: false }, _] => dying = vals[..] == [site],
                    [Inst::LoadField { dst, obj, idx, .. }
                    | Inst::EnumPayload { dst, obj, idx, .. }, Inst::RcDec { val }]
                        if dying && *obj == site && val == dst && !counted(*idx) =>
                    {
                        out.extend([(b, i), (b, i + 1)]);
                    }
                    _ => {}
                }
            }
        }
        out
    }

    fn too_late(&self, s: State, span: Span) -> Diag {
        let hint = "assign `clone(..)` of it, or build it without `stack`";
        // A local of an outer block was given the object.
        let outer = |a: &&Assigned| a.depth < self.site.depth && self.of(a.val).any();
        let mut outer = self.source.assigned.iter().filter(outer);
        let given = outer
            .clone()
            .find(|a| self.of(a.val).is)
            .or_else(|| outer.find(|a| a.span.line >= self.site.span.line));
        if let Some(a) = given.filter(|_| s.dead) {
            return Diag::new(
                a.span,
                format!("`{}` lives longer than {}; {hint}", a.name, self.at()),
            );
        }
        if s.dead {
            // Or an object of an outer block was.
            for (b, spans) in self.f.blocks.iter().zip(&self.source.insts) {
                for (i, span) in b.insts.iter().zip(spans) {
                    let put = match i {
                        Inst::StoreField { val, .. } => Some(*val),
                        Inst::Call { func, args, .. } if puts(without_arena(func, args).0) => {
                            args.iter().skip(1).copied().find(|a| self.of(*a).any())
                        }
                        _ => None,
                    };
                    if put.is_some_and(|v| self.of(v).any()) {
                        return Diag::new(
                            *span,
                            format!(
                                "this is stored in an object that lives longer than {}; store \
                                 `clone(..)` of it, or build it without `stack`",
                                self.at()
                            ),
                        );
                    }
                }
            }
            return Diag::new(span, format!("this is used after the end of {}", self.at()));
        }
        Diag::new(
            self.site.span,
            format!(
                "a destructor that runs at the end of the block may look at this `{}` after it \
                 was released; declare what refers to it after it, or build it without `stack`",
                self.site.shown
            ),
        )
    }
}

/// Whether `i` calls a function of the program that builds its result in
/// `room`.
pub(super) fn builds(i: &Inst, room: Value) -> bool {
    match i {
        Inst::Call {
            func: name, args, ..
        }
        | Inst::CallIface { name, args, .. } => {
            name.ends_with(IN_ROOM) && args.last() == Some(&room)
        }
        _ => false,
    }
}

/// The content of the last argument goes into the first, the object does not.
fn moves(func: &str) -> bool {
    matches!(func, "rt_flat_push" | "rt_flat_put" | "rt_flat_set")
}

fn puts(func: &str) -> bool {
    matches!(
        func,
        "rt_list_push" | "rt_list_insert" | "rt_array_put" | "rt_index_set" | "rt_map_set"
    )
}

pub(super) fn edges(t: &Term) -> Vec<(super::ir::BlockId, &Vec<Value>)> {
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
