//! `for (K key, V value in m) { .. }` over a `Map` or an `OrderedMap`
//! (docs/reference.md §5.5).
//!
//! The loop goes over the slots of the map's own table: no list, no search.
//!
//!     took = rt_map_enter(m);  end = rt_map_end(m)
//!   header(i):
//!     at = rt_map_next(m, i, end);  brif at < end, body, exit
//!   body:
//!     key = rt_map_key_at(m, at);  value = rt_map_val_at(m, at)
//!     ..
//!     jump header(at + 1)
//!   exit:
//!     rt_map_leave(m, took)
//!
//! Between `rt_map_enter` and `rt_map_leave` the runtime moves no entry of
//! the map (runtime/rt.h). `rt_map_leave` stands on every way out, as the end
//! of a `const` block does, and for the same reason (`Frozen`).
//!
//! The body may take out or replace the very entry its variables came from,
//! so they hold references of their own. `rt_map_hold` and `rt_map_drop` say
//! where; src/middle/map_loops.rs, which knows the whole program, makes
//! counts of them, or nothing where no entry can go.

use super::{Frozen, LoopCtx, Lowerer, Val};
use crate::front::ast::*;
use crate::front::diag::{Diag, Span};
use crate::middle::ir::{ArithOp, Cmp, Inst, IrTy, Term, Value};
use std::collections::HashMap;

/// A loop over a map that is being lowered.
pub(super) struct MapLoop {
    map: Value,
    took: Value,
    line: u32,
    /// How the program reaches the map, if that is through fields the body
    /// does not set: the variable it starts from, and the fields.
    path: Option<(Value, Vec<String>)>,
    /// The variables that hold a reference.
    held: Vec<String>,
}

