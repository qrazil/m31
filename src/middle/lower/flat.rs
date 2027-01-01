//! `FlatList<T>`: a list that holds its items themselves, side by side
//! (docs/reference.md §3.9a).
//!
//! A `Ref` to an item is the address of its place in the list. Nobody counts
//! such references, so a variable that names an item keeps the LIST alive
//! instead, where nothing else does, and is never given another object. That
//! no reference to an item is kept, and that the list does not change its
//! size under one, is checked on the finished program, in
//! src/middle/flat.rs.
//!
//! A new item is built in the frame of the function, like an object of
//! `stack(..)`, and its content is moved into the list at once
//! (`rt_flat_push`, `rt_flat_set`): an argument of its construction may
//! change the list, so the place in the list is taken last.

use super::{Lowerer, Val};
use crate::front::ast::{Args, Expr, Stmt, Ty, TypeDecl};
use crate::front::diag::{Diag, Span};
use crate::middle::ir::{Inst, IrTy, Place, StackSite, Value};
use crate::middle::loops::inst_dsts;
use std::collections::{HashMap, HashSet};

/// What one function does with items of lists.
#[derive(Default)]
pub(super) struct Items {
    /// The list each such value refers into.
    list: HashMap<Value, Value>,
    /// What the program calls each of them (`ir::Source::items`).
    pub shown: Vec<(Value, String, Span)>,
    /// The results of calls that are built in the frame and moved into a
    /// list.
    pub moved: Vec<StackSite>,
    /// Every name the function assigns to.
    pub assigned: HashSet<String>,
    /// The next `clone` is to copy field by field, whatever else the program
    /// has: its result goes into a list.
    pub by_fields: bool,
}

impl Lowerer {
    /// Refuse a `FlatList` of something that is not a struct.
    pub(super) fn check_flat_item(&mut self, t: &TypeDecl) -> Result<(), Diag> {
        if !t.name.starts_with("FlatList$") {
            return Ok(());
        }
        let item = t.fields[0].ty;
        // Named as in the file that declares it.
        let own = self
            .tdef_of(item)
            .map(|i| self.type_module[i as usize].clone());
        let saved = std::mem::replace(&mut self.cur_module, own.unwrap_or_default());
        let shown = self.tyname(item);
        self.cur_module = saved;
        let why = match self.tdef_of(self.underlying(item)) {
            None => "is no struct, and a List holds such values side by side already",
            Some(tid) => {
                let def = &self.typedefs[tid as usize];
                if def.is_interface {
                    "is an interface, whose objects differ in size"
                } else if def.is_enum {
                    "is an enum, whose variants differ in size"
                } else if def.is_chan {
                    "is a collection, which has its content elsewhere"
                } else if self.type_const[tid as usize] {
                    "is a `const type`, whose objects may be kept by anybody"
                } else if def.fields.is_empty() {
                    "has no fields"
                } else {
                    return Ok(());
                }
            }
        };
        Err(Diag::new(
            t.span,
            format!(
                "a FlatList holds the items themselves, so they have to be structs with fields; \
                 `{shown}` {why}: use `List<{shown}>`"
            ),
        )
        .in_module(&t.module))
    }

    pub(super) fn is_item(&self, v: Value) -> bool {
        self.items.list.contains_key(&v)
    }

    /// `dst` is `src` seen as an interface value.
    pub(super) fn same_item(&mut self, dst: Value, src: Value) {
        if let Some(list) = self.items.list.get(&src).copied() {
            self.items.list.insert(dst, list);
        }
    }

    /// Item `i` of the list `o`, which `e` is the expression of.
    pub(super) fn item_at(&mut self, e: &Expr, o: &Val, i: Value, item: Ty, span: Span) -> Val {
        let d = self.new_val(self.irty(item));
        self.push(Inst::Call {
            dst: Some(d),
            func: "rt_flat_at".to_string(),
            args: vec![o.val(), i],
        });
        self.items.list.insert(d, o.val());
        let shown = format!("`{}[..]`", path(e).unwrap_or_else(|| "..".to_string()));
        self.items.shown.push((d, shown, span));
        Val::new(d, item, false)
    }

    /// `name` is the variable of a loop over `list`, which the loop holds.
    pub(super) fn loop_item(&mut self, item: Value, list: Value, name: &str, span: Span) {
        self.items.list.insert(item, list);
        self.items.shown.push((item, format!("`{name}`"), span));
    }

    /// An operand that is an item: what keeps it is its list, so that is what
    /// is held, unless a variable of the function holds it already.
    pub(super) fn hold_list(&mut self, e: &Expr, item: Value) {
        let list = self.items.list[&item];
        if matches!(e, Expr::Index(o, ..) if self.stable(o)) {
            return;
        }
        self.rc_inc(list);
        self.stmt_temps.push(list);
    }

