//! Refcount placement (`rc_inc`/`rc_dec`, scope release) and the
//! ownership rules it depends on: thread transfer and payload binding.

use super::{Lowerer, PayloadBind, Val, NO_CLONE, OWNER_MOVES};
use crate::front::ast::*;
use crate::front::diag::{Diag, Span};
use crate::middle::ir::{Inst, IrTy, Rt, Value};

impl Lowerer {
    /// Hand a reference across a thread boundary -- `send` or `spawn`.
    ///
    /// Only a value this scope OWNS may cross -- an owned temporary, or a
    /// local this scope registered. It is a MOVE: transfer it, emit nothing,
    /// and refuse any later use.
    ///
    /// A BORROWED one -- an element, a field, a parameter, `this` -- cannot
    /// cross at all. An earlier draft retained it instead and handed the
    /// receiver its own +1, which is exactly the race moved-not-shared
    /// exists to prevent: two threads on one non-atomic count. `clone` is
    /// how you send something you also want to keep.
    ///
    /// A module constant is the one exception, below: immortal, so neither
    /// thread ever writes its count, and immutable, so there is nothing to
    /// race on.
    ///
    /// A `case V(T x):` binding is the other. It reads as borrowed, but it is
    /// the arm's own name for a payload the `match` alone holds, so it can be
    /// TAKEN out of the enum -- see `take_payload`.
    pub(super) fn transfer(&mut self, v: &Val, arg: &Expr, span: Span) -> Result<(), Diag> {
        if !self.is_ref(v.ty) {
            return Ok(());
        }
        if self.on_stack(v.val()) {
            return Err(Diag::new(
                arg.span(),
                format!(
                    "cannot send the `{}` built on the stack at line {} to another thread: it \
                     ends with its block; send `clone(..)` of it, or build it without `stack`",
                    self.tyname(v.ty),
                    self.stack_line(v.val())
                ),
            ));
        }
        // A channel is how threads share, so it is ALIASED across the
        // boundary rather than moved: the receiver -- the `recv` that gets
        // it, or the spawned thread's trampoline -- releases one reference,
        // so it is handed one. An owned temporary gives its own up; anything
        // else is retained, which is safe because a channel's count is the
        // one atomic count (runtime/rt.c, rt_chan_new).
        if self.chan_elem(v.ty).is_some() {
            if v.owned {
                self.stmt_temps.retain(|t| *t != v.val());
            } else {
                self.rc_inc(v.val());
            }
            return Ok(());
        }
        // A value enum crossing a thread boundary. `rt_check_unique` walks an
        // object graph and there is no object here, and the move rules below
        // are stated about reference types -- so rather than reason about
        // what a copy means at a boundary, the type goes back to being a heap
        // object and the whole program is lowered again. Then a `spawn` of an
        // `Option<int>` behaves exactly as it did before this optimisation
        // existed, diagnostic for diagnostic. A channel's element is already
        // excluded by `value_enums`; this is `spawn`.
        if self.is_value_enum(v.ty) {
            return Err(self.box_it(v.ty, span, "cross a thread boundary"));
        }
        // A `case V(T x):` binding is moved by taking the payload out of the
        // enum, which has its own uniqueness check -- on the enum, which
        // covers the payload -- so it is decided before the one below.
        if let Expr::Var(n, s) = arg {
            if !v.owned && self.payload_bind(n).is_some() {
                return self.take_payload(n, v, *s);
            }
        }
        // The value must be UNIQUE when it crosses. Retaining a borrowed one
        // instead would leave two threads sharing a non-atomic refcount,
        // which is precisely the race moved-not-shared exists to prevent --
        // so a borrowed value cannot cross at all, and `clone` is the way to
        // send something you also want to keep.
        self.push(Inst::Call {
            dst: None,
            func: "rt_check_unique".to_string(),
            args: vec![v.val()],
        });
        // Heap watch: the value, and all it reaches, leaves this task's
        // books here, and the receiver's take it on arrival
        // (rt_hw_receive; docs/heap-watch-design.md, "Epoch close").
        self.push(Inst::Call {
            dst: None,
            func: "rt_hw_send".to_string(),
            args: vec![v.val()],
        });

        if v.owned {
            self.stmt_temps.retain(|t| *t != v.val());
            return Ok(());
        }
        if let Expr::This(s) = arg {
            let msg = match self.resource_of(v.ty) {
                Some(t) => format!(
                    "`this` is borrowed from the caller and cannot cross a thread \
                     boundary, and `{t}` cannot be cloned -- {NO_CLONE}. {OWNER_MOVES}"
                ),
                None => "`this` is borrowed from the caller and cannot cross a thread \
                         boundary; send clone(this) instead"
                    .to_string(),
            };
            return Err(Diag::new(*s, msg));
        }
        // A module constant crosses as it is. It is immortal, so neither
        // thread ever writes its count -- the retain and release are
        // no-ops -- and it is immutable, so there is nothing to race on.
        // rt_check_unique above passes it for the same reason.
        if self.is_module_const(arg) {
            return Ok(());
        }
        if let Expr::Var(n, s) = arg {
            if self.owns_local(n) {
                return self.mark_moved(n, *s);
            }
            return Err(Diag::new(
                *s,
                format!(
                    "`{n}` is borrowed here and cannot cross a thread boundary; \
                     a reference two threads can reach would race on a non-atomic \
                     refcount. {}",
                    self.send_a_copy(n, v.ty)
                ),
            ));
        }
        let _ = span;
        Err(Diag::new(
            arg.span(),
            format!(
                "this value is borrowed from something else and cannot cross a thread \
                 boundary; {}",
                match self.resource_of(v.ty) {
                    Some(t) => format!("and `{t}` cannot be cloned -- {NO_CLONE}. {OWNER_MOVES}"),
                    None => "wrap it in clone(..) to send a copy".to_string(),
                }
            ),
        ))
    }

