//! What is known about the numbers of a function: between which bounds each
//! `int` lies, how long each `Array` and `str` is, and which comparisons
//! hold where. src/middle/prove.rs removes the checks these facts rule out.
//!
//! Three kinds of fact, all about SSA values, which never change:
//!
//!   - a **range** per value: constants, masks, lengths and bytes start one,
//!     arithmetic carries it on. An overflow traps, so a checked result that
//!     exists is the exact one and lies in 64 bits. The ranges are computed
//!     upwards from nothing, loops included, and a loop's are then drawn in
//!     again by its guards.
//!   - a **bound**, `a <= b + c` for two values and a constant, that holds
//!     in a part of the function: behind one arm of a `brif` on a
//!     comparison, and after an access that did not trap. The lowering's
//!     `&&` and `||` merge a constant into a block parameter; a `brif` on
//!     such a parameter knows what the one edge that can deliver the other
//!     answer knew.
//!   - a **length** per `Array` and `str`, which cannot change, so two
//!     reads of it are one number. Two reads of the length of a `List` or of
//!     `bytes` are one number if nothing in between can have changed it
//!     (`Lengths`).
//!
//! **Why a bound between two values of a loop can be trusted.** A bound is
//! only ever used where the definitions of both its values dominate. Then
//! both hold the instance the comparison saw: were one of them defined again
//! since, the comparison would have run again too.

use crate::middle::hoist::{is_opaque, transparent_funcs};
use crate::middle::ir::{
    plain_call, without_arena, ArithOp, BlockId, Cmp, Func, Inst, IrTy, Module, Rt, StaticObj,
    Term, Value,
};
use crate::middle::loops::{reverse_postorder, Doms};
use crate::middle::world::World;
use std::collections::{HashMap, HashSet};

/// Longer than anything in memory: a length counts bytes or more, and no
/// 64-bit machine gives a program more than 2^56 of them.
pub const MAX_LEN: i64 = 1 << 56;

/// The numbers from `lo` to `hi`, both included; none when `lo > hi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub lo: i64,
    pub hi: i64,
}

impl Range {
    pub const ALL: Range = Range::new(i64::MIN, i64::MAX);
    pub const NONE: Range = Range::new(i64::MAX, i64::MIN);
    pub const LEN: Range = Range::new(0, MAX_LEN);

    pub const fn new(lo: i64, hi: i64) -> Range {
        Range { lo, hi }
    }

    /// The part of `lo..=hi` that fits in an `int`.
    fn clip(lo: i128, hi: i128) -> Range {
        let (min, max) = (i64::MIN as i128, i64::MAX as i128);
        if lo > max || hi < min || lo > hi {
            return Range::NONE;
        }
        Range::new(lo.max(min) as i64, hi.min(max) as i64)
    }

    /// `lo..=hi` if all of it fits in an `int`, and every `int` if not.
    fn exact(lo: i128, hi: i128) -> Range {
        if fits(lo, hi) {
            Range::new(lo as i64, hi as i64)
        } else {
            Range::ALL
        }
    }

    pub fn is_none(self) -> bool {
        self.lo > self.hi
    }

    pub fn join(self, o: Range) -> Range {
        if self.is_none() {
            o
        } else if o.is_none() {
            self
        } else {
            Range::new(self.lo.min(o.lo), self.hi.max(o.hi))
        }
    }

    pub fn meet(self, o: Range) -> Range {
        let r = Range::new(self.lo.max(o.lo), self.hi.min(o.hi));
        if r.is_none() {
            Range::NONE
        } else {
            r
        }
    }

    fn shift(self, k: i64) -> Range {
        if self.is_none() {
            return self;
        }
        Range::clip(self.lo as i128 + k as i128, self.hi as i128 + k as i128)
    }

    pub fn has(self, x: i64) -> bool {
        self.lo <= x && x <= self.hi
    }

    pub fn within(self, o: Range) -> bool {
        !self.is_none() && o.lo <= self.lo && self.hi <= o.hi
    }
}

fn fits(lo: i128, hi: i128) -> bool {
    lo >= i64::MIN as i128 && hi <= i64::MAX as i128
}

/// What is known of a value wherever it is: its range for an `int`, the
/// range of its length for an `Array` or a `str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub val: Range,
    pub len: Range,
}

impl Known {
    pub const ANY: Known = Known {
        val: Range::ALL,
        len: Range::LEN,
    };
    pub const NOTHING: Known = Known {
        val: Range::NONE,
        len: Range::NONE,
    };

    pub fn join(self, o: Known) -> Known {
        Known {
            val: self.val.join(o.val),
            len: self.len.join(o.len),
        }
    }
}

/// Whether an object of this type has one length for as long as it lives. An
/// array of structs gets its items one by one, but before the program has it.
pub fn one_length(t: IrTy) -> bool {
    matches!(t, IrTy::Ref(Rt::Array(_) | Rt::FlatArray(_) | Rt::Str))
}

/// Which instructions can change how long a `List`, a `FlatList` or `bytes`
/// is, or what a field holds: every one, and every call, that is not known
/// to change neither. A new function of the runtime counts as one that
/// changes everything until src/middle/hoist.rs, `SAFE_CALLS`, names it.
pub struct Lengths<'m> {
    m: &'m Module,
    transparent: HashSet<String>,
    destructors: bool,
}

impl<'m> Lengths<'m> {
    /// Needs `ordered::mark` to have been over the module.
    pub fn new(m: &'m Module) -> Lengths<'m> {
        Lengths {
            m,
            transparent: transparent_funcs(m),
            destructors: m.types.iter().any(|t| t.destructor.is_some()),
        }
    }

    fn can_change(&self, f: &Func, i: &Inst) -> bool {
        match i {
            // Only the program's own code can, in a destructor.
            Inst::RcDec { val } => {
                self.destructors
                    && match f.ty_of(*val) {
                        IrTy::Ref(Rt::Str | Rt::Bytes) => !self.m.arena_types.is_empty(),
                        t => (t.type_id()).is_none_or(|t| self.m.types[t as usize].ordered),
                    }
            }
            Inst::StackEnd { .. } => self.destructors,
            i => is_opaque(i, &self.transparent),
        }
    }

    /// At the start of each block, the last place where a length, or with
    /// `stores` a field, may have changed: behind an instruction, or the
    /// start of a block, where ways with different last places meet.
    fn last_changes(&self, f: &Func, flow: &Flow, stores: bool) -> Vec<Point> {
        let mut at: Vec<Option<Point>> = vec![None; f.blocks.len()];
        at[f.entry.0 as usize] = Some((f.entry.0, 0));
        let inner: Vec<Option<Point>> = (f.blocks.iter())
            .map(|b| {
                let change = |i: &Inst| {
                    self.can_change(f, i) || stores && matches!(i, Inst::StoreField { .. })
                };
                let last = b.insts.iter().rposition(change)?;
                Some((b.id.0, last + 1))
            })
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &flow.order {
                let own = Some((b.0, 0));
                if at[b.0 as usize] == own {
                    continue;
                }
                let mut new = None;
                for &e in &flow.into[b.0 as usize] {
                    let p = flow.edges[e as usize].from.0 as usize;
                    let out = inner[p].or(at[p]);
                    if new.is_none() {
                        new = out;
                    } else if out.is_some() && out != new {
                        new = own;
                    }
                }
                changed |= new != at[b.0 as usize];
                at[b.0 as usize] = new;
            }
        }
        at.into_iter().map(|p| p.unwrap_or((0, 0))).collect()
    }
}