    /// `T name = init;` where `init` is the item `val`.
    pub(super) fn bind_item(
        &mut self,
        name: &str,
        ty: Ty,
        init: &Expr,
        val: Value,
        is_const: bool,
        span: Span,
    ) -> Result<(), Diag> {
        if is_const {
            return Err(Diag::new(
                init.span(),
                format!(
                    "a `const` keeps what it names as it is now, and this is an item inside a \
                     FlatList, which can change; write `const {} {name} = clone(..)` of it",
                    self.tyname(ty)
                ),
            ));
        }
        // Another name for an item: the first one stands in a block around
        // this one, and holds the list.
        if !matches!(init, Expr::Var(..)) {
            let fixed = matches!(init, Expr::Index(o, ..)
                if matches!(&**o, Expr::Var(n, _)
                    if self.lookup(n).is_some() && !self.items.assigned.contains(n)));
            if !fixed {
                let list = self.items.list[&val];
                self.rc_inc(list);
                self.hold_in_block(list);
            }
            self.items.shown.push((val, format!("`{name}`"), span));
        }
        self.scopes
            .last_mut()
            .expect("a declaration stands in a block")
            .insert(name.to_string(), (ty, val, false));
        Ok(())
    }

    /// The block owns a reference to `list` from here on.
    fn hold_in_block(&mut self, list: Value) {
        let t = self.types[list.0 as usize].type_id();
        let t = t.expect("a list has a type of its own") as usize;
        let name = self.typedefs[t].name.clone();
        let ty = self.ty_named(&name).expect("it is declared");
        self.synth += 1;
        let hidden = format!("$list{}", self.synth);
        let scope = self.scopes.last_mut().expect("in a block");
        scope.insert(hidden.clone(), (ty, list, true));
        self.owned.last_mut().expect("in a block").push(hidden);
    }

    /// The declaration `s` named an item, and `rest` follows it in its block:
    /// nothing there may give the name another object.
    pub(super) fn refuse_reassigned_item(&self, s: &Stmt, rest: &[Stmt]) -> Result<(), Diag> {
        let Stmt::Decl { name, span, .. } = s else {
            return Ok(());
        };
        if !self.lookup(name).is_some_and(|(_, v)| self.is_item(v)) {
            return Ok(());
        }
        let mut assigned = Vec::new();
        Self::assigned_names(rest, &mut assigned);
        if !assigned.contains(name) {
            return Ok(());
        }
        Err(Diag::new(
            *span,
            format!(
                "`{name}` refers to an item inside a FlatList here and is given another object \
                 later; remember the index of the item, or bind a copy with `clone(..)`"
            ),
        ))
    }

    /// The new item that `e` builds, in the frame, ready to be moved into a
    /// list; `to` says what would take it.
    fn new_item(&mut self, e: &Expr, item: Ty, to: &str) -> Result<Value, Diag> {
        // What the item itself holds goes where the brackets around this say,
        // but not into the frame: the list lives on.
        let outer = self.place;
        if outer == Place::Stack {
            self.place = Place::Heap;
        }
        let here = self.place;
        let earlier = self.types.len();
        self.items.by_fields = matches!(e, Expr::Call(n, ..) if n == "clone");
        let v = self.lower_expr_as(e, item);
        self.items.by_fields = false;
        self.place = outer;
        let mut v = v?;
        if !self.accept(&mut v, item) {
            return Err(Diag::new(e.span(), self.mismatch(item, v.ty)));
        }
        let val = v.val();
        if val.0 as usize >= earlier && self.build_moved(val, item, here, e.span()) {
            self.stmt_temps.retain(|t| *t != val);
            return Ok(val);
        }
        let what = match e {
            Expr::Var(n, _) => n.as_str(),
            _ => "..",
        };
        Err(Diag::new(
            e.span(),
            format!(
                "a FlatList holds its items itself, and this is an object that exists already; \
                 write `{to}clone({what}){}` to put a copy in the list",
                if to.ends_with('(') { ")" } else { "" }
            ),
        ))
    }

    /// Have `v` built in the frame, if this statement builds it or calls a
    /// function of the program that gives it back.
    fn build_moved(&mut self, v: Value, item: Ty, here: Place, span: Span) -> bool {
        // `push(stack(..))`: that one ends with the block.
        if self.on_stack(v) {
            return false;
        }
        let cur = self.cur;
        let insts = &mut self.blocks[cur].insts;
        let Some(at) = insts.iter().rposition(|i| inst_dsts(i).contains(&v)) else {
            return false;
        };
        match &mut insts[at] {
            Inst::Alloc { place, .. } if *place == here => {
                *place = Place::Stack;
                return true;
            }
            Inst::Call { func, .. } if !func.starts_with("rt_") => {}
            Inst::CallIface { .. } => {}
            _ => return false,
        }
        let room = self.room_for(at, self.types[v.0 as usize]);
        self.items.moved.push(StackSite {
            val: room,
            shown: self.tyname(item),
            span,
            depth: self.owned.len(),
            moved: true,
        });
        true
    }