    /// How to send something you also want to keep -- or, for a type that
    /// owns a resource, the truth that you cannot.
    ///
    /// `clone` refuses a type with a destructor (docs/destructors-decision.md)
    /// and `net.Conn`, `net.Listener` and `io.File` are exactly the types a
    /// server hands to a worker, so advising `clone` there sends the reader
    /// to a second error. Name the spelling that works instead.
    fn send_a_copy(&self, n: &str, ty: Ty) -> String {
        match self.resource_of(ty) {
            Some(t) => format!("`{t}` cannot be cloned -- {NO_CLONE}. {OWNER_MOVES}"),
            None => format!("Use clone({n}) to send a copy."),
        }
    }

    /// The name of the type `ty` owns a resource as -- that is, the types
    /// `clone` refuses because they have a destructor. `None` for everything
    /// that can be copied.
    fn resource_of(&self, ty: Ty) -> Option<String> {
        let tid = self.tdef_of(ty)?;
        let td = &self.typedefs[tid as usize];
        if td.is_interface || td.is_chan || td.is_distinct {
            return None;
        }
        self.has_destructor(tid).then(|| self.tyname(ty))
    }

    /// The `case V(T x):` binding `n` names, if it is one and it is still in
    /// scope in the arm that bound it.
    fn payload_bind(&self, n: &str) -> Option<&PayloadBind> {
        self.payload_binds.iter().rev().find(|pb| pb.name == n)
    }