impl Lowerer {
    pub(super) fn lower_formap(
        &mut self,
        key: Option<&LoopVar>,
        val: Option<&LoopVar>,
        iter: &Expr,
        body: &[Stmt],
        span: Span,
    ) -> Result<(), Diag> {
        for v in [key, val].into_iter().flatten() {
            self.check_shadow(&v.name, v.span)?;
        }
        if let (Some(k), Some(v)) = (key, val) {
            if k.name == v.name {
                return Err(Diag::new(
                    v.span,
                    format!("`{}` names both the key and the value; rename one", v.name),
                ));
            }
        }
        let map = self.lower_expr(iter)?;
        let Some((kt, vt)) = self.map_kv(map.ty) else {
            return Err(self.no_map(map.ty, iter, span));
        };
        for (var, held) in [(key, kt), (val, vt)] {
            if let Some(v) = var.filter(|v| !self.assignable(held, v.ty)) {
                return Err(Diag::new(v.span, self.mismatch(v.ty, held)));
            }
        }

        let is_const_map = self.refuse_const_write(iter, span).is_err();

        // The loop holds the map, so neither a new value for the variable it
        // was read from nor the end of every other reference ends it. A
        // variable that the body does not assign holds it already, and
        // nothing can move one of an outer block to another thread.
        let mut assigned = Vec::new();
        Self::assigned_names(body, &mut assigned);
        let is_held = matches!(iter, Expr::Var(n, _)
            if self.binding(n).is_some() && !assigned.contains(n));

        // Unique names, for the reason `lower_forin` gives.
        self.synth += 1;
        let map_name = format!("$map{}", self.synth);
        let idx_name = format!("$i{}", self.synth);
        let obj = map.val();
        self.scopes.push(HashMap::new());
        self.owned.push(Vec::new());
        if map.owned {
            self.stmt_temps.retain(|t| *t != obj);
        } else if !is_held {
            self.rc_inc(obj);
        }
        self.bind(&map_name, (map.ty, obj, true));
        if map.owned || !is_held {
            self.owned.last_mut().unwrap().push(map_name);
        }

        // A scope of its own inside that one: on the way out the loop ends
        // first, and then the map is let go of (`release_to_depth`).
        self.scopes.push(HashMap::new());
        self.owned.push(Vec::new());
        let took = self.rt_value("rt_map_enter", vec![obj], Ty::Int).val();
        let walks = self.freezes.len();
        self.freezes.push(Frozen {
            obj,
            took,
            scope: self.owned.len() - 1,
            walk: true,
        });
        let end = self.rt_value("rt_map_end", vec![obj], Ty::Int).val();
        let zero = self.new_val(IrTy::I64);
        self.push(Inst::IConst { dst: zero, val: 0 });
        self.bind(&idx_name, (Ty::Int, zero, false));
        self.flush_temps();
        let path = self.fields_from(iter).filter(|(_, fields)| {
            let mut set = Vec::new();
            set_fields(body, &mut set);
            Self::assigned_names(body, &mut set);
            !fields.is_empty() && !fields.iter().any(|f| set.contains(f))
        });
        self.map_loops.push(MapLoop {
            map: obj,
            took,
            line: span.line,
            path,
            held: Vec::new(),
        });

        let mut names = vec![idx_name.clone()];
        Self::assigned_names(body, &mut names);
        names.retain(|x| self.lookup(x).is_some());
        names.sort();
        let carried: Vec<(Ty, Value)> = names.iter().map(|x| self.lookup(x).unwrap()).collect();
        let header = self.new_block();
        let body_bb = self.new_block();
        let exit_bb = self.new_block();
        self.terminate(Term::Jump {
            to: header,
            args: carried.iter().map(|(_, v)| *v).collect(),
        });
        let mut params = |to| {
            let ps: Vec<Value> = (carried.iter())
                .map(|(t, _)| self.new_val(self.irty(*t)))
                .collect();
            let b = self.blocks.iter_mut().find(|b| b.id == to).unwrap();
            b.params = ps.clone();
            ps
        };
        let (hp, ep) = (params(header), params(exit_bb));

        self.switch_to(header);
        for (x, p) in names.iter().zip(&hp) {
            self.rebind(x, *p);
        }
        let from = self.lookup(&idx_name).unwrap().1;
        let at = self.rt_value("rt_map_next", vec![obj, from, end], Ty::Int);
        let at = at.val();
        let cond = self.new_val(IrTy::I1);
        self.push(Inst::ICmp {
            dst: cond,
            cmp: Cmp::Lt,
            lhs: at,
            rhs: end,
        });
        self.terminate(Term::Brif {
            cond,
            then: body_bb,
            then_args: Vec::new(),
            els: exit_bb,
            els_args: hp,
        });

        self.switch_to(body_bb);
        // First, so that `continue` goes on behind this entry.
        let one = self.new_val(IrTy::I64);
        self.push(Inst::IConst { dst: one, val: 1 });
        let next = self.new_val(IrTy::I64);
        self.push(Inst::Arith {
            dst: next,
            op: ArithOp::Add,
            lhs: at,
            rhs: one,
        });
        self.rebind(&idx_name, next);
        self.scopes.push(HashMap::new());
        self.owned.push(Vec::new());
        let vars_from = self.loop_vars.len();
        for (var, held, read) in [(key, kt, "rt_map_key_at"), (val, vt, "rt_map_val_at")] {
            let Some(var) = var else { continue };
            // Borrowed from the map, so not `rt_value`, which owns what it gives.
            let raw = self.new_val(self.irty(held));
            self.push(Inst::Call {
                dst: Some(raw),
                func: read.to_string(),
                args: vec![obj, at],
            });
            let v = self.coerce(Val::new(raw, held, false), var.ty).val();
            if self.is_ref(held) {
                if self.counted(v) {
                    self.rt_void("rt_map_hold", vec![v, took]);
                }
                self.owned.last_mut().unwrap().push(var.name.clone());
                let this = self.map_loops.last_mut().unwrap();
                this.held.push(var.name.clone());
            }
            // The body may change a field of the value, unless the map is const.
            // A key it may not: the map finds the entry by it.
            let is_const = read == "rt_map_key_at" || is_const_map;
            self.bind(&var.name, (var.ty, v, is_const));
            self.loop_vars.push(var.name.clone());
        }

        self.loops.push(LoopCtx {
            header,
            exit: exit_bb,
            carried: names.clone(),
            depth: self.owned.len() - 1,
            broke: false,
        });
        let lowered = self.lower_block(body);
        self.loops.pop();
        self.loop_vars.truncate(vars_from);
        lowered?;

        let live = !self.terminated();
        if live {
            self.release_scope();
        }
        self.map_loops.pop();
        self.scopes.pop();
        self.owned.pop();
        if live {
            let back = names.iter().map(|x| self.lookup(x).unwrap().1).collect();
            self.terminate(Term::Jump {
                to: header,
                args: back,
            });
        }

        self.switch_to(exit_bb);
        for (x, p) in names.iter().zip(&ep) {
            self.rebind(x, *p);
        }
        self.thaw(walks);
        self.freezes.truncate(walks);
        self.scopes.pop();
        self.owned.pop();
        self.release_scope();
        self.scopes.pop();
        self.owned.pop();
        Ok(())
    }