/// A quantity: the `int` value `v` (number `v`), the length of the object
/// `v` (`n + v`, for the `n` values of the function), zero (`2 n`), or,
/// behind that, the length of a `List` or `bytes` between two changes.
type Sym = u32;

/// A place in the function: before instruction `.1` of block `.0`, or on an
/// edge, which has a number behind those of the blocks.
pub type Point = (u32, usize);

const END: usize = usize::MAX;

#[derive(Debug, Clone, Copy)]
struct Bound {
    other: Sym,
    by: i64,
    /// From where on it holds, and where the comparison was.
    from: Point,
    at: Point,
}

/// A comparison that holds on an edge.
#[derive(Debug, Clone, Copy)]
struct Fact {
    cmp: Cmp,
    a: Value,
    b: Value,
    at: Point,
}

struct Edge {
    from: BlockId,
    /// Which of the terminator's argument lists.
    els: bool,
    dead: bool,
    /// What the comparison at its start has to say for it to be taken.
    when: Option<(Cmp, Value, Value)>,
}

#[derive(Clone, Copy)]
enum Def {
    None,
    Param(u32, u32),
    Inst(u32, u32),
    /// What a field holds from this point on, until it may change.
    Held(u32, usize),
}

/// The shape of a function: everything about it that does not depend on
/// what is known of the rest of the program.
pub struct Flow {
    n: u32,
    order: Vec<BlockId>,
    /// Whether a block can come before one that leads to it.
    cyclic: bool,
    edges: Vec<Edge>,
    /// The edges into each block.
    into: Vec<Vec<u32>>,
    /// Numbers of a walk over the dominator tree of blocks and edges.
    span: Vec<(u32, u32)>,
    def: Vec<Def>,
    /// Each value as a quantity and a constant.
    sum: Vec<(Sym, i64)>,
    /// The name an object was first given.
    root: Vec<Value>,
    above: Vec<Vec<Bound>>,
    below: Vec<Vec<Bound>>,
    differs: Vec<Vec<Bound>>,
    steps: Vec<i64>,
    /// From where on each length of a `List` or `bytes` exists, and which it
    /// is for an access to one.
    spans: Vec<Point>,
    lens: HashMap<(u32, u32), Sym>,
    /// The same by the object and the change before.
    since: HashMap<(Value, Point), Sym>,
    /// The values that stand for what a field holds, behind those of the
    /// function, and the field of each.
    held: Vec<(u32, u32)>,
}

const NOWHERE: (u32, u32) = (u32::MAX, 0);

/// Most facts an edge takes over from behind a `&&`.
const MOST_FACTS: usize = 64;