    /// `clone(v)` of a whole list. The items are copied field by field, like
    /// one of them.
    pub(super) fn clone_flat(&mut self, v: &Val, span: Span) -> Result<Val, Diag> {
        let item = self.flat_elem(v.ty).expect("asked by the caller");
        if let Some(t) = self.tdef_of(self.underlying(item)) {
            if self.has_destructor(t) {
                return Err(Diag::new(
                    span,
                    format!(
                        "`{}` cannot be cloned: its items own a resource (they have a \
                         destructor), and a copy would release it a second time",
                        self.tyname(v.ty)
                    ),
                ));
            }
        }
        Ok(self.rt_value("rt_clone", vec![v.val()], v.ty))
    }

    /// `[a, b]` and `[]` where a FlatList is wanted.
    pub(super) fn flat_literal(&mut self, e: &Expr, ty: Ty, item: Ty) -> Result<Val, Diag> {
        let items =
            match e {
                Expr::SeqLit(items, _) => items,
                Expr::RepeatLit(_, _, span) => return Err(Diag::new(
                    *span,
                    "`[x; n]` puts one object in every place, and each item of a FlatList is an \
                     object of its own; start with `[]`, `reserve(n)` and push each item",
                )),
                other => {
                    return Err(Diag::new(
                        other.span(),
                        format!("{} holds items; write them as [a, b]", self.tyname(ty)),
                    ))
                }
            };
        let list = self.rt_value("rt_flat_new", vec![], ty);
        if self.on_stack(list.val()) {
            self.copies(list.val());
        }
        if items.len() > 1 {
            let n = self.new_val(IrTy::I64);
            self.push(Inst::IConst {
                dst: n,
                val: items.len() as i64,
            });
            self.rt_void("rt_flat_reserve", vec![list.val(), n]);
        }
        for it in items {
            let v = self.new_item(it, item, "")?;
            self.rt_void("rt_flat_push", vec![list.val(), v]);
        }
        Ok(list)
    }

    /// `v[i] = X;`, with the list evaluated and held.
    pub(super) fn set_item(
        &mut self,
        list: &Val,
        item: Ty,
        index: &Expr,
        value: &Expr,
    ) -> Result<(), Diag> {
        let i = self.lower_expr(index)?;
        if self.underlying(i.ty) != Ty::Int {
            return Err(Diag::new(index.span(), self.mismatch(Ty::Int, i.ty)));
        }
        let v = self.new_item(value, item, "")?;
        self.rt_void("rt_flat_set", vec![list.val(), i.val(), v]);
        self.flush_temps();
        Ok(())
    }

    /// The methods of a FlatList.
    pub(super) fn lower_flat_method(
        &mut self,
        o: &Val,
        item: Ty,
        m: &str,
        args: &Args,
        span: Span,
    ) -> Result<Val, Diag> {
        let takes = match m {
            "size" | "pop" | "clear" | "sort" => 0,
            "push" | "truncate" | "reserve" => 1,
            _ => {
                return Err(Diag::new(
                    span,
                    format!(
                        "{} has no method `{m}`; it has `push`, `pop`, `size`, `clear`, \
                         `truncate`, `reserve` and `sort`",
                        self.tyname(o.ty)
                    ),
                ))
            }
        };
        if !args.named.is_empty() {
            return Err(Diag::new(span, format!("`{m}` takes no named arguments")));
        }
        if args.pos.len() != takes {
            let n = if takes == 0 {
                "no arguments"
            } else {
                "one argument"
            };
            return Err(Diag::new(span, format!("`{m}` takes {n}")));
        }
        Ok(match m {
            "size" => self.rt_value("rt_flat_len", vec![o.val()], Ty::Int),
            "pop" => self.rt_value("rt_flat_pop", vec![o.val()], item),
            "clear" => self.rt_void("rt_flat_clear", vec![o.val()]),
            "push" => {
                let v = self.new_item(&args.pos[0], item, "push(")?;
                self.rt_void("rt_flat_push", vec![o.val(), v])
            }
            "sort" => {
                self.check_sort(item, span)?;
                self.rt_void("rt_flat_sort", vec![o.val()])
            }
            _ => {
                let n = self.arg_of(&args.pos[0], Ty::Int)?;
                self.rt_void(&format!("rt_flat_{m}"), vec![o.val(), n])
            }
        })
    }
}

/// A variable and the fields read from it, as written.
fn path(e: &Expr) -> Option<String> {
    match e {
        Expr::Var(n, _) => Some(n.clone()),
        Expr::This(_) => Some("this".to_string()),
        Expr::Field(o, f, _) => Some(format!("{}.{f}", path(o)?)),
        _ => None,
    }
}