    /// Move a `case V(T x):` binding across a thread boundary by TAKING the
    /// payload out of the enum.
    ///
    /// The binding is the arm's own name for that payload and nothing else
    /// names it, so the only other reference is the enum's own -- and the
    /// enum is a temporary the `match` alone holds. Clearing the slot hands
    /// that +1 to the receiver, and the enum's release then skips the slot.
    ///
    /// Two conditions, and both are load-bearing:
    ///
    /// - **The match must be the sole owner of the enum.** `sole_owner` says
    ///   the scrutinee was a temporary, so no name outside the match reaches
    ///   it; `rt_check_unique` on the ENUM says no other reference does
    ///   either, which a temporary alone does not prove (a method may return
    ///   a retained reference to something it keeps). That check covers the
    ///   payload too: the whole graph reachable from the enum has to be
    ///   private, and the payload is in it.
    /// - **The move must happen in the arm's own block**, for the reason
    ///   `mark_moved` gives: the move set has no control-flow graph, so a
    ///   move inside a nested loop or branch would run a different number of
    ///   times than it was checked. The arm's block itself is fine however
    ///   many times the whole `match` runs -- each time round it matches a
    ///   fresh enum.
    fn take_payload(&mut self, n: &str, v: &Val, span: Span) -> Result<(), Diag> {
        if self.moved.iter().any(|m| m == n) {
            return Err(Diag::new(span, format!("`{n}` was already moved")));
        }
        let pb = self.payload_bind(n).expect("checked by the caller");
        let (hold, tid, tag, idx, depth, sole_owner) = (
            pb.hold.clone(),
            pb.tid,
            pb.tag,
            pb.idx,
            pb.depth,
            pb.sole_owner,
        );
        // Taking a payload out edits the enum it lives in, and a value enum
        // is a copy with no object to edit or check for uniqueness: the type
        // goes back to being a heap object, as at `transfer` above.
        if self.typedefs[tid as usize].is_value {
            let name = self.typedefs[tid as usize].name.clone();
            return Err(self.box_named(name, span, "have a payload moved out of it"));
        }
        if !sole_owner {
            // The tail only when a copy is possible at all: advising `clone`
            // on a `net.Conn` would send the reader to a second error.
            let tail = match self.resource_of(v.ty) {
                Some(_) => String::new(),
                None => format!(" Or use clone({n}) to send a copy."),
            };
            return Err(Diag::new(
                span,
                format!(
                    "`{n}` lives inside a value this `match` did not create, so it \
                     cannot be taken out and moved -- whoever else holds that value \
                     would be left with a hole. Match the call that produces it \
                     directly, so the `match` is its only owner.{tail}"
                ),
            ));
        }
        if self.scopes.len() != depth {
            return Err(Diag::new(
                span,
                format!(
                    "`{n}` is bound by the enclosing `case` and cannot be moved from \
                     inside a nested block; a move inside a loop or a branch would run \
                     a different number of times than it was checked. Move it in the \
                     `case` body itself."
                ),
            ));
        }
        let obj = self
            .lookup(&hold)
            .expect("the match holds the scrutinee for the whole arm")
            .1;
        // The ENUM must be unique, not just the payload: taking the payload
        // out edits the enum, and an enum a second reference reaches would be
        // left with a cleared slot under it. Its graph includes the payload,
        // so this one check answers both questions.
        self.push(Inst::Call {
            dst: None,
            func: "rt_check_unique".to_string(),
            args: vec![obj],
        });
        self.arena_unhold(obj, v.val());
        self.push(Inst::EnumTake { obj, tid, tag, idx });
        // An enum in an arena stays there and is let go of here, so its
        // arena does not cross with a payload that is in it too.
        if self.arenas {
            self.push(Inst::Call {
                dst: None,
                func: "rt_check_unique".to_string(),
                args: vec![v.val()],
            });
        }
        // Heap watch: the payload alone leaves this task's books -- the
        // enum stays here and is released here.
        self.push(Inst::Call {
            dst: None,
            func: "rt_hw_send".to_string(),
            args: vec![v.val()],
        });
        // The value read out of the slot is now owned by the receiver, and it
        // was never a statement temporary, so there is nothing to un-register.
        self.moved.push(n.to_string());
        Ok(())
    }

    /// Whether `v` is what the caller passed for a parameter or `this`. A
    /// parameter that was assigned to has another value by then.
    pub(super) fn is_param(&self, v: Value) -> bool {
        self.blocks[0].params.contains(&v)
    }

    fn owns_local(&self, name: &str) -> bool {
        self.owned.iter().any(|ns| ns.iter().any(|n| n == name))
    }