impl Flow {
    pub fn new(f: &Func, lengths: &Lengths) -> Flow {
        // A value for each, and one more for the field behind each load.
        let insts = f.blocks.iter().flat_map(|b| &b.insts);
        let loads = insts.filter(|i| matches!(i, Inst::LoadField { .. }));
        let n = (f.types.len() + loads.count()) as u32;
        let doms = Doms::new(f);
        let order = reverse_postorder(f);
        let blocks = f.blocks.len();
        let mut bools: Vec<Option<bool>> = vec![None; n as usize];
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            if let Inst::BConst { dst, val } = i {
                bools[dst.0 as usize] = Some(*val);
            }
        }
        let mut edges = Vec::new();
        let mut into: Vec<Vec<u32>> = vec![Vec::new(); blocks];
        for &b in &order {
            let mut edge = |to: BlockId, els: bool, dead: bool| {
                into[to.0 as usize].push(edges.len() as u32);
                edges.push(Edge {
                    from: b,
                    els,
                    dead,
                    when: None,
                });
            };
            match &f.blocks[b.0 as usize].term {
                Term::Jump { to, .. } => edge(*to, false, false),
                Term::Brif {
                    cond, then, els, ..
                } => {
                    let known = bools[cond.0 as usize];
                    edge(*then, false, known == Some(false));
                    edge(*els, true, known == Some(true));
                }
                Term::Ret { .. } => {}
            }
        }
        // The tree: an edge hangs under the block it leaves, a block under
        // its only edge, or else under its immediate dominator.
        let mut children: Vec<Vec<u32>> = vec![Vec::new(); blocks + edges.len()];
        for (e, edge) in edges.iter().enumerate() {
            children[edge.from.0 as usize].push((blocks + e) as u32);
        }
        for &b in &order {
            match into[b.0 as usize][..] {
                [e] if b != f.entry => children[blocks + e as usize].push(b.0),
                _ => {
                    if let Some(d) = doms.idom(b) {
                        children[d.0 as usize].push(b.0);
                    }
                }
            }
        }
        let mut span = vec![NOWHERE; blocks + edges.len()];
        let mut clock = 0;
        let mut todo = vec![(f.entry.0, false)];
        while let Some((x, done)) = todo.pop() {
            clock += 1;
            if done {
                span[x as usize].1 = clock;
                continue;
            }
            span[x as usize].0 = clock;
            todo.push((x, true));
            todo.extend(children[x as usize].iter().map(|c| (*c, false)));
        }
        let mut place = vec![0; blocks];
        for (i, b) in order.iter().enumerate() {
            place[b.0 as usize] = i;
        }
        let cyclic = order.iter().any(|b| {
            (into[b.0 as usize].iter())
                .any(|e| place[edges[*e as usize].from.0 as usize] >= place[b.0 as usize])
        });
        let mut flow = Flow {
            n,
            order,
            cyclic,
            edges,
            into,
            span,
            def: vec![Def::None; n as usize],
            sum: (0..n).map(|v| (v, 0)).collect(),
            root: (0..n).map(Value).collect(),
            above: Vec::new(),
            below: Vec::new(),
            differs: Vec::new(),
            steps: vec![-1, 0],
            spans: Vec::new(),
            lens: HashMap::new(),
            since: HashMap::new(),
            held: Vec::new(),
        };
        flow.name(f, lengths);
        let syms = flow.syms();
        flow.above = vec![Vec::new(); syms];
        flow.below = vec![Vec::new(); syms];
        flow.differs = vec![Vec::new(); syms];
        flow.compare(f, &doms, &bools);
        flow
    }

    fn zero(&self) -> Sym {
        2 * self.n
    }

    fn syms(&self) -> usize {
        self.zero() as usize + 1 + self.spans.len()
    }

    fn len_of(&self, obj: Value) -> Sym {
        self.n + self.root[obj.0 as usize].0
    }

    /// From where on a quantity exists; zero always does.
    fn home(&self, s: Sym) -> Option<Point> {
        if s == self.zero() {
            return None;
        }
        if s > self.zero() {
            return Some(self.spans[(s - self.zero() - 1) as usize]);
        }
        self.born((s % self.n) as usize)
    }

    /// Of the definition of `obj` and a change, both of which dominate one
    /// place, the one that comes later.
    fn later(&self, obj: Value, since: Point) -> Point {
        match self.born(obj.0 as usize) {
            Some(born) if self.reaches(since, born) => born,
            _ => since,
        }
    }

    fn born(&self, v: usize) -> Option<Point> {
        match self.def[v] {
            Def::None => None,
            Def::Param(b, _) => Some((b, 0)),
            Def::Inst(b, k) => Some((b, k as usize + 1)),
            Def::Held(b, k) => Some((b, k)),
        }
    }

    /// Whether what holds from `from` on holds at `p`.
    fn reaches(&self, from: Point, p: Point) -> bool {
        if from.0 == p.0 {
            return from.1 <= p.1;
        }
        let (a, b) = (self.span[from.0 as usize], self.span[p.0 as usize]);
        a.0 < b.0 && b.1 < a.1
    }

    /// Whether quantity `s` has the same value all the time from its
    /// definition to `p`, for which the definition has to dominate `p`.
    fn in_scope(&self, s: Sym, p: Point) -> bool {
        s == self.zero() || self.home(s).is_some_and(|from| self.reaches(from, p))
    }

    /// The definitions, and each value in terms of others.
    fn name(&mut self, f: &Func, lengths: &Lengths) {
        let fixed = |v: Value| one_length(f.ty_of(v));
        let changes = lengths.last_changes(f, self, false);
        let stores = lengths.last_changes(f, self, true);
        // Nothing changes what a view leads to.
        let mut frozen: HashSet<Value> = f.frozen_params.iter().copied().collect();
        // The fields read or written so far: of what, which, since which
        // change, and the value that stands for what is in there.
        let mut fields: HashMap<(Value, u32, u32, Point), Value> = HashMap::new();
        for bi in 0..self.order.len() {
            let b = &f.blocks[self.order[bi].0 as usize];
            // The one value a parameter of a block with one edge can have.
            let only = match self.into[b.id.0 as usize][..] {
                [e] if b.id != f.entry => Some(self.args(f, e)),
                _ => None,
            };
            for (k, p) in b.params.iter().enumerate() {
                self.def[p.0 as usize] = Def::Param(b.id.0, k as u32);
                if let Some(args) = only {
                    self.sum[p.0 as usize] = self.sum[args[k].0 as usize];
                    self.root[p.0 as usize] = self.root[args[k].0 as usize];
                }
            }
            let mut change = changes[b.id.0 as usize];
            let mut store = stores[b.id.0 as usize];
            for (k, i) in b.insts.iter().enumerate() {
                if let Inst::Call { dst, func, args } = i {
                    let len = matches!(func.as_str(), "rt_len_of" | "rt_bytes_len" | "rt_flat_len");
                    let access = matches!(
                        func.as_str(),
                        "rt_index_get"
                            | "rt_index_set"
                            | "rt_bytes_get"
                            | "rt_bytes_set"
                            | "rt_flat_at"
                    );
                    if (len || access) && !fixed(args[0]) {
                        let obj = self.root[args[0].0 as usize];
                        let since = if frozen.contains(&obj) {
                            (f.entry.0, 0)
                        } else {
                            change
                        };
                        let next = self.syms() as Sym;
                        let sym = *self.since.entry((obj, since)).or_insert(next);
                        if sym == next {
                            self.spans.push(self.later(obj, since));
                        }
                        match dst {
                            Some(d) if len => self.sum[d.0 as usize] = (sym, 0),
                            _ => {
                                self.lens.insert((b.id.0, k as u32), sym);
                            }
                        }
                    }
                }
                let here = (b.id.0, k + 1);
                if lengths.can_change(f, i) {
                    change = here;
                    store = here;
                }
                match i {
                    Inst::LoadField { dst, obj, tid, idx } => {
                        let obj = self.root[obj.0 as usize];
                        let view = frozen.contains(&obj);
                        let since = if view { (f.entry.0, 0) } else { store };
                        let next = Value((f.types.len() + self.held.len()) as u32);
                        let v = *fields.entry((obj, *tid, *idx, since)).or_insert(next);
                        if v == next {
                            self.held.push((*tid, *idx));
                            let (b, k) = self.later(obj, since);
                            self.def[v.0 as usize] = Def::Held(b, k);
                        }
                        self.sum[dst.0 as usize] = self.sum[v.0 as usize];
                        self.root[dst.0 as usize] = self.root[v.0 as usize];
                        if view && f.ty_of(*dst).is_managed() {
                            frozen.insert(self.root[dst.0 as usize]);
                        }
                    }
                    Inst::StoreField { obj, tid, idx, val } => {
                        store = here;
                        let obj = self.root[obj.0 as usize];
                        fields.insert((obj, *tid, *idx, store), *val);
                    }
                    _ => {}
                }
                for d in crate::middle::loops::inst_dsts(i) {
                    self.def[d.0 as usize] = Def::Inst(b.id.0, k as u32);
                }
                let sum = match i {
                    Inst::IConst { dst, val } => {
                        self.steps.extend([val.saturating_sub(1), *val]);
                        self.steps.push(val.saturating_add(1));
                        Some((*dst, (self.zero(), *val)))
                    }
                    Inst::Arith { dst, op, lhs, rhs } if f.ty_of(*dst) == IrTy::I64 => {
                        let (l, r) = (self.sum[lhs.0 as usize], self.sum[rhs.0 as usize]);
                        let sum = match op {
                            ArithOp::Add if r.0 == self.zero() => l.1.checked_add(r.1),
                            ArithOp::Sub if r.0 == self.zero() => l.1.checked_sub(r.1),
                            ArithOp::Add if l.0 == self.zero() => r.1.checked_add(l.1),
                            _ => None,
                        };
                        let of = if r.0 == self.zero() { l.0 } else { r.0 };
                        sum.map(|k| (*dst, (of, k)))
                    }
                    Inst::Call {
                        dst: Some(d),
                        func,
                        args,
                    } => match func.as_str() {
                        "rt_len" | "rt_len_of" if fixed(args[0]) => {
                            Some((*d, (self.len_of(args[0]), 0)))
                        }
                        "rt_view" => {
                            self.root[d.0 as usize] = self.root[args[0].0 as usize];
                            None
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((d, s)) = sum {
                    self.sum[d.0 as usize] = s;
                }
            }
        }
        self.steps.sort_unstable();
        self.steps.dedup();
    }

    fn args<'f>(&self, f: &'f Func, e: u32) -> &'f [Value] {
        let edge = &self.edges[e as usize];
        match &f.blocks[edge.from.0 as usize].term {
            Term::Jump { args, .. } => args,
            Term::Brif { els_args, .. } if edge.els => els_args,
            Term::Brif { then_args, .. } => then_args,
            Term::Ret { .. } => unreachable!("no edge leaves a return"),
        }
    }

    /// The point on edge `e`.
    fn on(&self, e: u32) -> Point {
        (self.into.len() as u32 + e, 0)
    }

    /// Collect the bounds.
    fn compare(&mut self, f: &Func, doms: &Doms, bools: &[Option<bool>]) {
        let mut facts: Vec<Vec<Fact>> = vec![Vec::new(); self.edges.len()];
        for bi in 0..self.order.len() {
            let b = self.order[bi];
            for (k, i) in f.blocks[b.0 as usize].insts.iter().enumerate() {
                self.passed(f, i, (b.0, k + 1));
            }
            let Term::Brif {
                cond, then, els, ..
            } = &f.blocks[b.0 as usize].term
            else {
                continue;
            };
            if then == els {
                continue;
            }
            for (to, holds) in [(*then, true), (*els, false)] {
                let Some(&e) = self.into[to.0 as usize]
                    .iter()
                    .find(|e| self.edges[**e as usize].from == b)
                else {
                    continue;
                };
                if let Def::Inst(at, k) = self.def[cond.0 as usize] {
                    match &f.blocks[at as usize].insts[k as usize] {
                        Inst::ICmp { cmp, lhs, rhs, .. } if f.ty_of(*lhs) == IrTy::I64 => {
                            let cmp = if holds { *cmp } else { opposite(*cmp) };
                            self.edges[e as usize].when = Some((cmp, *lhs, *rhs));
                        }
                        _ => {}
                    }
                }
                let mut out = Vec::new();
                self.answer(f, doms, bools, &facts, (b, *cond, holds), &mut out);
                for x in &out {
                    self.learn(*x, self.on(e));
                }
                facts[e as usize] = out;
            }
        }
    }

    /// What an access that did not trap shows.
    fn passed(&mut self, f: &Func, i: &Inst, from: Point) {
        let Inst::Call { dst, func, args } = i else {
            return;
        };
        if let (
            Some(d),
            "rt_array_new" | "rt_list_repeat" | "rt_bytes_fill" | "rt_flat_array",
            [n, ..],
        ) = (dst, plain_call(func), without_arena(func, args).1)
        {
            let len = match f.ty_of(*d) {
                t if one_length(t) => Some(self.len_of(*d)),
                _ => self.since.get(&(*d, from)).copied(),
            };
            if let Some(len) = len {
                let n = self.sum[n.0 as usize];
                self.at_most((len, 0), n, 0, from, from);
                self.at_most(n, (len, 0), 0, from, from);
            }
            return;
        }
        let (index, len) = match func.as_str() {
            "rt_index_get" | "rt_index_set" | "rt_flat_at" => {
                let len = match f.ty_of(args[0]) {
                    t if one_length(t) => Some((self.len_of(args[0]), 0)),
                    _ => self.len_before(from),
                };
                (args[1], len)
            }
            "rt_str_byte_at" => (args[1], Some((self.len_of(args[0]), 0))),
            "rt_index_get_at" | "rt_bytes_get_at" | "rt_str_byte_at_ptr" => {
                (args[2], Some(self.sum[args[1].0 as usize]))
            }
            "rt_index_set_at" | "rt_bytes_set_at" => (args[3], Some(self.sum[args[2].0 as usize])),
            "rt_bytes_get" | "rt_bytes_set" => (args[1], self.len_before(from)),
            _ => return,
        };
        let index = self.sum[index.0 as usize];
        self.at_most((self.zero(), 0), index, 0, from, from);
        if let Some(len) = len {
            self.at_most(index, len, -1, from, from);
        }
    }

    /// The length of the `List` or `bytes` in the access just before `p`.
    fn len_before(&self, p: Point) -> Option<(Sym, i64)> {
        let sym = self.lens.get(&(p.0, p.1 as u32 - 1))?;
        Some((*sym, 0))
    }

    /// The comparisons behind `cond` being `holds` at the end of block `b`.
    fn answer(
        &self,
        f: &Func,
        doms: &Doms,
        bools: &[Option<bool>],
        facts: &[Vec<Fact>],
        (b, cond, holds): (BlockId, Value, bool),
        out: &mut Vec<Fact>,
    ) {
        match self.def[cond.0 as usize] {
            Def::Inst(at, k) => match &f.blocks[at as usize].insts[k as usize] {
                Inst::ICmp { cmp, lhs, rhs, .. } if f.ty_of(*lhs) == IrTy::I64 => {
                    out.push(Fact {
                        cmp: if holds { *cmp } else { opposite(*cmp) },
                        a: *lhs,
                        b: *rhs,
                        at: (b.0, END),
                    });
                }
                Inst::Not { src, .. } => self.answer(f, doms, bools, facts, (b, *src, !holds), out),
                _ => {}
            },
            // `x && y`: the answer came in over an edge. Only a parameter of
            // the branching block itself, so nothing runs in between; and
            // not if the block is a loop's, where the edge that brought it
            // could be about an earlier round.
            Def::Param(at, k) if at == b.0 => {
                let edges = &self.into[b.0 as usize];
                let round = |e: &u32| doms.dominates(b, self.edges[*e as usize].from);
                if edges.iter().any(round) {
                    return;
                }
                let mut can = edges
                    .iter()
                    .filter(|e| bools[self.args(f, **e)[k as usize].0 as usize] != Some(!holds));
                let (Some(&e), None) = (can.next(), can.next()) else {
                    return;
                };
                let arg = self.args(f, e)[k as usize];
                let from = self.edges[e as usize].from;
                self.answer(f, doms, bools, facts, (from, arg, holds), out);
                out.extend(&facts[e as usize]);
                // And what held on the way there, from the last block that
                // comes before `b` in any case.
                let mut x = from;
                while !doms.dominates(x, b) && out.len() < MOST_FACTS {
                    if let [e] = self.into[x.0 as usize][..] {
                        out.extend(&facts[e as usize]);
                    }
                    match doms.idom(x) {
                        Some(d) => x = d,
                        None => break,
                    }
                }
                out.truncate(MOST_FACTS);
            }
            _ => {}
        }
    }

    fn learn(&mut self, x: Fact, from: Point) {
        let (a, b) = (self.sum[x.a.0 as usize], self.sum[x.b.0 as usize]);
        match x.cmp {
            Cmp::Lt => self.at_most(a, b, -1, from, x.at),
            Cmp::Le => self.at_most(a, b, 0, from, x.at),
            Cmp::Gt => self.at_most(b, a, -1, from, x.at),
            Cmp::Ge => self.at_most(b, a, 0, from, x.at),
            Cmp::Eq => {
                self.at_most(a, b, 0, from, x.at);
                self.at_most(b, a, 0, from, x.at);
            }
            Cmp::Ne => {
                let by = b.1.checked_sub(a.1);
                let back = a.1.checked_sub(b.1);
                let (Some(by), Some(back)) = (by, back) else {
                    return;
                };
                let at = x.at;
                let to = |other, by| Bound {
                    other,
                    by,
                    from,
                    at,
                };
                self.differs[a.0 as usize].push(to(b.0, by));
                self.differs[b.0 as usize].push(to(a.0, back));
            }
        }
    }

    /// `a <= b + by`, wherever `from` reaches.
    fn at_most(&mut self, a: (Sym, i64), b: (Sym, i64), by: i64, from: Point, at: Point) {
        let by = (b.1.checked_sub(a.1)).and_then(|k| k.checked_add(by));
        let (Some(by), true) = (by, a.0 != b.0) else {
            return;
        };
        let to = |other| Bound {
            other,
            by,
            from,
            at,
        };
        self.above[a.0 as usize].push(to(b.0));
        self.below[b.0 as usize].push(to(a.0));
    }
}

