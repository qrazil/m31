//! `stack(..)`: what is built between the brackets goes into the frame of the
//! function, until the enclosing block ends (docs/reference.md §7.7).
//!
//! That is every object WRITTEN there, at any depth, by the rule of
//! `a.make(..)` (arena.rs): `push` sends each construction there. A variable
//! stays what and where it is, and so does what a function returns.
//!
//! Nothing counts the references to such an object (runtime/rt.h,
//! RC_F_STACK). Its end is written out instead: each one is entered in the
//! list of what the block releases, and where a local would give up its
//! reference the object's destructor is called and what its fields hold is
//! released, parents before what they hold. An object another one took in the
//! same brackets ends with that one.
//!
//! `stack(f(x))` gives the function a place in this frame for its result, and
//! calls the version of it that builds there (src/middle/stack_calls.rs).
//!
//! That no reference outlives the object is checked on the finished program,
//! in src/middle/stack.rs.

use super::{Lowerer, Val};
use crate::front::ast::{Args, Expr, Ty};
use crate::front::diag::{Diag, Span};
use crate::middle::ir::{self, ArithOp, Inst, IrTy, Place, Rt, StackSite, Value};
use std::collections::{HashMap, HashSet, VecDeque};

/// The longest array `stack(..)` takes, 128 MiB of numbers. A thread has 64
/// MiB of stack unless it is told otherwise (runtime/greenthread.h).
const LONGEST: i64 = 1 << 24;

/// What a default value's own brackets are, for `lazily`.
pub(super) const DEFAULT: &str = "a default value";

/// The objects one function has built in its frame so far.
#[derive(Default)]
pub(super) struct Frame {
    built: Vec<Built>,
    index: HashMap<Value, usize>,
    /// Where the objects of the `stack(..)` being lowered start.
    mark: usize,
    /// Whole numbers that are known, for the length of an array.
    known: HashMap<Value, i64>,
    /// Constants of the program: nothing they lead to ever changes.
    fixed: HashSet<Value>,
    /// Why what is in the brackets cannot be built there.
    refused: Option<Diag>,
    pub sites: Vec<StackSite>,
    pub assigned: Vec<ir::Assigned>,
}

struct Built {
    val: Value,
    /// A function may have built it, or may have had nothing to build.
    maybe: bool,
    /// The variant, when this is an enum that was just written down.
    tag: Option<u32>,
    /// The objects of the same brackets it holds, in the order it took them.
    kids: Vec<usize>,
    /// Another object of the same brackets holds it, and ends first.
    held: bool,
    /// It holds something that the rest of the program can change.
    shared: bool,
}

impl Lowerer {
    /// `stack(x)`, wanted at `want` if something says so.
    pub(super) fn lower_stack(
        &mut self,
        args: &Args,
        want: Option<Ty>,
        span: Span,
    ) -> Result<Val, Diag> {
        let ([e], []) = (&args.pos[..], &args.named[..]) else {
            return Err(Diag::new(
                span,
                "`stack` takes one argument: the object to build on the stack",
            ));
        };
        if let Some(at) = self.lazily {
            return Err(Diag::new(
                span,
                format!(
                    "`stack` cannot be used in {at}: the object would live until the block \
                     ends, and this may run never or many times before that. Build it in a \
                     statement of its own"
                ),
            ));
        }
        let outer = std::mem::replace(&mut self.place, Place::Stack);
        let mark = self.frame.mark;
        if outer != Place::Stack {
            self.frame.mark = self.frame.built.len();
        }
        let first = self.frame.built.len();
        let earlier = self.types.len();
        let v = match want {
            Some(t) => self.lower_expr_as(e, t),
            None => self.lower_expr(e),
        };
        self.place = outer;
        self.frame.mark = mark;
        let v = v?;
        let ty = v.ty;
        if let Some(d) = self.frame.refused.take() {
            return Err(d);
        }
        if v.v
            .is_some_and(|d| self.frame.index.get(&d).is_some_and(|i| *i >= first))
        {
            return Ok(Val::new(v.val(), v.ty, false));
        }
        if let Some(v) = v.v {
            if self.build_called(v, earlier, e.span())? {
                // A plain value may carry something else, which is counted.
                let owned = !self.on_stack(v);
                if !owned {
                    self.stmt_temps.retain(|t| *t != v);
                }
                return Ok(Val::new(v, ty, owned));
            }
        }
        // Whether a variant is an object, a static one or a plain value is
        // the compiler's business, so each is fine here.
        if self.names_variant(e) {
            return Ok(v);
        }
        Err(Diag::new(e.span(), self.not_new(e, v.ty)))
    }

