//! `a.make(..)`: what is built between the brackets goes into the arena `a`
//! (docs/reference.md §7.6).
//!
//! That is every object WRITTEN there, at any depth. A variable stays what
//! and where it is, and what a function returns stays where the function put
//! it: its body was lowered without an arena. So the rule needs no analysis.
//! While the brackets are lowered `place` says so, and `push`, which
//! every instruction goes through, sends each construction there.
//!
//! The runtime counts a reference between two objects of one arena in
//! neither of them. So each store of a reference into an object that may be
//! in an arena is followed by `rt_arena_hold`, and each slot that gives its
//! reference up is announced with `rt_arena_unhold` (runtime/rt.h). Only a
//! program that uses `Arena` has those calls.

use super::{Lowerer, Val};
use crate::front::ast::{Args, Expr, Ty};
use crate::front::diag::{Diag, Span};
use crate::middle::ir::{self, Inst, IrTy, Place, Value};

impl Lowerer {
    pub(super) fn is_arena(&self, t: Ty) -> bool {
        self.tdef_of(self.underlying(t))
            .is_some_and(|i| self.typedefs[i as usize].is_arena())
    }

    /// `a.make(x)`, wanted at `want` if something says so.
    pub(super) fn lower_make(
        &mut self,
        arena: &Val,
        m: &str,
        args: &Args,
        want: Option<Ty>,
        span: Span,
    ) -> Result<Val, Diag> {
        if m != "make" {
            return Err(Diag::new(
                span,
                format!("`Arena` has no method `{m}`; it has only `make`"),
            ));
        }
        let ([e], []) = (&args.pos[..], &args.named[..]) else {
            return Err(Diag::new(
                span,
                "`make` takes one argument: the object to build in the arena",
            ));
        };
        let outer = std::mem::replace(&mut self.place, Place::Arena(arena.val()));
        // A variable may name what an earlier `make` built.
        let earlier = std::mem::take(&mut self.arena_made);
        let v = match want {
            Some(t) => self.lower_expr_as(e, t),
            None => self.lower_expr(e),
        };
        self.place = outer;
        let made = std::mem::replace(&mut self.arena_made, earlier);
        let v = v?;
        // Whether a variant is an object, a static one or a plain value is
        // the compiler's business, so each is fine here.
        if self.names_variant(e) || v.v.is_some_and(|d| made.contains(&d)) {
            return Ok(v);
        }
        Err(Diag::new(
            e.span(),
            if self.is_ref(v.ty) && !matches!(e, Expr::Str(..)) {
                "`make` builds what is written in its brackets, and this exists already; \
                 `make(clone(x))` builds a copy of `x` in the arena"
                    .to_string()
            } else {
                format!(
                    "`make` builds an object in the arena, and {} is none",
                    self.tyname(v.ty)
                )
            },
        ))
    }

    /// Turn `i` into the same construction in `arena`, if it is one.
    pub(super) fn build_in(&mut self, arena: Value, i: &mut Inst) {
        let made = match i {
            Inst::Alloc { dst, place, .. } => {
                *place = Place::Arena(arena);
                *dst
            }
            // A variant without a payload is one static object, and a value
            // enum none at all.
            Inst::EnumPack {
                dst,
                tid,
                args,
                place,
                ..
            } if !args.is_empty() && !self.typedefs[*tid as usize].is_value => {
                *place = Place::Arena(arena);
                *dst
            }
            Inst::Call {
                dst: Some(d),
                func,
                args,
            } => {
                let inside = format!("{func}_in");
                if ir::arena_call(&inside).is_none() {
                    return;
                }
                *func = inside;
                args.insert(0, arena);
                *d
            }
            _ => return,
        };
        self.arena_made.insert(made);
        let t = self.types[made.0 as usize];
        if !self.arena_types.contains(&t) {
            self.arena_types.push(t);
        }
    }

    /// A reference to `val` was stored in the object `obj`.
    pub(super) fn arena_hold(&mut self, obj: Value, val: Value) {
        self.arena_call("rt_arena_hold", obj, val);
    }

    /// The object `obj` gives up its reference to `val`.
    pub(super) fn arena_unhold(&mut self, obj: Value, val: Value) {
        self.arena_call("rt_arena_unhold", obj, val);
    }

    fn arena_call(&mut self, func: &str, obj: Value, val: Value) {
        if self.arenas && matches!(self.types[val.0 as usize], IrTy::Ref(_) | IrTy::Iface(_)) {
            self.push(Inst::Call {
                dst: None,
                func: func.to_string(),
                args: vec![obj, val],
            });
        }
    }
}
