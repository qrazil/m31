//! `FlatList<T>`, a list that holds its items themselves, side by side
//! (docs/reference.md §3.9a), and an `Array<T>` of structs, which is the same
//! with a fixed size (§3.9). Below, a list is either.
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
//! (`rt_flat_push`, `rt_flat_put`, `rt_flat_set`): an argument of its
//! construction may change the list, so the place in the list is taken last.

use super::{Lowerer, Val};
use crate::front::ast::{Args, Expr, Stmt, Ty, TypeDecl};
use crate::front::diag::{Diag, Span};
use crate::middle::ir::{ArithOp, Cmp, Inst, IrTy, Place, Rt, StackSite, Term, Value};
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
    /// What the program calls `list`.
    fn holder(&self, list: Value) -> &'static str {
        match self.types[list.0 as usize] {
            IrTy::Ref(Rt::FlatArray(_)) => "an Array",
            _ => "a FlatList",
        }
    }

    /// What the program calls the list that `item` is in.
    pub(super) fn holder_of(&self, item: Value) -> &'static str {
        self.holder(self.items.list[&item])
    }

    /// Refuse a `FlatList` of something that is not a struct, and an `Array`
    /// of an interface.
    pub(super) fn check_flat_item(&mut self, t: &TypeDecl) -> Result<(), Diag> {
        let array = t.name.starts_with("Array$");
        if !array && !t.name.starts_with("FlatList$") {
            return Ok(());
        }
        let item = t.fields[0].ty;
        let is_interface = |i: u32| self.typedefs[i as usize].is_interface;
        if array
            && !self
                .tdef_of(self.underlying(item))
                .is_some_and(is_interface)
        {
            return Ok(());
        }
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
                "{}; `{shown}` {why}: use `List<{shown}>`",
                if array {
                    "an Array holds its items side by side, so they have to be of one size"
                } else {
                    "a FlatList holds the items themselves, so they have to be structs with fields"
                }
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
                    "a `const` keeps what it names as it is now, and this is an item inside \
                     {}, which can change; write `const {} {name} = clone(..)` of it",
                    self.holder_of(val),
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
        let Some((_, item)) = self.lookup(name).filter(|(_, v)| self.is_item(*v)) else {
            return Ok(());
        };
        let mut assigned = Vec::new();
        Self::assigned_names(rest, &mut assigned);
        if !assigned.contains(name) {
            return Ok(());
        }
        Err(Diag::new(
            *span,
            format!(
                "`{name}` refers to an item inside {} here and is given another object \
                 later; remember the index of the item, or bind a copy with `clone(..)`",
                self.holder_of(item)
            ),
        ))
    }

    /// The new item that `e` builds, in the frame, ready to be moved into
    /// `list`; `to` says what would take it.
    fn new_item(&mut self, list: Value, e: &Expr, item: Ty, to: &str) -> Result<Value, Diag> {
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
        if val.0 as usize >= earlier && self.build_moved(val, list, item, here, e.span()) {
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
                "{} holds its items itself, and this is an object that exists already; \
                 write `{to}clone({what}){}` to put a copy in the {}",
                self.holder(list),
                if to.ends_with('(') { ")" } else { "" },
                match self.types[list.0 as usize] {
                    IrTy::Ref(Rt::FlatArray(_)) => "array",
                    _ => "list",
                }
            ),
        ))
    }

    /// Have `v` built in the frame, if this statement builds it or calls a
    /// function of the program that gives it back.
    fn build_moved(&mut self, v: Value, list: Value, item: Ty, here: Place, span: Span) -> bool {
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
        let into = self.holder(list);
        self.items.moved.push(StackSite {
            val: room,
            shown: self.tyname(item),
            span,
            depth: self.owned.len(),
            moved: Some(into),
        });
        true
    }

    /// `clone(v)` of a whole list. The items are copied field by field, like
    /// one of them.
    pub(super) fn clone_flat(&mut self, v: &Val, span: Span) -> Result<Val, Diag> {
        self.can_copy_items(v, span)?;
        Ok(self.rt_value("rt_clone", vec![v.val()], v.ty))
    }

    fn can_copy_items(&self, v: &Val, span: Span) -> Result<(), Diag> {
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
        Ok(())
    }

    /// `[a, b]`, `[x; n]` and `[]` where an Array of structs is wanted. `x` is
    /// evaluated for each item anew, so that no two of them share anything
    /// that one evaluation makes.
    pub(super) fn array_literal(&mut self, e: &Expr, ty: Ty, item: Ty) -> Result<Val, Diag> {
        let n = match e {
            Expr::SeqLit(items, _) => {
                let n = self.new_val(IrTy::I64);
                self.push(Inst::IConst {
                    dst: n,
                    val: items.len() as i64,
                });
                n
            }
            Expr::RepeatLit(_, n, _) => self.arg_of(n, Ty::Int)?,
            other => {
                return Err(Diag::new(
                    other.span(),
                    format!("{} holds elements; write them as [a, b]", self.tyname(ty)),
                ))
            }
        };
        let array = self.rt_value("rt_flat_array", vec![n], ty);
        if self.on_stack(array.val()) {
            self.copies(array.val());
        }
        match e {
            Expr::SeqLit(items, _) => {
                for it in items {
                    let v = self.new_item(array.val(), it, item, "")?;
                    self.rt_void("rt_flat_put", vec![array.val(), v]);
                }
            }
            Expr::RepeatLit(x, _, _) => self.repeat_item(array.val(), x, item, n)?,
            _ => unreachable!("refused above"),
        }
        Ok(array)
    }

    /// Put `n` items into `array`, each built by `x`.
    fn repeat_item(&mut self, array: Value, x: &Expr, item: Ty, n: Value) -> Result<(), Diag> {
        let (header, body, exit) = (self.new_block(), self.new_block(), self.new_block());
        let count = |l: &mut Self, val| {
            let dst = l.new_val(IrTy::I64);
            l.push(Inst::IConst { dst, val });
            dst
        };
        let zero = count(self, 0);
        self.terminate(Term::Jump {
            to: header,
            args: vec![zero],
        });
        let i = self.new_val(IrTy::I64);
        let at = self.blocks.iter().position(|b| b.id == header);
        self.blocks[at.expect("just made")].params = vec![i];
        self.switch_to(header);
        let more = self.new_val(IrTy::I1);
        self.push(Inst::ICmp {
            dst: more,
            cmp: Cmp::Lt,
            lhs: i,
            rhs: n,
        });
        self.terminate(Term::Brif {
            cond: more,
            then: body,
            then_args: Vec::new(),
            els: exit,
            els_args: Vec::new(),
        });
        self.switch_to(body);
        let mark = self.stmt_temps.len();
        let lazy = self.lazily.replace("the item that `[x; n]` repeats");
        let v = self.new_item(array, x, item, "");
        self.lazily = lazy;
        self.rt_void("rt_flat_put", vec![array, v?]);
        self.flush_temps_since(mark);
        let one = count(self, 1);
        let next = self.new_val(IrTy::I64);
        self.push(Inst::Arith {
            dst: next,
            op: ArithOp::Add,
            lhs: i,
            rhs: one,
        });
        self.terminate(Term::Jump {
            to: header,
            args: vec![next],
        });
        self.switch_to(exit);
        Ok(())
    }

    /// `[a, b]` and `[]` where a FlatList is wanted.
    pub(super) fn flat_literal(&mut self, e: &Expr, ty: Ty, item: Ty) -> Result<Val, Diag> {
        if self.is_flat_array(ty) {
            return self.array_literal(e, ty, item);
        }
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
            let v = self.new_item(list.val(), it, item, "")?;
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
        let v = self.new_item(list.val(), value, item, "")?;
        self.rt_void("rt_flat_set", vec![list.val(), i.val(), v]);
        self.flush_temps();
        Ok(())
    }

    /// The methods of a FlatList, and of an Array of structs.
    pub(super) fn lower_flat_method(
        &mut self,
        o: &Val,
        item: Ty,
        m: &str,
        args: &Args,
        span: Span,
    ) -> Result<Val, Diag> {
        let array = self.is_flat_array(o.ty);
        let takes = match m {
            "size" | "sort" => 0,
            "reverse" if array => 0,
            "slice" if array => 2,
            "contains" | "index_of" if array => {
                return Err(Diag::new(
                    span,
                    format!(
                        "`{m}` compares `int`, `float`, `bool` and `str`; {} would need its own \
                         comparison",
                        self.tyname(item)
                    ),
                ))
            }
            _ if array => {
                return Err(Diag::new(
                    span,
                    format!(
                        "{} has no method `{m}`; it has `size`, `sort`, `reverse` and `slice`, \
                         and a fixed length: a FlatList or a List can change it",
                        self.tyname(o.ty)
                    ),
                ))
            }
            "pop" | "clear" => 0,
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
            let n = match takes {
                0 => "no arguments",
                1 => "one argument",
                _ => "a start and an end",
            };
            return Err(Diag::new(span, format!("`{m}` takes {n}")));
        }
        Ok(match m {
            "size" => self.rt_value("rt_flat_len", vec![o.val()], Ty::Int),
            "pop" => self.rt_value("rt_flat_pop", vec![o.val()], item),
            "clear" => self.rt_void("rt_flat_clear", vec![o.val()]),
            "push" => {
                let v = self.new_item(o.val(), &args.pos[0], item, "push(")?;
                self.rt_void("rt_flat_push", vec![o.val(), v])
            }
            "sort" => {
                self.check_sort(item, span)?;
                self.rt_void("rt_flat_sort", vec![o.val()])
            }
            "reverse" => self.rt_void("rt_flat_reverse", vec![o.val()]),
            "slice" => {
                self.can_copy_items(o, span)?;
                let from = self.arg_of(&args.pos[0], Ty::Int)?;
                let to = self.arg_of(&args.pos[1], Ty::Int)?;
                self.rt_value("rt_flat_slice", vec![o.val(), from, to], o.ty)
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