    /// Why `e`, of type `ty`, is nothing `stack` could build.
    fn not_new(&self, e: &Expr, ty: Ty) -> String {
        if self.underlying(ty) == Ty::Str {
            return "the size of a text is not known at compile time, so it cannot be built on \
                    the stack"
                .to_string();
        }
        if !self.is_ref(ty) {
            return format!(
                "`stack` builds an object on the stack, and {} is none",
                self.tyname(ty)
            );
        }
        if matches!(e, Expr::Try(..)) {
            return "`stack` builds what is written in its brackets, and `?` takes this out of \
                    something that exists already; `stack(clone(..))` of it builds a copy on \
                    the stack"
                .to_string();
        }
        if matches!(e, Expr::Call(..) | Expr::MethodCall(..) | Expr::EnumNew(..)) {
            return "what this call gives back is not built by a function of the program, so \
                    there is no version of it that builds on the stack; `stack(clone(..))` of \
                    it builds a copy there"
                .to_string();
        }
        "`stack` builds what is written in its brackets, and this exists already; \
         `stack(clone(x))` builds a copy of `x` on the stack"
            .to_string()
    }

    /// If `v` is what a function of the program gave back, have it built in
    /// this frame instead. Whether the function can do that is found out when
    /// all of them are known, in src/middle/stack_calls.rs. A variable may name
    /// what a call gave back `earlier`, before there were so many values.
    fn build_called(&mut self, v: Value, earlier: usize, span: Span) -> Result<bool, Diag> {
        let cur = self.cur;
        let makes = |v: Value| {
            let insts = &self.blocks[cur].insts;
            insts
                .iter()
                .rposition(|i| crate::middle::loops::inst_dsts(i).contains(&v))
        };
        let (mut made, mut at) = (v, makes(v));
        while let Some(Inst::ToIface { src, .. }) = at.map(|k| &self.blocks[cur].insts[k]) {
            (made, at) = (*src, makes(*src));
        }
        let Some(at) = at.filter(|_| made.0 as usize >= earlier) else {
            return Ok(false);
        };
        match &self.blocks[cur].insts[at] {
            Inst::Call { func, .. } if !func.starts_with("rt_") => {}
            Inst::CallIface { .. } => {}
            _ => return Ok(false),
        }
        let no = |msg: &str| Err(Diag::new(span, msg));
        let t =
            match self.types[made.0 as usize] {
                IrTy::Ref(Rt::Str) => return Ok(false),
                IrTy::Ref(Rt::Array(_) | Rt::FlatArray(_)) => return no(
                    "the length of an array that a function gives back is not known at compile \
                     time, so it cannot be built on the stack",
                ),
                IrTy::Ref(Rt::Chan(_)) => {
                    return no(
                        "a channel is shared between threads and cannot be built on the stack",
                    )
                }
                IrTy::Ref(Rt::Arena(_)) => {
                    return no(
                        "an arena lives as long as any object in it and cannot be built on \
                           the stack",
                    )
                }
                IrTy::Iface(_) => return no(
                    "this call gives back an interface, and the size of the object behind it is \
                     not known at compile time, so it cannot be built on the stack",
                ),
                // No object of its own: what it carries is the object, if it
                // carries one.
                IrTy::Val(t) => match self.typedefs[t as usize].carried() {
                    Some(t) => t,
                    None => return Ok(false),
                },
                t @ IrTy::Ref(_) => t,
                _ => return Ok(false),
            };
        let maybe = match t {
            IrTy::Ref(Rt::User(t)) => {
                self.typedefs[t as usize].is_enum
                    || matches!(self.types[made.0 as usize], IrTy::Val(_))
            }
            _ => matches!(self.types[made.0 as usize], IrTy::Val(_)),
        };
        let room = self.room_for(at, t);
        let n = self.enter(room, None, maybe, span);
        if !matches!(self.types[made.0 as usize], IrTy::Val(_)) {
            self.frame.index.insert(made, n);
            self.frame.index.insert(v, n);
        }
        self.copies(room);
        Ok(true)
    }

