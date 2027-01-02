//! A second version of a recursive function whose depth a parameter bounds.
//!
//! `fib(n)` calls itself with a smaller `n` until `n < 2`, so `fib(35)` is at
//! most 35 calls deep, and its result is at most 9 227 465. Nothing inside it
//! has to be checked on each of its 30 million calls: one look at `n` and at
//! the stack on the way in says it for all of them.
//!
//! This pass finds such a function `f`, an `int` parameter `n` of it and three
//! numbers `lo <= base < most`:
//!
//!   - with `n` in `lo..=base`, `f` does not call itself;
//!   - with any `n` in `base + 1 ..= most`, each call of itself has an `n` that
//!     is smaller, and not below `lo`.
//!
//! From `n` it is then at most `n - base + 1` levels deep. `f` gets a copy,
//! `f$fast` (`ir::FAST`), which calls itself, and a new first block:
//!
//!     if rt_stack_fits(n, lo, base, most, frame) { return f$fast(..) }
//!
//! where `frame` is what one level takes with what it calls besides itself
//! (src/middle/probe.rs, `frame_bound` and `known_below`).
//! Otherwise `f` runs as it is, with its checks, and asks again one level
//! further down: `fib(100)` is soon below `most`.
//!
//! **How the numbers are found.** The function is evaluated by the compiler
//! with ranges in the place of numbers: once for all of `lo..=base`, then for
//! every `n` up to `most`, one after the other. The other parameters, and
//! everything that is no `int`, can be anything. With `n` known, a test of it
//! is decided, and the calls of itself give the range that was found for the
//! smaller `n`. An arithmetic check that cannot fire for any of them is left
//! out of the copy. The first `n` where one could ends the search, which is
//! 92 for `fib`, unless that comes so early that the check is better kept.
//!
//! Nothing here depends on what the function does besides: the copy does the
//! same work in the same order, and a function it calls that checks the stack
//! still does.

use crate::middle::facts::{arith, never_traps, Range};
use crate::middle::ir::{
    ArithOp, Block, BlockId, Cmp, Func, Inst, IrTy, Module, PlainOp, Term, Value, FAST,
};
use crate::middle::loops::{inst_dsts, new_value};
use crate::middle::probe::{frame_bound, known_below};
use std::collections::{BTreeMap, BTreeSet};

/// The most levels one check may answer for.
const MOST_LEVELS: i64 = 4096;

/// Fewer are not worth a second version, and a check that would end the
/// search before this is kept instead.
const FEWEST_LEVELS: i64 = 32;

/// How many instructions the search may evaluate for one function: some
/// milliseconds.
const STEPS: usize = 400_000;

/// How often a parameter of a block may grow before it can be anything.
const ROUNDS: u32 = 4;

/// Give every function that allows it a version without checks.
pub fn split(m: &mut Module) {
    let names: BTreeSet<&str> = m.funcs.iter().map(|f| f.name.as_str()).collect();
    let recursive: Vec<usize> = (0..m.funcs.len())
        .filter(|i| {
            let f = &m.funcs[*i];
            let free = !names.contains(format!("{}{FAST}", f.name).as_str());
            free && f.block(f.entry).params == f.params && !goes_back(f) && calls_itself(f)
        })
        .collect();
    if recursive.is_empty() {
        return;
    }
    let below = known_below(m);
    let found: Vec<(usize, u64, Bound)> = (recursive.into_iter())
        .filter_map(|i| Some((i, below[i]?, bound(&m.funcs[i])?)))
        .collect();
    for (i, below, b) in found {
        let fast = fast(&m.funcs[i], &b);
        let frame = frame_bound(&fast, m) + below;
        enter(&mut m.funcs[i], &b, &fast.name, frame);
        m.funcs.push(fast);
    }
}

fn is_self(f: &Func, i: &Inst) -> bool {
    matches!(i, Inst::Call { func, .. } if *func == f.name)
}

fn calls_itself(f: &Func) -> bool {
    (f.blocks.iter().flat_map(|b| &b.insts)).any(|i| is_self(f, i))
}

/// Whether a jump goes to the first block.
fn goes_back(f: &Func) -> bool {
    f.blocks.iter().any(|b| match &b.term {
        Term::Jump { to, .. } => *to == f.entry,
        Term::Brif { then, els, .. } => *then == f.entry || *els == f.entry,
        Term::Ret { .. } => false,
    })
}

struct Bound {
    /// The position of the parameter that falls.
    param: usize,
    lo: i64,
    base: i64,
    most: i64,
    /// The checks the copy does not need, and whether neither operand of one
    /// is ever negative.
    plain: Vec<(usize, usize, bool)>,
}