    /// Mark a local as moved. Any later use is a compile error.
    fn mark_moved(&mut self, name: &str, span: Span) -> Result<(), Diag> {
        if self.binding(name).is_none() {
            return Ok(());
        }
        if self.moved.contains(&name.to_string()) {
            return Err(Diag::new(span, format!("`{name}` was already moved")));
        }
        // A move may only take a local declared in THIS scope.
        //
        // The move set is one flat set of names per function, with no notion
        // of the control-flow graph, so a move inside a loop body is checked
        // once and executed every iteration, and a move inside one arm of an
        // `if` silently suppresses the release on the arm that did not move.
        // Both are real bugs and both vanish if a move can only reach
        // something the current scope owns. The cost is a rename or an inner
        // binding, which the diagnostic asks for.
        if !self
            .owned
            .last()
            .is_some_and(|ns| ns.iter().any(|n| n == name))
        {
            return Err(Diag::new(
                span,
                format!(
                    "`{name}` is declared outside this block and cannot be moved from \
                     here; a move inside a loop or a branch would run a different \
                     number of times than it was checked. Bind it in this block first."
                ),
            ));
        }
        self.map_var_moved(name);
        self.moved.push(name.to_string());
        // A moved local must not be released at scope end: the value now
        // belongs to whoever received it.
        for names in self.owned.iter_mut() {
            names.retain(|n| n != name);
        }
        Ok(())
    }

    /// Whether values of this type are REFCOUNTED.
    ///
    /// The representational question, and the only one the refcount traffic
    /// should ever ask. `is_ref` is the SURFACE question -- "is this a
    /// reference type" in the sense of reference §3.7 -- and the two now
    /// differ for exactly one kind of type: a value enum is a reference type
    /// that is not managed. Every rule the language states about reference
    /// types (a thread boundary moves, `clone` makes a second object, `==`
    /// is the type's `eq`) keeps asking `is_ref`, which is why making an
    /// enum a value changes nothing a program can see.
    ///
    /// A value enum that carries a reference (docs/value-enums.md §7) IS
    /// managed: its refcount is its payload's, so a copy retains and a
    /// release releases exactly as a reference would.
    pub(crate) fn is_managed(&self, t: Ty) -> bool {
        self.is_ref(t) && (!self.is_value_enum(t) || self.is_counted_value(t))
    }

    /// Whether `t` is a value enum some variant of which carries a
    /// reference: refcounted through it, never stored inside anything.
    pub(super) fn is_counted_value(&self, t: Ty) -> bool {
        matches!(self.irty(t), IrTy::Val(tid) if self.typedefs[tid as usize].holds_ref())
    }

    /// Whether an IR value of shape `t` is refcounted: a reference, or a
    /// value enum that carries one (`RcInc`/`RcDec` on it reach the payload).
    pub(super) fn ir_managed(&self, t: IrTy) -> bool {
        match t {
            IrTy::Val(tid) => self.typedefs[tid as usize].holds_ref(),
            t => t.is_managed(),
        }
    }

    /// `rc_inc`, but only on a value the IR says is managed.
    ///
    /// Every retain in the lowering goes through here rather than pushing the
    /// instruction, so a value enum reaching a site that would have retained
    /// it costs nothing and cannot emit `rc_inc` on a struct. The IR verifier
    /// checks that no `rc_inc` escaped this. Nobody counts the references to
    /// an object in the frame (stack.rs) or to an item of a FlatList (flat.rs).
    pub(super) fn rc_inc(&mut self, val: Value) {
        if self.counted(val) {
            self.push(Inst::RcInc { val });
        }
    }

    pub(super) fn rc_dec(&mut self, val: Value) {
        if self.counted(val) {
            self.push(Inst::RcDec { val });
        }
    }

    pub(super) fn counted(&self, val: Value) -> bool {
        !self.on_stack(val) && !self.is_item(val) && self.ir_managed(self.types[val.0 as usize])
    }

    /// Give up on representing `t` as a value and ask for the whole program
    /// to be lowered again with it boxed (`lower_program`).
    ///
    /// The `Diag` returned is never shown: the driver sees a non-empty
    /// demotion list and starts over. It is worded anyway, because a bug that
    /// let it escape should say what happened.
    pub(super) fn box_it(&mut self, t: Ty, span: Span, why: &str) -> Diag {
        let name = match self.underlying(t) {
            Ty::User(i) => self.ty_exprs[i as usize].name.clone(),
            _ => unreachable!("only a user type can be a value enum"),
        };
        self.box_named(name, span, why)
    }

    /// `box_it` where nothing stops: lowering goes on, and what it makes is
    /// thrown away because the type was asked for.
    pub(super) fn ask_boxed(&self, t: Ty) {
        if let Ty::User(i) = self.underlying(t) {
            let name = self.ty_exprs[i as usize].name.clone();
            self.demote.borrow_mut().insert(name);
        }
    }