    /// Have call number `at` of the current block build its result, of type
    /// `t`, in a place in this frame, which is given back.
    pub(super) fn room_for(&mut self, at: usize, t: IrTy) -> Value {
        let room = self.new_val(t);
        let block = &mut self.blocks[self.cur];
        match &mut block.insts[at] {
            Inst::Call {
                func: name, args, ..
            }
            | Inst::CallIface { name, args, .. } => {
                name.push_str(ir::IN_ROOM);
                args.push(room);
            }
            _ => unreachable!("only a call can be given a place"),
        }
        let give = Inst::Call {
            dst: Some(room),
            func: "rt_stack_room".to_string(),
            args: Vec::new(),
        };
        block.insts.insert(at, give);
        block.spans.insert(at, block.spans[at]);
        room
    }

    /// Whether `v` is an object of this function's frame.
    pub(super) fn on_stack(&self, v: Value) -> bool {
        self.frame.index.contains_key(&v)
    }

    pub(super) fn stack_line(&self, v: Value) -> u32 {
        self.frame.sites[self.frame.index[&v]].span.line
    }

    fn refuse_in_brackets(&mut self, msg: String) {
        let span = self.cur_span;
        self.frame
            .refused
            .get_or_insert_with(|| Diag::new(span, msg));
    }

    /// Turn `i` into the same construction in the frame, if it is one.
    pub(super) fn build_here(&mut self, i: &mut Inst) {
        let (made, tag) = match i {
            Inst::Alloc { dst, place, .. } | Inst::EnumClone { dst, place, .. } => {
                *place = Place::Stack;
                (*dst, None)
            }
            Inst::EnumPack {
                dst,
                tid,
                args,
                place,
                tag,
            } if !args.is_empty() && !self.typedefs[*tid as usize].is_value => {
                *place = Place::Stack;
                (*dst, Some(*tag))
            }
            Inst::Call {
                dst: Some(d),
                func,
                args,
            } => {
                let (d, name) = (*d, func.as_str());
                if name == "rt_chan_new" || name == "rt_arena_new" {
                    let what = if name == "rt_chan_new" {
                        "a channel is shared between threads"
                    } else {
                        "an arena lives as long as any object in it"
                    };
                    self.refuse_in_brackets(format!(
                        "{what} and cannot be built on the stack; make it in a statement before \
                         this one and name it here"
                    ));
                    return;
                }
                // Text is never built here, so its copy stays on the heap.
                if self.types[d.0 as usize] == IrTy::Ref(Rt::Str) {
                    return;
                }
                let here = format!("{name}_on");
                if ir::stack_call(&here).is_none() {
                    return;
                }
                if matches!(
                    self.types[d.0 as usize],
                    IrTy::Ref(Rt::Array(_) | Rt::FlatArray(_))
                ) {
                    if name == "rt_clone" {
                        self.refuse_in_brackets(
                            "the length of an array that is copied is not known at compile \
                             time, so the copy cannot be built on the stack"
                                .to_string(),
                        );
                        return;
                    }
                    match self.frame.known.get(&args[0]).copied() {
                        Some(n @ 0..=LONGEST) => {
                            // The emitter reads it off here.
                            let len = self.new_val(IrTy::I64);
                            self.push(Inst::IConst { dst: len, val: n });
                            args[0] = len;
                        }
                        Some(n) => {
                            self.refuse_in_brackets(format!(
                                "an array of {n} elements cannot be built on the stack; at most \
                                 {LONGEST} can"
                            ));
                            return;
                        }
                        None => {
                            self.refuse_in_brackets(
                                "the size of this array is not known at compile time, so it \
                                 cannot be built on the stack; its length has to be a constant"
                                    .to_string(),
                            );
                            return;
                        }
                    }
                }
                *func = here;
                (d, None)
            }
            _ => return,
        };
        if let Some(at) = self.lazily.filter(|w| *w != DEFAULT) {
            self.refuse_in_brackets(format!(
                "this object is built in {at}, which may not run, so it cannot be one of those \
                 `stack` builds; build it before"
            ));
            return;
        }
        self.enter(made, tag, false, self.cur_span);
    }