fn bound(f: &Func) -> Option<Bound> {
    (0..f.params.len())
        .filter(|k| f.ty_of(f.params[*k]) == IrTy::I64)
        .find_map(|k| Search::new(f, k).run())
}

/// What has been seen of one arithmetic instruction.
#[derive(Clone, Copy)]
struct Seen {
    reached: bool,
    keep: bool,
    positive: bool,
}

struct Search<'a> {
    f: &'a Func,
    param: usize,
    lo: i64,
    base: i64,
    /// What the function gives for parts of `lo..=base` that were asked for,
    /// and for each number after.
    parts: BTreeMap<(i64, i64), Range>,
    after: Vec<Range>,
    /// Whether it called itself for one of those.
    recurs: bool,
    /// By block and instruction.
    seen: Vec<Vec<Seen>>,
    steps: usize,
}

/// What one evaluation came to.
struct Run {
    ret: Range,
    /// Checks that could fire and are not kept yet.
    fires: Vec<(usize, usize)>,
}

impl<'a> Search<'a> {
    fn new(f: &'a Func, param: usize) -> Search<'a> {
        Search {
            f,
            param,
            lo: 0,
            base: 0,
            parts: BTreeMap::new(),
            after: Vec::new(),
            recurs: false,
            seen: Self::nothing(f),
            steps: STEPS,
        }
    }

    fn nothing(f: &Func) -> Vec<Vec<Seen>> {
        let none = Seen {
            reached: false,
            keep: false,
            positive: true,
        };
        (f.blocks.iter())
            .map(|b| vec![none; b.insts.len()])
            .collect()
    }

    fn run(mut self) -> Option<Bound> {
        self.find_base()?;
        let mut most = self.base;
        while most - self.base < MOST_LEVELS {
            let n = most.checked_add(1)?;
            let before = self.seen.clone();
            let Some(run) = self.evaluate(Range::new(n, n)) else {
                self.seen = before;
                break;
            };
            if !run.fires.is_empty() {
                if n - self.base > FEWEST_LEVELS {
                    self.seen = before;
                    break;
                }
                self.keep(&run.fires);
            }
            // Otherwise this is not where the recursion ends.
            if !self.recurs {
                return None;
            }
            self.after.push(run.ret);
            most = n;
        }
        if most - self.base < FEWEST_LEVELS {
            return None;
        }
        let mut plain = Vec::new();
        for (b, row) in self.seen.iter().enumerate() {
            for (k, s) in row.iter().enumerate() {
                if s.reached && !s.keep {
                    plain.push((b, k, s.positive));
                }
            }
        }
        Some(Bound {
            param: self.param,
            lo: self.lo,
            base: self.base,
            most,
            plain,
        })
    }

    fn keep(&mut self, checks: &[(usize, usize)]) {
        for &(b, k) in checks {
            self.seen[b][k].keep = true;
        }
    }

    /// The numbers the function does not call itself for: everything up to a
    /// constant it mentions, or else one such constant alone (`n == 0`).
    fn find_base(&mut self) -> Option<()> {
        let mut near: BTreeSet<i64> = BTreeSet::new();
        for i in self.f.blocks.iter().flat_map(|b| &b.insts) {
            if let Inst::IConst { val, .. } = i {
                near.extend([val.saturating_sub(1), *val, val.saturating_add(1)]);
            }
        }
        let upto = near.iter().rev().map(|b| (i64::MIN, *b));
        let alone = near.iter().rev().map(|b| (*b, *b));
        for (lo, base) in upto.chain(alone).take(64) {
            self.seen = Self::nothing(self.f);
            // No number has been found yet, so a call of itself ends this.
            (self.lo, self.base, self.recurs) = (i64::MAX, i64::MIN, false);
            if let Some(run) = self.evaluate(Range::new(lo, base)) {
                self.keep(&run.fires);
                (self.lo, self.base) = (lo, base);
                return Some(());
            }
        }
        None
    }

    /// What a call of itself gives, when `n` is in `arg` there: `None` unless
    /// all of that has been looked at.
    fn itself(&mut self, arg: Range) -> Option<Range> {
        self.recurs = true;
        let end = self.base.checked_add(self.after.len() as i64)?;
        if arg.is_none() || arg.lo < self.lo || arg.hi > end {
            return None;
        }
        let mut ret = Range::NONE;
        if arg.lo <= self.base {
            ret = self.ends(Range::new(arg.lo, arg.hi.min(self.base)))?;
        }
        if arg.hi > self.base {
            let from = (arg.lo.max(self.base + 1) - self.base - 1) as usize;
            let to = (arg.hi - self.base) as usize;
            self.steps = self.steps.checked_sub(to - from)?;
            ret = self.after[from..to].iter().fold(ret, |r, a| r.join(*a));
        }
        Some(ret)
    }

    /// What the function gives for a part of `lo..=base`: `fib(0..=1)` is
    /// 0..=1, where all of them together give no least number.
    fn ends(&mut self, part: Range) -> Option<Range> {
        let key = (part.lo, part.hi);
        if let Some(r) = self.parts.get(&key) {
            return Some(*r);
        }
        // What could fire here could for all of `lo..=base`, and is kept.
        let ret = self.evaluate(part)?.ret;
        self.parts.insert(key, ret);
        Some(ret)
    }

    /// Run the function for every `n` in the range. `None` when it calls
    /// itself with a number that has not been looked at, or takes too long.
    fn evaluate(&mut self, n: Range) -> Option<Run> {
        let f = self.f;
        let mut vals: Vec<Range> = vec![Range::NONE; f.types.len()];
        for p in &f.params {
            vals[p.0 as usize] = Range::ALL;
        }
        vals[f.params[self.param].0 as usize] = n;
        let at = |id: BlockId| {
            (f.blocks.iter().position(|b| b.id == id)).expect("a jump goes to a block")
        };
        let mut reached = vec![false; f.blocks.len()];
        reached[at(f.entry)] = true;
        let mut grown = vec![0u32; f.types.len()];
        let mut ret = Range::NONE;
        let mut fires = BTreeSet::new();
        // Again and again over all of it, until nothing grows.
        let mut grew = true;
        while grew {
            grew = false;
            for (b, block) in f.blocks.iter().enumerate() {
                if !reached[b] {
                    continue;
                }
                self.steps = self.steps.checked_sub(block.insts.len() + 1)?;
                for (k, i) in block.insts.iter().enumerate() {
                    for (d, r) in self.instruction(b, k, i, &vals, &mut fires)? {
                        let old = vals[d.0 as usize];
                        let new = old.join(r);
                        grew |= new != old;
                        vals[d.0 as usize] = new;
                    }
                }
                let mut edges: Vec<(BlockId, &[Value])> = Vec::new();
                match &block.term {
                    Term::Jump { to, args } => edges.push((*to, args)),
                    Term::Brif {
                        cond,
                        then,
                        then_args,
                        els,
                        els_args,
                    } => {
                        let c = vals[cond.0 as usize];
                        if c.hi != 0 {
                            edges.push((*then, then_args));
                        }
                        if c.lo != 1 {
                            edges.push((*els, els_args));
                        }
                    }
                    Term::Ret { val } => {
                        let whole = val.filter(|v| f.ty_of(*v) == IrTy::I64);
                        ret = ret.join(whole.map_or(Range::ALL, |v| vals[v.0 as usize]));
                    }
                }
                for (to, args) in edges {
                    let t = at(to);
                    grew |= !reached[t];
                    reached[t] = true;
                    for (p, a) in f.blocks[t].params.iter().zip(args) {
                        let p = p.0 as usize;
                        let new = vals[p].join(vals[a.0 as usize]);
                        if new != vals[p] {
                            grew = true;
                            grown[p] += 1;
                            let any = grown[p] > ROUNDS;
                            vals[p] = if any { Range::ALL } else { new };
                        }
                    }
                }
            }
        }
        Some(Run {
            ret,
            fires: fires.into_iter().collect(),
        })
    }

    /// What instruction `k` of block `b` defines.
    fn instruction(
        &mut self,
        b: usize,
        k: usize,
        i: &Inst,
        vals: &[Range],
        fires: &mut BTreeSet<(usize, usize)>,
    ) -> Option<Vec<(Value, Range)>> {
        let f = self.f;
        let of = |v: &Value| vals[v.0 as usize];
        match i {
            Inst::Call { dst, args, .. } if is_self(f, i) => {
                let r = self.itself(of(&args[self.param]))?;
                let whole = |d: &Value| f.ty_of(*d) == IrTy::I64;
                let d = dst.as_ref();
                Some(
                    d.map(|d| (*d, if whole(d) { r } else { Range::ALL }))
                        .into_iter()
                        .collect(),
                )
            }
            Inst::Arith { dst, op, lhs, rhs } if f.ty_of(*dst) == IrTy::I64 => {
                let (l, r) = (of(lhs), of(rhs));
                if l.is_none() || r.is_none() {
                    return Some(Vec::new());
                }
                if PlainOp::of(*op, false).is_some() {
                    let seen = &mut self.seen[b][k];
                    seen.reached = true;
                    seen.positive &= l.lo >= 0 && r.lo >= 0;
                    if !seen.keep && !never_traps(*op, l, r) {
                        fires.insert((b, k));
                    }
                }
                Some(vec![(*dst, arith(op.checked(), l, r))])
            }
            _ => Some(simple(i, vals, f)),
        }
    }
}

/// The copy that checks nothing that was proved.
fn fast(f: &Func, bound: &Bound) -> Func {
    let mut g = f.clone();
    g.name = format!("{}{FAST}", f.name);
    for &(b, k, positive) in &bound.plain {
        let Inst::Arith { op, .. } = &mut g.blocks[b].insts[k] else {
            unreachable!("only arithmetic is proved")
        };
        *op = ArithOp::Plain(PlainOp::of(*op, positive).expect("a check to leave out"));
    }
    for i in g.blocks.iter_mut().flat_map(|b| &mut b.insts) {
        if let Inst::Call { func, .. } = i {
            if *func == f.name {
                *func = g.name.clone();
            }
        }
    }
    g
}

/// The new first block of `f`: whether the copy may run, and its call.
fn enter(f: &mut Func, bound: &Bound, fast: &str, frame: u64) {
    let next = f.blocks.iter().map(|b| b.id.0).max().expect("a block") + 1;
    let (first, call) = (BlockId(next), BlockId(next + 1));
    let mut insts = Vec::new();
    let mut args = vec![f.params[bound.param]];
    for val in [bound.lo, bound.base, bound.most, frame as i64] {
        let dst = new_value(f, IrTy::I64);
        insts.push(Inst::IConst { dst, val });
        args.push(dst);
    }
    let fits = new_value(f, IrTy::I1);
    insts.push(Inst::Call {
        dst: Some(fits),
        func: "rt_stack_fits".to_string(),
        args,
    });
    let ret = f.ret.map(|t| new_value(f, t));
    let run = Inst::Call {
        dst: ret,
        func: fast.to_string(),
        args: f.params.clone(),
    };
    let term = Term::Brif {
        cond: fits,
        then: call,
        then_args: Vec::new(),
        els: f.entry,
        els_args: Vec::new(),
    };
    let old = f.blocks.iter_mut().find(|b| b.id == f.entry);
    let params = std::mem::take(&mut old.expect("the first block").params);
    let block = |id, params, insts, term| Block {
        id,
        params,
        insts,
        term,
    };
    f.entry = first;
    f.blocks.insert(0, block(first, params, insts, term));
    f.blocks.insert(
        1,
        block(call, Vec::new(), vec![run], Term::Ret { val: ret }),
    );
}

/// What an instruction defines, a truth value being 0 or 1.
fn simple(i: &Inst, vals: &[Range], f: &Func) -> Vec<(Value, Range)> {
    let val = |v: &Value| vals[v.0 as usize];
    let truth = |b: Option<bool>| match b {
        Some(b) => Range::new(b as i64, b as i64),
        None => Range::new(0, 1),
    };
    match i {
        Inst::IConst { dst, val } => vec![(*dst, Range::new(*val, *val))],
        Inst::BConst { dst, val } => vec![(*dst, truth(Some(*val)))],
        Inst::Not { dst, src } => {
            let v = val(src);
            vec![(*dst, truth((v.lo == v.hi).then_some(v.lo == 0)))]
        }
        Inst::ICmp { dst, cmp, lhs, rhs } => {
            let whole = f.ty_of(*lhs) == IrTy::I64;
            let holds = if whole {
                compare(*cmp, val(lhs), val(rhs))
            } else {
                None
            };
            vec![(*dst, truth(holds))]
        }
        _ => {
            let any = |d: &Value| match f.ty_of(*d) {
                IrTy::I1 => truth(None),
                _ => Range::ALL,
            };
            inst_dsts(i).iter().map(|d| (*d, any(d))).collect()
        }
    }
}

/// Whether a comparison comes out the same for all numbers of two ranges.
fn compare(cmp: Cmp, l: Range, r: Range) -> Option<bool> {
    let (less, more) = (l.hi < r.lo, l.lo > r.hi);
    let one = l.lo == l.hi && l == r;
    let at_most = less || l.hi <= r.lo;
    let at_least = more || l.lo >= r.hi;
    let (yes, no) = match cmp {
        Cmp::Eq => (one, less || more),
        Cmp::Ne => (less || more, one),
        Cmp::Lt => (less, at_least),
        Cmp::Le => (at_most, more),
        Cmp::Gt => (more, at_most),
        Cmp::Ge => (at_least, less),
    };
    (yes || no).then_some(yes)
}