    fn bind(&mut self, name: &str, to: super::Binding) {
        let scope = self.scopes.last_mut().expect("a loop has a scope");
        scope.insert(name.to_string(), to);
    }

    /// Two variables over something that is no map.
    fn no_map(&self, t: Ty, iter: &Expr, span: Span) -> Diag {
        let is_bytes = self.underlying(t) == Ty::Bytes;
        let elem = (self.seq_elem(t).or(self.flat_elem(t))).or(is_bytes.then_some(Ty::Int));
        match elem {
            Some(e) => Diag::new(
                span,
                format!(
                    "only a map has a key and a value; a loop over {} has one variable: \
                     `for ({} x in ..)`, and `for (int i in 0 .. n)` counts",
                    self.a_ty(t),
                    self.tyname(e)
                ),
            ),
            None => Diag::new(
                iter.span(),
                format!("{} cannot be iterated", self.tyname(t)),
            ),
        }
    }

    /// The variable, or receiver, that a chain of fields starts from, and the
    /// fields.
    fn fields_from(&self, e: &Expr) -> Option<(Value, Vec<String>)> {
        match e {
            Expr::This(_) => Some((self.recv?.1, Vec::new())),
            Expr::Var(n, _) => match self.lookup(n) {
                Some((_, v)) => Some((v, Vec::new())),
                None => self.recv_field(n).map(|(_, v, _)| (v, vec![n.clone()])),
            },
            Expr::Field(o, f, _) => {
                let (root, mut fields) = self.fields_from(o)?;
                fields.push(f.clone());
                Some((root, fields))
            }
            _ => None,
        }
    }

    /// `m.clear()` in the body of a loop over `m`. Where the map only might
    /// be the same one the runtime finds out.
    pub(super) fn refuse_clear_in_loop(
        &self,
        obj: &Expr,
        map: &Val,
        span: Span,
    ) -> Result<(), Diag> {
        // A distinct map may declare a `clear` of its own.
        let own = |t| {
            let name = &self.typedefs[t as usize].name;
            self.sigs.contains_key(&format!("{name}.clear"))
        };
        if self.map_kv(map.ty).is_none() || self.tdef_of(map.ty).is_some_and(own) {
            return Ok(());
        }
        let path = self.fields_from(obj);
        let same = |l: &&MapLoop| l.map == map.val() || (l.path.is_some() && l.path == path);
        match self.map_loops.iter().rev().find(same) {
            Some(l) => Err(Diag::new(
                span,
                format!(
                    "this clears the map that the loop at line {} goes over; clear it after \
                     the loop, or `remove` single entries",
                    l.line
                ),
            )),
            None => Ok(()),
        }
    }

    /// The loop over a map that holds `name`, a variable of it, for the body.
    fn map_loop_of(&self, name: &str) -> Option<Value> {
        let holds = |l: &&MapLoop| l.held.iter().any(|n| n == name);
        self.map_loops.iter().find(holds).map(|l| l.took)
    }

    /// Let go of a variable of a loop over a map. False if it is none.
    pub(super) fn map_var_dropped(&mut self, name: &str, v: Value) -> bool {
        let Some(took) = self.map_loop_of(name) else {
            return false;
        };
        if self.counted(v) {
            self.rt_void("rt_map_drop", vec![v, took]);
        }
        true
    }

    /// `name` is handed to another thread, with the reference it holds.
    pub(super) fn map_var_moved(&mut self, name: &str) {
        if let (Some(took), Some((_, v))) = (self.map_loop_of(name), self.lookup(name)) {
            self.rt_void("rt_map_moved", vec![v, took]);
        }
    }
}

/// The names of the fields that statements set, in any object.
fn set_fields(stmts: &[Stmt], out: &mut Vec<String>) {
    for s in stmts {
        match s {
            Stmt::SetField { field, .. } => out.push(field.clone()),
            Stmt::Match { arms, .. } => arms.iter().for_each(|a| set_fields(&a.body, out)),
            Stmt::If { then, els, .. } => {
                set_fields(then, out);
                set_fields(els.as_deref().unwrap_or_default(), out);
            }
            Stmt::While { body, .. }
            | Stmt::ForIn { body, .. }
            | Stmt::ForMap { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::ConstBlock { body, .. } => set_fields(body, out),
            Stmt::Decl { .. }
            | Stmt::Assign { .. }
            | Stmt::Return { .. }
            | Stmt::Eval { .. }
            | Stmt::Break { .. }
            | Stmt::Continue { .. }
            | Stmt::Spawn { .. }
            | Stmt::SetIndex { .. } => {}
        }
    }
}