    /// `made` is an object of the frame from here on, and ends with the block.
    fn enter(&mut self, made: Value, tag: Option<u32>, maybe: bool, span: Span) -> usize {
        let n = self.frame.built.len();
        self.frame.index.insert(made, n);
        self.frame.built.push(Built {
            val: made,
            maybe,
            tag,
            kids: Vec::new(),
            held: false,
            shared: false,
        });
        let shown = match self.types[made.0 as usize].type_id() {
            Some(t) => self.show_name(&self.typedefs[t as usize].name),
            None => "bytes".to_string(),
        };
        self.frame.sites.push(StackSite {
            val: made,
            shown,
            span,
            depth: self.owned.len(),
            moved: None,
        });
        // Released with the locals of the block, in its place among them.
        self.owned
            .last_mut()
            .expect("an expression stands in a block")
            .push(format!("$stack{n}"));
        n
    }

    /// Every instruction comes by here once there is something to note.
    pub(super) fn see(&mut self, i: &Inst) {
        // A concrete object seen as an interface is the same object.
        if let Inst::ToIface { dst, src } = i {
            self.same_item(*dst, *src);
            if let Some(n) = self.frame.index.get(src).copied() {
                self.frame.index.insert(*dst, n);
            }
            return;
        }
        if self.place != Place::Stack {
            return;
        }
        match i {
            Inst::IConst { dst, val } => {
                self.frame.known.insert(*dst, *val);
            }
            Inst::Arith { dst, op, lhs, rhs } => {
                let of = |v| self.frame.known.get(v).copied();
                if let (Some(a), Some(b)) = (of(lhs), of(rhs)) {
                    let n = match op {
                        ArithOp::Add => a.checked_add(b),
                        ArithOp::Sub => a.checked_sub(b),
                        ArithOp::Mul => a.checked_mul(b),
                        _ => None,
                    };
                    if let Some(n) = n {
                        self.frame.known.insert(*dst, n);
                    }
                }
            }
            Inst::KConst { dst, .. } => {
                self.frame.fixed.insert(*dst);
            }
            Inst::StoreField { obj, val, .. } => self.takes(*obj, &[*val]),
            Inst::EnumPack { dst, args, .. } => self.takes(*dst, args),
            Inst::EnumClone { dst, .. } => self.copies(*dst),
            Inst::Call { dst, func, args } => match (ir::plain_call(func), dst) {
                ("rt_list_push", _) => self.takes(args[0], &args[1..]),
                ("rt_map_set", _) => self.takes(args[0], &args[1..]),
                ("rt_array_put", _) => self.takes(args[0], &args[2..]),
                ("rt_array_new", Some(d)) => self.takes(*d, &args[1..]),
                ("rt_list_repeat", Some(d)) => self.takes(*d, &args[1..]),
                ("rt_clone", Some(d)) => self.copies(*d),
                _ => {}
            },
            _ => {}
        }
    }