/// An `int`, and an object, of which that much is known.
fn int(val: Range) -> Known {
    Known {
        val,
        len: Range::LEN,
    }
}

fn long(len: Range) -> Known {
    Known {
        val: Range::ALL,
        len: len.meet(Range::LEN),
    }
}

fn opposite(cmp: Cmp) -> Cmp {
    match cmp {
        Cmp::Eq => Cmp::Ne,
        Cmp::Ne => Cmp::Eq,
        Cmp::Lt => Cmp::Ge,
        Cmp::Le => Cmp::Gt,
        Cmp::Gt => Cmp::Le,
        Cmp::Ge => Cmp::Lt,
    }
}

/// What is known inside one function.
pub struct Facts<'a> {
    fi: usize,
    f: &'a Func,
    flow: &'a Flow,
    world: &'a World<'a>,
    /// By quantity.
    of: Vec<Range>,
}

/// How often a loop's values may grow by what they really do, and after that
/// by steps to the next constant of the function.
const PLAIN_ROUNDS: u32 = 2;
const STEP_ROUNDS: u32 = 8;
/// Rounds in which the guards draw the ranges in again.
const INWARD_ROUNDS: u32 = 2;
/// How many bounds in a row are followed to draw in a range, and to show a
/// relation.
const RANGE_DEPTH: u32 = 2;
const PROOF_DEPTH: u32 = 6;