    /// `box_it`, by the type's name.
    fn box_named(&mut self, name: String, span: Span, why: &str) -> Diag {
        self.demote.borrow_mut().insert(name.clone());
        Diag::new(
            span,
            format!("internal: `{name}` must be a heap object to {why}; lowering again"),
        )
    }

    /// Emit rc_dec for every owned local in the innermost scope.
    pub(super) fn release_scope(&mut self) {
        let names = self.owned.last().cloned().unwrap_or_default();
        self.release_names(&names);
    }

    /// Release every owned local in every enclosing scope, innermost first.
    /// Used on `return` and on falling off the end of a function.
    pub(super) fn release_all(&mut self) {
        self.release_to_depth(0);
    }

    /// Release owned locals from the innermost scope down to `depth`
    /// included. Used by `break` and `continue`, which leave every scope
    /// inside the loop body.
    ///
    /// This leaves `const` blocks too, without ever returning from the Rust
    /// call that is lowering them, so each freeze is undone here: when the
    /// scope of its block is released and before the next one is, as where
    /// the block runs to its end. The next one may hold the last reference
    /// to the frozen object. A `trap` needs none of it: nothing runs after.
    pub(super) fn release_to_depth(&mut self, depth: usize) {
        let all: Vec<Vec<String>> = self.owned.clone();
        let mut left = None;
        for (i, names) in all.iter().enumerate().skip(depth).rev() {
            self.release_names(names);
            let keep = self.freezes.iter().filter(|z| z.scope < i).count();
            if self.freezes.len() > keep {
                let active = self.freezes.clone();
                self.thaw(keep);
                self.freezes.truncate(keep);
                left.get_or_insert(active);
            }
        }
        if let Some(active) = left {
            self.freezes = active;
        }
    }

    /// Undo every freeze but the first `n`, and end the loops over maps among
    /// them, the last one first
    /// (docs/const-decision.md, "`const` is also a block").
    pub(super) fn thaw(&mut self, n: usize) {
        for z in self.freezes.clone().into_iter().skip(n).rev() {
            self.push(Inst::Call {
                dst: None,
                func: if z.walk {
                    "rt_map_leave"
                } else {
                    "rt_freeze_leave"
                }
                .to_string(),
                args: vec![z.obj, z.took],
            });
        }
    }

    /// Release only the temporaries registered since `mark`.
    ///
    /// Needed by `&&` and `||`: the right-hand operand is lowered into its
    /// own block, and anything it allocates must be released THERE. Left to
    /// the statement's flush, the release lands in the merge block, which the
    /// short-circuit edge reaches without ever having run the operand -- so
    /// the value does not dominate its own release, and the emitted C reads
    /// an uninitialised pointer.
    pub(super) fn flush_temps_since(&mut self, mark: usize) {
        let temps: Vec<Value> = self.stmt_temps.split_off(mark);
        for v in temps {
            self.rc_dec(v);
        }
    }

    /// Release what may be the source of a piece and was registered since
    /// `mark`, except `keep`, which was
    /// made from them and is about to cross to another thread.
    ///
    /// `send(c, line().trim())`: what crosses is a piece of `line()`'s result
    /// (runtime/rt.h, StrPiece and RtPieces), and the uniqueness check counts the
    /// references to that too. Left to the statement's flush, this very
    /// statement would be the one that still holds it. Only strings, bytes
    /// and lists that lead to no destructor: nobody can see when one goes.
    pub(super) fn flush_sources_since(&mut self, mark: usize, keep: &Val) {
        if !keep.owned {
            return;
        }
        for v in self.stmt_temps.split_off(mark) {
            let is_source = match self.types[v.0 as usize] {
                IrTy::Ref(Rt::Str | Rt::Bytes) => true,
                IrTy::Ref(Rt::List(i)) => self.resource_of_type(i).is_none(),
                _ => false,
            };
            if is_source && v != keep.val() {
                self.rc_dec(v);
            } else {
                self.stmt_temps.push(v);
            }
        }
    }

    pub(super) fn flush_temps(&mut self) {
        let temps = std::mem::take(&mut self.stmt_temps);
        for v in temps {
            self.rc_dec(v);
        }
    }
}