    /// A whole number that a `const` local stands for.
    pub(super) fn note_const(&mut self, v: Value) {
        let insts = &self.blocks[self.cur].insts;
        if let Some(Inst::IConst { dst, val }) = insts.last() {
            if *dst == v {
                self.frame.known.insert(v, *val);
            }
        }
    }

    /// `obj` takes references to `vals`.
    fn takes(&mut self, obj: Value, vals: &[Value]) {
        let Some(&o) = self.frame.index.get(&obj) else {
            return;
        };
        for v in vals {
            match self.frame.index.get(v).copied() {
                Some(k) if k >= self.frame.mark => {
                    if self.frame.built[k].held || k == o {
                        continue;
                    }
                    self.frame.built[k].held = true;
                    self.frame.built[o].kids.push(k);
                    let name = format!("$stack{k}");
                    for names in &mut self.owned {
                        names.retain(|n| *n != name);
                    }
                }
                Some(_) => self.frame.built[o].shared = true,
                None => {
                    if !self.frame.fixed.contains(v) && self.may_change(self.types[v.0 as usize]) {
                        self.frame.built[o].shared = true;
                    }
                }
            }
        }
    }

    /// `obj` was filled with what another object holds.
    pub(super) fn copies(&mut self, obj: Value) {
        let Some(&o) = self.frame.index.get(&obj) else {
            return;
        };
        let t = self.types[obj.0 as usize];
        let parts: Vec<IrTy> = match t.type_id() {
            Some(t) => {
                let t = &self.typedefs[t as usize];
                let payload = t.variants.iter().flat_map(|v| v.payload.iter().copied());
                t.fields.iter().map(|(_, t)| *t).chain(payload).collect()
            }
            None => Vec::new(),
        };
        if parts.into_iter().any(|p| self.may_change(p)) {
            self.frame.built[o].shared = true;
        }
    }

    /// Whether an object of this type may be changed by somebody.
    fn may_change(&self, t: IrTy) -> bool {
        match t {
            IrTy::I64 | IrTy::F64 | IrTy::I1 | IrTy::Simd | IrTy::Ref(Rt::Str) => false,
            _ => t
                .type_id()
                .is_none_or(|t| !self.typedefs[t as usize].is_frozen),
        }
    }

    /// Whether an object of type `tid` can lead to another of its type, as far
    /// as the types say: an interface could hold anything.
    pub(super) fn may_link(&self, tid: u32) -> bool {
        let (mut seen, mut todo) = (HashSet::new(), vec![tid]);
        while let Some(t) = todo.pop() {
            let def = &self.typedefs[t as usize];
            if def.is_interface {
                return true;
            }
            let fields = def.fields.iter().map(|(_, t)| *t);
            let payload = def.variants.iter().flat_map(|v| v.payload.iter().copied());
            for next in fields.chain(payload).filter_map(IrTy::type_id) {
                if next == tid {
                    return true;
                }
                if seen.insert(next) {
                    todo.push(next);
                }
            }
        }
        false
    }

    /// The object `n` and what it holds, in the order they end.
    fn family(&self, n: usize) -> Vec<usize> {
        let (mut out, mut next) = (Vec::new(), VecDeque::from([n]));
        while let Some(k) = next.pop_front() {
            out.push(k);
            next.extend(&self.frame.built[k].kids);
        }
        out
    }

    /// `v` was just built in the frame and is not to change any more.
    pub(super) fn freeze_here(&mut self, v: Value, span: Span) -> Result<(), Diag> {
        let family = self.family(self.frame.index[&v]);
        if family.iter().any(|k| self.frame.built[*k].shared) {
            return Err(Diag::new(
                span,
                "this holds an object that the rest of the program can change, so it cannot be \
                 made constant on the stack; write that object in the brackets too, or leave out \
                 `stack`",
            ));
        }
        for k in family {
            let val = self.frame.built[k].val;
            self.push(Inst::Call {
                dst: None,
                func: "rt_stack_freeze".to_string(),
                args: vec![val],
            });
        }
        Ok(())
    }