impl<'a> Facts<'a> {
    /// Of function number `fi`.
    pub fn new(fi: usize, flow: &'a Flow, world: &'a World<'a>) -> Facts<'a> {
        let f = &world.m.funcs[fi];
        let zero = flow.zero() as usize;
        let mut of = vec![Range::NONE; zero];
        of.push(Range::new(0, 0));
        of.resize(flow.syms(), Range::LEN);
        for (k, (tid, idx)) in flow.held.iter().enumerate() {
            let (v, known) = (f.types.len() + k, world.field(*tid, *idx));
            of[v] = known.val;
            of[flow.n as usize + v] = known.len;
        }
        let mut facts = Facts {
            fi,
            f,
            flow,
            world,
            of,
        };
        let mut round = 0;
        while facts.round(Some(round)) && flow.cyclic {
            round += 1;
        }
        if flow.cyclic {
            for _ in 0..INWARD_ROUNDS {
                facts.round(None);
            }
        }
        facts
    }

    /// One pass over the function; `grow` is its number on the way up, and
    /// `None` on the way back. Whether anything changed.
    fn round(&mut self, grow: Option<u32>) -> bool {
        let (f, flow) = (self.f, self.flow);
        let mut changed = false;
        for &b in &flow.order {
            let block = &f.blocks[b.0 as usize];
            for (k, p) in block.params.iter().enumerate() {
                let mut new = Known::NOTHING;
                if b == f.entry {
                    new = self.world.param(self.fi, k);
                }
                for &e in &flow.into[b.0 as usize] {
                    if !self.closed(e) {
                        let arg = flow.args(f, e)[k];
                        new = new.join(self.known(arg, flow.on(e)));
                    }
                }
                let (v, l) = (p.0 as usize, (flow.n + p.0) as usize);
                let (val, len) = (self.of[v], self.of[l]);
                new = match grow {
                    Some(r) => Known {
                        val: self.widen(val, new.val, r),
                        len: self.widen(len, new.len, r).meet(Range::LEN),
                    },
                    None => Known {
                        val: val.meet(new.val),
                        len: len.meet(new.len),
                    },
                };
                changed |= new.val != val || new.len != len;
                self.of[v] = new.val;
                self.of[l] = new.len;
            }
            for (k, i) in block.insts.iter().enumerate() {
                let new = self.result(i, (b.0, k));
                for d in crate::middle::loops::inst_dsts(i) {
                    let (v, l) = (d.0 as usize, (flow.n + d.0) as usize);
                    changed |= new.val != self.of[v] || new.len != self.of[l];
                    self.of[v] = new.val;
                    self.of[l] = new.len;
                }
            }
        }
        changed
    }

    /// Whether edge `e` is never taken, as far as is known by now.
    fn closed(&self, e: u32) -> bool {
        let edge = &self.flow.edges[e as usize];
        let Some((cmp, a, b)) = edge.when else {
            return edge.dead;
        };
        let p = (edge.from.0, END);
        let (a, b) = (self.range(a, p), self.range(b, p));
        if a.is_none() || b.is_none() {
            return true;
        }
        let can = match cmp {
            Cmp::Lt => a.lo < b.hi,
            Cmp::Le => a.lo <= b.hi,
            Cmp::Gt => a.hi > b.lo,
            Cmp::Ge => a.hi >= b.lo,
            Cmp::Eq => a.lo <= b.hi && b.lo <= a.hi,
            Cmp::Ne => a.lo != a.hi || a != b,
        };
        !can
    }

    /// `old` and `new` together, in steps large enough to come to an end.
    fn widen(&self, old: Range, new: Range, round: u32) -> Range {
        let all = old.join(new);
        if all == old || old.is_none() || round < PLAIN_ROUNDS {
            return all;
        }
        let steps = &self.flow.steps;
        let small = round < STEP_ROUNDS;
        let mut r = all;
        if all.lo < old.lo {
            let i = steps.partition_point(|s| *s <= all.lo);
            r.lo = if small && i > 0 {
                steps[i - 1]
            } else {
                i64::MIN
            };
        }
        if all.hi > old.hi {
            let i = steps.partition_point(|s| *s < all.hi);
            r.hi = match steps.get(i) {
                Some(s) if small => *s,
                _ => i64::MAX,
            };
        }
        r
    }

    /// What is known of `v` at `p`.
    pub fn known(&self, v: Value, p: Point) -> Known {
        Known {
            val: self.range(v, p),
            len: self.len(v, p),
        }
    }

    pub fn range(&self, v: Value, p: Point) -> Range {
        let (s, k) = self.flow.sum[v.0 as usize];
        let own = self.of[v.0 as usize];
        if s == v.0 {
            self.quantity(s, p, RANGE_DEPTH)
        } else {
            own.meet(self.quantity(s, p, RANGE_DEPTH).shift(k))
        }
    }

    fn len(&self, obj: Value, p: Point) -> Range {
        let own = self.of[(self.flow.n + obj.0) as usize];
        own.meet(self.quantity(self.flow.len_of(obj), p, RANGE_DEPTH))
    }

    fn quantity(&self, s: Sym, p: Point, depth: u32) -> Range {
        let flow = self.flow;
        let mut r = self.of[s as usize];
        if s == flow.zero() || depth == 0 {
            return r;
        }
        let of = |b: &Bound| self.quantity(b.other, b.at, depth - 1);
        for b in &flow.above[s as usize] {
            if flow.reaches(b.from, p) {
                let o = of(b);
                if !o.is_none() {
                    r.hi = r.hi.min(o.hi.saturating_add(b.by));
                }
            }
        }
        for b in &flow.below[s as usize] {
            if flow.reaches(b.from, p) {
                let o = of(b);
                if !o.is_none() {
                    r.lo = r.lo.max(o.lo.saturating_sub(b.by));
                }
            }
        }
        for b in &flow.differs[s as usize] {
            if flow.reaches(b.from, p) {
                let o = of(b);
                if o.lo == o.hi {
                    let not = o.lo.saturating_add(b.by);
                    if r.lo == not && r.hi > not {
                        r.lo += 1;
                    } else if r.hi == not && r.lo < not {
                        r.hi -= 1;
                    }
                }
            }
        }
        r.meet(Range::ALL)
    }

    /// Whether `a <= b + by` for certain at `p`.
    pub fn at_most(&self, a: Value, b: Value, by: i64, p: Point) -> bool {
        let (a, b) = (self.flow.sum[a.0 as usize], self.flow.sum[b.0 as usize]);
        self.related(a, b, by, p)
    }

    /// Whether the index `i` of the access to `obj` at `p` is below its
    /// length.
    pub fn below_len(&self, i: Value, obj: Value, p: Point) -> bool {
        let i = self.flow.sum[i.0 as usize];
        let len = match self.f.ty_of(obj) {
            t if one_length(t) => Some((self.flow.len_of(obj), 0)),
            _ => self.flow.len_before((p.0, p.1 + 1)),
        };
        len.is_some_and(|len| self.related(i, len, -1, p))
    }

    fn related(&self, a: (Sym, i64), b: (Sym, i64), by: i64, p: Point) -> bool {
        let by = (b.1.checked_sub(a.1)).and_then(|k| k.checked_add(by));
        by.is_some_and(|by| self.show(a.0, b.0, by, p, PROOF_DEPTH, &mut Vec::new()))
    }

    /// `x <= y + by` at `p`. `rounds` are the loop values this is asked for
    /// already, each with what was to be shown: coming back to one of them
    /// with nothing more to show proves the step of an induction.
    fn show(
        &self,
        x: Sym,
        y: Sym,
        by: i64,
        p: Point,
        depth: u32,
        rounds: &mut Vec<(Sym, i64)>,
    ) -> bool {
        let flow = self.flow;
        if x == y {
            return by >= 0;
        }
        let (rx, ry) = (
            self.quantity(x, p, RANGE_DEPTH),
            self.quantity(y, p, RANGE_DEPTH),
        );
        if rx.is_none() || ry.is_none() {
            return false;
        }
        if rx.hi as i128 <= ry.lo as i128 + by as i128 {
            return true;
        }
        if let Some((_, asked)) = rounds.iter().find(|(s, _)| *s == x) {
            return by >= *asked;
        }
        if depth == 0 {
            return false;
        }
        for b in &flow.above[x as usize] {
            if flow.reaches(b.from, p) && flow.in_scope(b.other, p) {
                if let Some(rest) = by.checked_sub(b.by) {
                    if self.show(b.other, y, rest, p, depth - 1, rounds) {
                        return true;
                    }
                }
            }
        }
        if x >= flow.n {
            return false;
        }
        match flow.def[x as usize] {
            Def::Param(b, k) if b != self.f.entry.0 => {
                // Across the block's start, so `y` has to be older than it.
                let older = match flow.home(y) {
                    None => y == flow.zero(),
                    Some((h, _)) => h != b && flow.reaches((h, END), (b, 0)),
                };
                if !older {
                    return false;
                }
                rounds.push((x, by));
                let ok = flow.into[b as usize].iter().all(|&e| {
                    let (s, c) = flow.sum[flow.args(self.f, e)[k as usize].0 as usize];
                    self.closed(e)
                        || by.checked_sub(c).is_some_and(|rest| {
                            self.show(s, y, rest, flow.on(e), depth - 1, rounds)
                        })
                });
                rounds.pop();
                ok
            }
            Def::Inst(b, k) => {
                let at = (b, k as usize);
                let Inst::Arith { op, lhs, rhs, .. } = &self.f.blocks[b as usize].insts[k as usize]
                else {
                    return false;
                };
                let (l, r) = (self.range(*lhs, at), self.range(*rhs, at));
                // `x <= z + more` for an operand `z`.
                let step = match op {
                    ArithOp::Sub => Some((*lhs, r.lo.checked_neg())),
                    ArithOp::Div if l.lo >= 0 && r.lo >= 1 => Some((*lhs, Some(0))),
                    ArithOp::Shr if l.lo >= 0 => Some((*lhs, Some(0))),
                    ArithOp::Rem if r.lo >= 1 => Some((*rhs, Some(-1))),
                    ArithOp::And if r.lo >= 0 => Some((*rhs, Some(0))),
                    ArithOp::And if l.lo >= 0 => Some((*lhs, Some(0))),
                    _ => None,
                };
                let Some((z, Some(more))) = step else {
                    return false;
                };
                let (s, c) = flow.sum[z.0 as usize];
                (by.checked_sub(more))
                    .and_then(|rest| rest.checked_sub(c))
                    .is_some_and(|rest| self.show(s, y, rest, p, depth - 1, rounds))
            }
            _ => false,
        }
    }

    /// What is known of the values an instruction makes.
    fn result(&self, i: &Inst, p: Point) -> Known {
        match i {
            Inst::IConst { val, .. } => int(Range::new(*val, *val)),
            Inst::Arith { dst, op, lhs, rhs } if self.f.ty_of(*dst) == IrTy::I64 => {
                let (l, r) = (self.range(*lhs, p), self.range(*rhs, p));
                let mut out = arith(*op, l, r);
                if *op == ArithOp::Sub && out.lo < 0 && self.at_most(*rhs, *lhs, 0, p) {
                    out.lo = 0;
                }
                int(out)
            }
            Inst::BitCount { .. } => int(Range::new(0, 64)),
            Inst::SConst { idx, .. } => {
                let n = self.world.m.strings[*idx as usize].len() as i64;
                long(Range::new(n, n))
            }
            Inst::KConst { idx, .. } => match &self.world.m.statics[*idx as usize] {
                StaticObj::Array { slots, .. } => {
                    let n = slots.len() as i64;
                    long(Range::new(n, n))
                }
                StaticObj::FlatArray { items, .. } => {
                    let n = items.len() as i64;
                    long(Range::new(n, n))
                }
                _ => Known::ANY,
            },
            Inst::LoadField { tid, idx, .. } => self.world.field(*tid, *idx),
            Inst::Call {
                dst: Some(d),
                func,
                args,
            } => self.call(*d, func, args, p),
            _ => Known::ANY,
        }
    }

    fn call(&self, d: Value, func: &str, args: &[Value], p: Point) -> Known {
        if let Some(known) = self.world.result(func) {
            return known;
        }
        let (func, args) = without_arena(func, args);
        match func {
            "rt_len" | "rt_len_of" | "rt_flat_len" => match self.f.ty_of(args[0]) {
                t if one_length(t) => int(self.len(args[0], p)),
                _ => int(Range::LEN),
            },
            "rt_bytes_len" | "rt_map_len" | "rt_map_slots" | "rt_map_end" => int(Range::LEN),
            "rt_str_byte_at" | "rt_str_byte_at_ptr" | "rt_bytes_get" | "rt_bytes_get_at" => {
                int(Range::new(0, 255))
            }
            "rt_array_new" | "rt_array_blank" | "rt_flat_array" => long(self.range(args[0], p)),
            "rt_view" | "rt_snapshot" | "rt_clone" | "rt_seq_clone"
                if self.f.ty_of(d) == self.f.ty_of(args[0]) =>
            {
                long(self.len(args[0], p))
            }
            "rt_index_get" | "rt_index_get_at" if self.f.ty_of(d) == IrTy::I64 => {
                int(self.element(args[0]))
            }
            "rt_list_pop" | "rt_list_remove_at" if self.f.ty_of(d) == IrTy::I64 => {
                int(self.element(args[0]))
            }
            _ => Known::ANY,
        }
    }

    /// The elements of the sequence `from`, which is the object or the
    /// address of its first element.
    fn element(&self, from: Value) -> Range {
        let inst = |v: Value| match self.flow.def[v.0 as usize] {
            Def::Inst(b, k) => Some(&self.f.blocks[b as usize].insts[k as usize]),
            _ => None,
        };
        let mut obj = from;
        if let Some(Inst::Call { func, args, .. }) = inst(from) {
            if func == "rt_seq_data_addr" {
                obj = args[0];
            }
        }
        if self.f.ty_of(obj) == IrTy::I64 {
            return Range::ALL;
        }
        self.world.elements(self.fi, obj)
    }

    /// Whether the checked operation cannot trap at `p`, and if both its
    /// operands are never negative.
    pub fn cannot_trap(&self, op: ArithOp, lhs: Value, rhs: Value, p: Point) -> Option<bool> {
        let (l, r) = (self.range(lhs, p), self.range(rhs, p));
        if l.is_none() || r.is_none() {
            return None;
        }
        // `!= 0` inside a range that has both signs is a guard.
        let ok = never_traps(op, l, r)
            || matches!(op, ArithOp::Div | ArithOp::Rem)
                && self.differs_from_zero(rhs, p)
                && !least_by_minus_one(l, r);
        ok.then_some(l.lo >= 0 && r.lo >= 0)
    }

    fn differs_from_zero(&self, v: Value, p: Point) -> bool {
        let flow = self.flow;
        let (s, k) = flow.sum[v.0 as usize];
        (flow.differs[s as usize].iter())
            .any(|b| b.other == flow.zero() && b.by == -k && flow.reaches(b.from, p))
    }
}

/// The least and the greatest exact result.
fn corners(op: ArithOp, l: Range, r: Range) -> (i128, i128) {
    let (a, b) = (l.lo as i128, l.hi as i128);
    let (c, d) = (r.lo as i128, r.hi as i128);
    match op {
        ArithOp::Add | ArithOp::WrapAdd => (a + c, b + d),
        ArithOp::Sub | ArithOp::WrapSub => (a - d, b - c),
        _ => {
            let all = [a * c, a * d, b * c, b * d];
            let lo = all.iter().min().expect("four corners");
            let hi = all.iter().max().expect("four corners");
            (*lo, *hi)
        }
    }
}

/// Whether the division of the least `int` by -1, which has no result, is
/// among those of `l` by `r`.
fn least_by_minus_one(l: Range, r: Range) -> bool {
    l.has(i64::MIN) && r.has(-1)
}

/// Whether the checked `op` traps for no pair of numbers in `l` and `r`.
pub fn never_traps(op: ArithOp, l: Range, r: Range) -> bool {
    match op {
        ArithOp::Add | ArithOp::Sub | ArithOp::Mul => {
            let (lo, hi) = corners(op, l, r);
            fits(lo, hi)
        }
        ArithOp::Div | ArithOp::Rem => !r.has(0) && !least_by_minus_one(l, r),
        ArithOp::Shl | ArithOp::Shr => r.within(Range::new(0, 63)),
        _ => false,
    }
}

/// The result of an operation that did not trap.
pub fn arith(op: ArithOp, l: Range, r: Range) -> Range {
    if l.is_none() || r.is_none() {
        return Range::NONE;
    }
    match op {
        ArithOp::Add | ArithOp::Sub | ArithOp::Mul => {
            let (lo, hi) = corners(op, l, r);
            Range::clip(lo, hi)
        }
        ArithOp::WrapAdd | ArithOp::WrapSub | ArithOp::WrapMul => {
            let (lo, hi) = corners(op, l, r);
            Range::exact(lo, hi)
        }
        ArithOp::UMulHigh if l.lo >= 0 && r.lo >= 0 => {
            Range::new(0, ((l.hi as i128 * r.hi as i128) >> 64) as i64)
        }
        ArithOp::Rotr32 | ArithOp::Rotl32 => Range::new(0, u32::MAX as i64),
        // Made from facts, not read by them.
        ArithOp::UMulHigh | ArithOp::Plain(_) => Range::ALL,
        ArithOp::Div => {
            // By the negative divisors and the positive ones, where the
            // ends of both ranges give the ends of the result.
            let part = |d: Range| {
                if d.is_none() {
                    return Range::NONE;
                }
                let of = |a: i64, b: i64| a as i128 / b as i128;
                let all = [
                    of(l.lo, d.lo),
                    of(l.lo, d.hi),
                    of(l.hi, d.lo),
                    of(l.hi, d.hi),
                ];
                let lo = all.iter().min().expect("four corners");
                let hi = all.iter().max().expect("four corners");
                Range::clip(*lo, *hi)
            };
            let neg = r.meet(Range::new(i64::MIN, -1));
            let pos = r.meet(Range::new(1, i64::MAX));
            part(neg).join(part(pos))
        }
        ArithOp::Rem => {
            // Smaller than the divisor, no further from zero than the
            // dividend, and with the dividend's sign.
            let most = (r.lo as i128).abs().max((r.hi as i128).abs()) - 1;
            let lo = if l.lo < 0 {
                (-most).max(l.lo as i128)
            } else {
                0
            };
            let hi = if l.hi > 0 { most.min(l.hi as i128) } else { 0 };
            Range::clip(lo, hi)
        }
        ArithOp::And => match (l.lo >= 0, r.lo >= 0) {
            (true, true) => Range::new(0, l.hi.min(r.hi)),
            (true, false) => Range::new(0, l.hi),
            (false, true) => Range::new(0, r.hi),
            (false, false) => bits(l, r),
        },
        ArithOp::Or | ArithOp::Xor => bits(l, r),
        ArithOp::Shl => {
            let n = r.meet(Range::new(0, 63));
            if n.is_none() {
                return Range::NONE;
            }
            let at = |v: i64, n: i64| (v as i128) << n;
            let lo = at(l.lo, if l.lo < 0 { n.hi } else { n.lo });
            let hi = at(l.hi, if l.hi < 0 { n.lo } else { n.hi });
            Range::exact(lo, hi)
        }
        ArithOp::Shr => {
            let n = r.meet(Range::new(0, 63));
            if n.is_none() {
                return Range::NONE;
            }
            let lo = l.lo >> if l.lo < 0 { n.lo } else { n.hi };
            let hi = l.hi >> if l.hi < 0 { n.hi } else { n.lo };
            Range::new(lo, hi)
        }
    }
}

/// The result of a bit operation on numbers of as many bits: no more bits.
fn bits(l: Range, r: Range) -> Range {
    let size = |v: i64| 64 - if v < 0 { !v } else { v }.leading_zeros();
    let most = [l.lo, l.hi, r.lo, r.hi].map(size);
    let most = *most.iter().max().expect("four ends");
    let hi = if most >= 63 {
        i64::MAX
    } else {
        (1 << most) - 1
    };
    let lo = if l.lo >= 0 && r.lo >= 0 { 0 } else { !hi };
    Range::new(lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPS: [ArithOp; 16] = [
        ArithOp::Add,
        ArithOp::Sub,
        ArithOp::Mul,
        ArithOp::Div,
        ArithOp::Rem,
        ArithOp::And,
        ArithOp::Or,
        ArithOp::Xor,
        ArithOp::Shl,
        ArithOp::Shr,
        ArithOp::WrapAdd,
        ArithOp::WrapSub,
        ArithOp::WrapMul,
        ArithOp::UMulHigh,
        ArithOp::Rotr32,
        ArithOp::Rotl32,
    ];

    /// The result, or `None` for a trap, as runtime/rt.h defines it.
    fn run(op: ArithOp, a: i64, b: i64) -> Option<i64> {
        let count = (0..64).contains(&b);
        match op {
            ArithOp::Add => a.checked_add(b),
            ArithOp::Sub => a.checked_sub(b),
            ArithOp::Mul => a.checked_mul(b),
            ArithOp::Div => a.checked_div(b),
            ArithOp::Rem => a.checked_rem(b),
            ArithOp::And => Some(a & b),
            ArithOp::Or => Some(a | b),
            ArithOp::Xor => Some(a ^ b),
            ArithOp::Shl => count.then(|| a.wrapping_shl(b as u32)),
            ArithOp::Shr => count.then(|| a >> b),
            ArithOp::WrapAdd => Some(a.wrapping_add(b)),
            ArithOp::WrapSub => Some(a.wrapping_sub(b)),
            ArithOp::WrapMul => Some(a.wrapping_mul(b)),
            ArithOp::UMulHigh => Some(((a as u64 as u128 * b as u64 as u128) >> 64) as i64),
            ArithOp::Rotr32 | ArithOp::Rotl32 if !(0..32).contains(&b) => None,
            ArithOp::Rotr32 => Some((a as u32).rotate_right(b as u32) as i64),
            ArithOp::Rotl32 => Some((a as u32).rotate_left(b as u32) as i64),
            ArithOp::Plain(_) => unreachable!("not in the list"),
        }
    }

    /// Every result of every pair of numbers in two ranges lies in the range
    /// computed for them: small ranges completely, and the ends of large.
    #[test]
    fn a_range_holds_every_result() {
        let small: Vec<i64> = (-5..=5).collect();
        let large = [
            i64::MIN,
            i64::MIN + 1,
            -(1 << 32),
            -1,
            0,
            1,
            63,
            64,
            (1 << 32) - 1,
            i64::MAX - 1,
            i64::MAX,
        ];
        for ends in [&small[..], &large[..]] {
            for op in OPS {
                for (i, &a) in ends.iter().enumerate() {
                    for (j, &b) in ends.iter().enumerate().skip(i) {
                        for (k, &c) in ends.iter().enumerate() {
                            for (n, &d) in ends.iter().enumerate().skip(k) {
                                let r = arith(op, Range::new(a, b), Range::new(c, d));
                                for &x in &ends[i..=j] {
                                    for &y in &ends[k..=n] {
                                        if let Some(z) = run(op, x, y) {
                                            assert!(
                                                r.lo <= z && z <= r.hi,
                                                "{op:?} {x} {y} = {z}, not in {r:?}"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
