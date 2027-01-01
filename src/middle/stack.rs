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

use std::collections::{HashMap, VecDeque};

use super::ir::{
    without_arena, Assigned, Func, Inst, IrTy, Module, Source, StackSite, Term, Value,
};
use super::keeps::{gives_parts, made_here, made_in_arena, unknown, Fate, Keeps, Made};
use super::loops::{inst_uses_mut, successors, term_uses_mut};
use super::reach::{Set, Types};
use super::views::called;
use crate::front::diag::{Diag, Span};

pub fn check(m: &Module) -> Result<(), Diag> {
    if m.sources.iter().all(|s| s.stack.is_empty()) {
        return Ok(());
    }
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
        let mut made = made_here(m, f);
        for v in f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .filter_map(made_in_arena)
        {
            made[v.0 as usize] = Made::Elsewhere;
        }
        for site in &source.stack {
            let mut life = Life {
                m,
                f,
                source,
                site,
                types: &types,
                keeps: &keeps,
                index: &index,
                made: &made,
                is: types.held(f.ty_of(site.val)),
                part: HashMap::from([(
                    site.val,
                    Part {
                        is: true,
                        leads: false,
                    },
                )]),
                looped: false,
            };
            life.spread();
            let fate = keeps.at(fi, site.val);
            if fate.kept() || fate.returned() {
                return Err(life.outlives_function().in_module(&source.module));
            }
            if let Some(d) = life.outlives_block() {
                return Err(d.in_module(&source.module));
            }
        }
    }
    Ok(())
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
    f: &'a Func,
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
                for (k, a) in args.iter().enumerate() {
                    let p = self.of(*a);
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
                    if k > 0 && puts(func) {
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
        for (b, spans) in self.f.blocks.iter().zip(&self.source.insts) {
            for (i, span) in b.insts.iter().zip(spans) {
                if let Some(msg) = self.lets_out(i) {
                    return Diag::new(*span, msg);
                }
            }
        }
        for (b, span) in self.f.blocks.iter().zip(&self.source.terms) {
            if let Term::Ret { val: Some(v) } = &b.term {
                if self.of(*v).any() {
                    return Diag::new(*span, self.refuse("return", *v, ""));
                }
            }
        }
        Diag::new(
            self.site.span,
            format!(
                "this `{}` cannot be built on the stack: a method or a destructor that is \
                 called for it may keep it after its block has ended",
                self.site.shown
            ),
        )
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
                    if k > 0 && rest[0] != *a && elsewhere(rest[0]) && puts(func) {
                        return Some(stored(*a));
                    }
                }
                None
            }
            _ => None,
        }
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
            Inst::Call { func, .. } if func == "rt_stack_drop" => self.may_look(v).then_some(v),
            _ => Some(v),
        }
    }

    /// Whether releasing `v` may run a destructor that can see the object.
    fn may_look(&self, v: Value) -> bool {
        self.types.released(self.f.ty_of(v)).iter().any(|t| {
            self.m.types.get(t).is_some_and(|d| {
                d.destructor.is_some()
                    && self
                        .types
                        .meet(&self.types.below(IrTy::Val(t as u32)), &self.is)
            })
        })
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

fn puts(func: &str) -> bool {
    matches!(
        func,
        "rt_list_push" | "rt_list_insert" | "rt_array_put" | "rt_index_set" | "rt_map_set"
    )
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