    /// Release what one block owns, the last first: a local's reference, or
    /// an object of the frame with what it holds.
    pub(super) fn release_names(&mut self, names: &[String]) {
        let mut ended: Vec<Value> = Vec::new();
        for name in names.iter().rev() {
            if let Some(n) = name.strip_prefix("$stack").and_then(|n| n.parse().ok()) {
                for k in self.family(n) {
                    self.end_of(k);
                    ended.push(self.frame.built[k].val);
                }
            } else if let Some((ty, v)) = self.lookup(name) {
                if self.is_ref(ty) && !self.map_var_dropped(name, v) {
                    self.rc_dec(v);
                }
            }
        }
        // Only now: a local of the block may still have held one of them.
        if !ended.is_empty() {
            self.push(Inst::StackEnd {
                vals: ended,
                dead: true,
            });
        }
    }

    /// One object of the frame comes to its end: its destructor, then the
    /// references it holds in the order of its fields.
    fn end_of(&mut self, k: usize) {
        let (obj, tag) = (self.frame.built[k].val, self.frame.built[k].tag);
        let t = self.types[obj.0 as usize];
        let dying = Inst::StackEnd {
            vals: vec![obj],
            dead: false,
        };
        let IrTy::Ref(Rt::User(tid)) = t else {
            self.push(dying);
            self.drop_here(obj);
            return;
        };
        if self.frame.built[k].maybe {
            self.push(dying);
            self.drop_here(obj);
            return;
        }
        let def = &self.typedefs[tid as usize];
        if def.is_enum {
            let payload = tag.map(|t| (t, def.variants[t as usize].payload.clone()));
            self.push(dying);
            match payload {
                Some((tag, payload)) => {
                    for (idx, t) in payload.into_iter().enumerate() {
                        if self.ir_managed(t) {
                            let dst = self.new_val(t);
                            self.push(Inst::EnumPayload {
                                dst,
                                obj,
                                tid,
                                tag,
                                idx: idx as u32,
                            });
                            self.rc_dec(dst);
                        }
                    }
                }
                None => self.drop_here(obj),
            }
            return;
        }
        if self.has_destructor(tid) {
            let func = format!("{}.{}", def.name, super::DESTRUCTOR);
            self.push(Inst::Call {
                dst: None,
                func,
                args: vec![obj],
            });
        }
        self.push(dying);
        let fields = self.typedefs[tid as usize].fields.clone();
        for (idx, (_, t)) in fields.into_iter().enumerate() {
            if self.ir_managed(t) {
                let dst = self.new_val(t);
                self.push(Inst::LoadField {
                    dst,
                    obj,
                    tid,
                    idx: idx as u32,
                });
                self.rc_dec(dst);
            }
        }
    }

    /// What `obj` holds is found out at run time: a collection, an enum that
    /// was copied, or something a function may not have built.
    fn drop_here(&mut self, obj: Value) {
        self.push(Inst::Call {
            dst: None,
            func: "rt_stack_drop".to_string(),
            args: vec![obj],
        });
    }

    /// Note that the local `name` now refers to `val`, for the messages of
    /// src/middle/stack.rs.
    pub(super) fn note_assigned(&mut self, name: &str, val: Value, span: Span) {
        if self.frame.sites.is_empty() || !self.types[val.0 as usize].is_managed() {
            return;
        }
        let Some(depth) = self.scopes.iter().rposition(|s| s.contains_key(name)) else {
            return;
        };
        self.frame.assigned.push(ir::Assigned {
            val,
            name: name.to_string(),
            span,
            depth: depth + 1,
        });
    }
}
