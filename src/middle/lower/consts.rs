//! Module-level constants: checking them, computing them, and handing their
//! values to the lowering. docs/reference.md §4.4.
//!
//! A constant's initialiser is evaluated HERE, by the compiler, never by the
//! program. That is what makes a constant free to use: a collection is laid
//! out as static data in the emitted C (src/back/emit_c/, `emit_statics`), a
//! scalar is folded into every use, and nothing runs before the program's
//! first statement -- so there is no initialisation order to get wrong,
//! across modules or within one, and no cost at run time.
//!
//! The evaluator is deliberately small. A constant expression is a literal,
//! another constant, an operator applied to those, or a collection literal
//! of those. No calls: a call would need the whole language at compile time,
//! which is a second implementation of it that could disagree with the
//! first. Arithmetic follows the run-time rules exactly -- an int overflow
//! or a division by zero, which would trap at run time, is refused here.

use super::{Lowerer, Val, BUILTIN_FNS};
use crate::front::ast::*;
use crate::front::diag::{Diag, Span};
use crate::middle::ir::{Inst, IrTy, Rt, StaticObj, StaticSlot};

/// The most slots one constant collection may have. It is written out in the
/// emitted C, so this bounds the C file and the compile time rather than
/// anything at run time: `[0; 1000000000]` is eight gigabytes of source.
/// Big enough for any table written by hand or generated into a file.
const MAX_SLOTS: i64 = 1 << 20;

/// The most bytes one computed `str` constant may have, for the same reason
/// and at the same size: a `bytes` constant is at most `MAX_SLOTS` bytes, and
/// a `str` is a byte sequence written out in the C the same way, so the two
/// get one limit. Only `+` can make a constant longer than the source that
/// spells it -- doubling from a one-byte string reaches a gigabyte in thirty
/// steps -- so that is where it is checked, before the result is allocated.
/// A literal is as long as its source already is, and is not limited here.
const MAX_STR_BYTES: usize = MAX_SLOTS as usize;

/// A constant's value, computed. A collection is already a static object --
/// `Obj` is its index in `Lowerer::static_objs` -- so two constants naming one
/// table share it, and a table inside a table is the same object as the
/// constant it came from.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum CVal {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Obj(u32),
}

/// One declared constant, and its value once computed.
#[derive(Debug, Clone)]
pub(super) struct ConstInfo {
    pub decl: ConstDecl,
    pub val: Option<CVal>,
}

/// The hash the runtime's map uses for a key -- runtime/rt.c, `hash_int` and
/// `hash_key`. A constant map is laid out by the compiler, so each key has to
/// sit where the runtime's probe will look for it; this is the one place the
/// compiler and the runtime must agree bit for bit, and rt.c says so beside
/// its copy.
fn map_hash(key: &CVal) -> u64 {
    match key {
        // splitmix64's finaliser.
        CVal::Int(x) => {
            let mut z = (*x as u64).wrapping_add(0x9e37_79b9_7f4a_7c15);
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        // FNV-1a over the bytes.
        CVal::Str(s) => {
            let mut h: u64 = 1_469_598_103_934_665_603;
            for b in s.bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(1_099_511_628_211);
            }
            h
        }
        _ => unreachable!("a map key is an int or a str; the type check said so"),
    }
}

impl Lowerer {
    /// Collect every module constant, refuse the names it may not take, and
    /// compute every value -- used or not, so a constant that is wrong is an
    /// error whether or not anything reads it yet.
    pub(super) fn register_consts(&mut self, p: &Program) -> Result<(), Diag> {
        for c in &p.consts {
            let bare = crate::front::ast::bare(&c.name).to_string();
            let here = |msg: String| Diag::new(c.span, msg).in_module(&c.module);
            self.check_not_import(&c.module, &bare, c.span)
                .map_err(|d| d.in_module(&c.module))?;
            if self.consts.contains_key(&c.name) {
                return Err(here(format!("`{bare}` is already defined")));
            }
            // One namespace for every name a module declares, as for
            // functions and types: `LIMIT` the constant and `LIMIT()` the
            // function would make a bare `LIMIT` mean two things.
            if self.sigs.contains_key(&c.name) || BUILTIN_FNS.contains(&bare.as_str()) {
                return Err(here(format!("`{bare}` is already a function")));
            }
            if self.typedefs.iter().any(|d| d.name == c.name) {
                return Err(here(format!("`{bare}` is already a type")));
            }
            self.consts.insert(
                c.name.clone(),
                ConstInfo {
                    decl: c.clone(),
                    val: None,
                },
            );
            self.const_order.push(c.name.clone());
        }
        for key in self.const_order.clone() {
            let span = self.consts[&key].decl.span;
            self.const_value_of(&key, span)?;
        }
        Ok(())
    }

    /// The key of the constant a bare name means in the module being
    /// lowered, if it names one.
    pub(super) fn resolve_const(&self, name: &str) -> Option<String> {
        let key = if self.cur_module.is_empty() {
            name.to_string()
        } else {
            format!("{}#{name}", self.cur_module)
        };
        self.consts.contains_key(&key).then_some(key)
    }

    /// `lib.NAME`, if `lib` is a module and not a local: the constant's key,
    /// once its privacy has been checked. `Ok(None)` when this is not a
    /// module qualifier at all and the caller should carry on as before.
    pub(super) fn qualified_const(
        &self,
        obj: &Expr,
        name: &str,
        span: Span,
    ) -> Result<Option<String>, Diag> {
        let Expr::Var(m, _) = obj else {
            return Ok(None);
        };
        if !self.module_in_scope(m) || self.lookup(m).is_some() {
            return Ok(None);
        }
        let key = format!("{m}#{name}");
        let Some(info) = self.consts.get(&key) else {
            return Err(Diag::new(span, format!("`{m}` has no constant `{name}`")));
        };
        if !info.decl.is_pub && info.decl.module != self.cur_module {
            return Err(Diag::new(
                span,
                format!("`{name}` is private to `{m}`; mark it `pub` to export it"),
            ));
        }
        Ok(Some(key))
    }

    /// A bare name that is some OTHER module's constant: say where it lives
    /// rather than calling it unknown, the way a bare call does.
    pub(super) fn foreign_const_hint(&self, name: &str, span: Span) -> Option<Diag> {
        let suffix = format!("#{name}");
        let mut keys: Vec<&String> = self
            .consts
            .keys()
            .filter(|k| k.ends_with(&suffix))
            .collect();
        keys.sort();
        let info = &self.consts[*keys.first()?];
        let owner = &info.decl.module;
        if *owner == self.cur_module {
            return None;
        }
        Some(Diag::new(
            span,
            if info.decl.is_pub {
                format!("`{name}` is declared in `{owner}`; write `{owner}.{name}`")
            } else {
                format!("`{name}` is private to `{owner}`")
            },
        ))
    }

    /// A use of a constant in lowered code: the folded value for a scalar,
    /// the literal for a `str`, the static object for a collection. Borrowed
    /// and never owned, like a string literal -- it is immortal.
    pub(super) fn lower_const_use(&mut self, key: &str) -> Val {
        let info = &self.consts[key];
        let ty = info.decl.ty;
        let val = info.val.clone().expect("every constant is computed first");
        let v = match val {
            CVal::Int(n) => {
                let v = self.new_val(IrTy::I64);
                self.push(Inst::IConst { dst: v, val: n });
                v
            }
            CVal::Float(x) => {
                let v = self.new_val(IrTy::F64);
                self.push(Inst::FConst { dst: v, val: x });
                v
            }
            CVal::Bool(b) => {
                let v = self.new_val(IrTy::I1);
                self.push(Inst::BConst { dst: v, val: b });
                v
            }
            CVal::Str(s) => {
                let idx = self.intern_str(&s);
                let v = self.new_val(IrTy::Ref(Rt::Str));
                self.push(Inst::SConst { dst: v, idx });
                v
            }
            CVal::Obj(idx) => {
                let v = self.new_val(self.irty(ty));
                self.push(Inst::KConst { dst: v, idx });
                v
            }
        };
        Val::new(v, ty, false)
    }

    /// If `e` reaches its object through a constant -- a module constant, or
    /// a local declared `const` -- the name as written, for the diagnostic.
    ///
    /// Followed through fields and indexes, because `T[0][1] = 5` changes
    /// the constant `T` as surely as `T[0] = 5` does.
    pub(super) fn const_root(&self, e: &Expr) -> Option<String> {
        match e {
            Expr::Var(n, _) => {
                if let Some((_, _, is_const)) = self.binding(n) {
                    return is_const.then(|| n.clone());
                }
                if self.recv_field(n).is_some() {
                    return None;
                }
                self.resolve_const(n).map(|_| n.clone())
            }
            Expr::Field(o, f, span) => {
                if let Ok(Some(_)) = self.qualified_const(o, f, *span) {
                    if let Expr::Var(m, _) = &**o {
                        return Some(format!("{m}.{f}"));
                    }
                }
                self.const_root(o)
            }
            Expr::Index(o, _, _) => self.const_root(o),
            _ => None,
        }
    }

    /// Refuse a change made through a constant, when the compiler can see
    /// it. The runtime traps on the ones it cannot (runtime/rt.c,
    /// `rt_check_mutable`).
    pub(super) fn refuse_const_write(&self, target: &Expr, span: Span) -> Result<(), Diag> {
        if let Some(n) = self.const_root(target) {
            return Err(Diag::new(
                span,
                format!("`{n}` is const and cannot be changed; clone({n}) is a copy that can"),
            ));
        }
        match self.const_type_in(target) {
            Some(tid) => Err(self.const_type_write(tid, span)),
            None => Ok(()),
        }
    }

    /// The first `const type` on a chain of fields and indexes, from its
    /// root to `e` itself: a change to `e` changes an instance of it, which
    /// never changes. `this` and a bare field name inside a method of a
    /// `const type` are in its instance.
    fn const_type_in(&self, e: &Expr) -> Option<u32> {
        let own = |t: Option<Ty>| {
            let tid = self.tdef_of(t?)?;
            self.tid_is_const(tid).then_some(tid)
        };
        match e {
            Expr::This(_) => self.const_recv(),
            Expr::Var(n, _) if self.binding(n).is_none() && self.recv_field(n).is_some() => {
                self.const_recv().or_else(|| own(self.static_ty(e, true)))
            }
            Expr::Field(o, _, _) | Expr::Index(o, _, _) => self
                .const_type_in(o)
                .or_else(|| own(self.static_ty(e, true))),
            _ => own(self.static_ty(e, true)),
        }
    }

    /// Whether the type `tid` was declared `const type`.
    pub(super) fn tid_is_const(&self, tid: u32) -> bool {
        self.type_const.get(tid as usize).copied().unwrap_or(false)
    }

    /// The receiver's type, inside an instance method of a `const type`:
    /// `this` is frozen there, since every instance is.
    pub(super) fn const_recv(&self) -> Option<u32> {
        let (tid, _) = self.recv?;
        self.tid_is_const(tid).then_some(tid)
    }

    /// The diagnostic for a change to an instance of a `const type`.
    pub(super) fn const_type_write(&self, tid: u32, span: Span) -> Diag {
        Diag::new(
            span,
            format!(
                "`{}` is a `const type`: no instance of it changes after its \
                 construction, at any depth; build a new one with the change",
                self.show_name(&self.typedefs[tid as usize].name)
            ),
        )
    }

    /// Whether `e` is known, from what is written, to evaluate to an object
    /// frozen for at least as long as the call it is an argument of: a
    /// local or parameter that is `const` (`frozen_name`: a `const`
    /// declaration, a `const` block that is active here, a `const`
    /// parameter), a module constant, or a chain of fields and elements out
    /// of any of them (`frozen_place`, `immortal_place`). What a `const`
    /// parameter's argument must be (§4.2).
    ///
    /// Nothing else is: a call's result, a construction or a literal is
    /// fresh and mutable, and a value read through `this` or out of a local
    /// that is not `const` may be changed by anyone holding it. The check is
    /// syntactic, so a value frozen at run time by other means -- an element
    /// of a constant reached through a `for` loop's variable, say -- is
    /// refused too, and the caller writes the frozen name instead.
    pub(super) fn frozen_arg(&self, e: &Expr) -> bool {
        match e {
            Expr::Var(name, _) => {
                if self.binding(name).is_some() {
                    return self.frozen_name(name).is_some();
                }
                self.is_module_const(e)
            }
            Expr::Field(..) | Expr::Index(..) => self.immortal_place(e) || self.frozen_place(e),
            _ => false,
        }
    }

    /// Refuse an argument to a `const` parameter that is not known to be
    /// frozen (`frozen_arg`). The check is the whole of a `const`
    /// parameter's cost: nothing is frozen, copied or tested at run time,
    /// and the callee trusts every chain out of the parameter
    /// (docs/const-decision.md, "The third decision"). A scalar, a `str` and
    /// a value enum are copies or immutable already, so any argument does.
    ///
    /// `got` is the argument's type, once lowered: a value of a `const
    /// type` is frozen for good, wherever it came from -- a call's result
    /// included -- and so is anything reached through one.
    pub(super) fn refuse_unfrozen_arg(&self, a: &Expr, p: &Param, got: Ty) -> Result<(), Diag> {
        if !p.is_const
            || !self.const_snapshots(p.ty)
            || self.frozen_arg(a)
            || self.is_const_type(got)
            || self.const_type_in(a).is_some()
        {
            return Ok(());
        }
        // At the top level of the entry file `const` declares a module
        // constant, so neither a block nor a `const` local can be opened
        // there (§4.5).
        let top = self.in_entry && self.scopes.len() == 1;
        let fix = match Self::root_local(a) {
            Some(n) if top && self.binding(n).is_some() => format!(
                "`const` at the top level declares a module constant, so do this in a \
                 function, as `const {n} {{ .. }}` around the call"
            ),
            Some(n) if self.binding(n).is_some() => {
                format!("freeze it for the call: `const {n} {{ .. }}` around it")
            }
            _ => "bind it to a `const` local first, or name a local holding it in a \
                  `const` block around the call"
                .to_string(),
        };
        Err(Diag::new(
            a.span(),
            format!(
                "`{}` is a `const` parameter, so its argument must already be frozen -- \
                 a `const` local, a module constant, a name in an active `const` block \
                 or a `const` parameter, or a field or element of one; {fix}",
                p.name
            ),
        ))
    }

    /// `refuse_unfrozen_arg` for a function started by `spawn`, whose frame
    /// outlives the statement: the argument must be frozen for good, so a
    /// `const` block or a caller's `const` parameter -- frozen only until a
    /// block ends, which the new thread may outlast -- will not do. A module
    /// constant is immortal; a `const` local holds a snapshot, frozen for
    /// good, and `spawn` moves it.
    pub(super) fn refuse_unfrozen_spawn_arg(
        &self,
        a: &Expr,
        p: &Param,
        got: Ty,
    ) -> Result<(), Diag> {
        // A default is checked where it is lowered, in the declaring module,
        // and only a constant passes there (`lower_slot`).
        let is_default = p.default.as_ref().is_some_and(|d| std::ptr::eq(d, a));
        if !p.is_const
            || is_default
            || !self.const_snapshots(p.ty)
            || self.immortal_place(a)
            || self.is_const_type(got)
            || self.const_type_in(a).is_some()
        {
            return Ok(());
        }
        if let Expr::Var(n, _) = a {
            if let Some((_, val, true)) = self.binding(n) {
                if self.snapshots.contains(&val) {
                    return Ok(());
                }
            }
        }
        Err(Diag::new(
            a.span(),
            format!(
                "`{}` is a `const` parameter of a spawned function, so its argument must \
                 be frozen for good -- a module constant, a `const` local or a value of \
                 a `const type`; a `const` \
                 block, or a `const` parameter that may come from one, ends while the \
                 new thread can still be running",
                p.name
            ),
        ))
    }

    /// Whether `t` is a `const type`, every instance of which is frozen,
    /// deeply, from its construction (`lower_new`).
    pub(super) fn is_const_type(&self, t: Ty) -> bool {
        self.tdef_of(t).is_some_and(|tid| self.tid_is_const(tid))
    }

    /// Refuse a `const type` that can hold a resource: a constant holds no
    /// I/O (docs/const-decision.md, "Constants hold no I/O"). Where a field
    /// is an interface the type cannot show it, and `rt_snapshot` traps at
    /// the construction instead. A `const type` may not have a destructor
    /// of its own for the same reason.
    pub(super) fn check_const_types(&mut self, p: &Program) -> Result<(), Diag> {
        for t in p.types.iter().filter(|t| t.is_const) {
            let Some(tid) = self.typedefs.iter().position(|d| d.name == t.name) else {
                continue;
            };
            let tid = tid as u32;
            let mut seen = vec![false; self.typedefs.len()];
            seen[tid as usize] = true;
            let owner = if self.has_destructor(tid) {
                Some(tid)
            } else {
                self.field_surface[tid as usize]
                    .iter()
                    .find_map(|f| self.resource_walk(*f, &mut seen))
            };
            let Some(owner) = owner else { continue };
            // Named as the declaring module writes them.
            let saved = std::mem::replace(&mut self.cur_module, t.module.clone());
            let shown = self.show_name(&t.name);
            let why = if owner == tid {
                "it has a destructor, so it owns a resource".to_string()
            } else {
                format!(
                    "it can hold `{}`, which owns a resource (it has a destructor)",
                    self.show_name(&self.typedefs[owner as usize].name)
                )
            };
            self.cur_module = saved;
            return Err(Diag::new(
                t.span,
                format!(
                    "`{shown}` is a `const type`, and {why}; a constant holds no I/O, so \
                     declare it without `const`"
                ),
            )
            .in_module(&t.module));
        }
        Ok(())
    }

    /// The local, parameter or constant a chain of fields and indexes
    /// starts at, as written.
    fn root_local(e: &Expr) -> Option<&str> {
        match e {
            Expr::Var(n, _) => Some(n),
            Expr::Field(o, _, _) | Expr::Index(o, _, _) => Self::root_local(o),
            _ => None,
        }
    }

    /// Whether method `m` changes a built-in collection of type `t` -- the
    /// calls `refuse_const_write` applies to. A user type's methods are not
    /// here: whether one changes its receiver is not written in its
    /// signature, so the compiler cannot say.
    pub(super) fn is_mutating_method(&self, t: Ty, m: &str) -> bool {
        if self.underlying(t) == Ty::Bytes {
            return matches!(
                m,
                "push" | "pop" | "clear" | "truncate" | "drop_front" | "extend" | "extend_str"
            );
        }
        if self.seq_elem(t).is_some() {
            if self.is_list(t) {
                return matches!(
                    m,
                    "push" | "pop" | "insert" | "remove_at" | "clear" | "reverse" | "sort"
                );
            }
            return matches!(m, "reverse" | "sort");
        }
        if self.map_kv(t).is_some() {
            return matches!(m, "set" | "remove" | "clear");
        }
        false
    }

    /// Whether `e` denotes a module constant, whose value is immortal and so
    /// may cross a thread boundary without being moved.
    pub(super) fn is_module_const(&self, e: &Expr) -> bool {
        match e {
            Expr::Var(n, _) => {
                self.binding(n).is_none()
                    && self.recv_field(n).is_none()
                    && self.resolve_const(n).is_some()
            }
            Expr::Field(o, f, span) => matches!(self.qualified_const(o, f, *span), Ok(Some(_))),
            _ => false,
        }
    }

    /// Trap at run time if `obj` is frozen -- emitted before a store into an
    /// object that already exists. `rt_check_mutable` is a static inline in
    /// rt.h, so this is a load and a branch, not a call.
    pub(super) fn check_mutable(&mut self, obj: crate::middle::ir::Value) {
        self.push(Inst::Call {
            dst: None,
            func: "rt_check_mutable".to_string(),
            args: vec![obj],
        });
    }

    /// Whether binding a `const` local of type `ty` takes a snapshot
    /// (docs/const-decision.md). A scalar and a `str` are immutable already;
    /// every other reference is handed to `rt_snapshot`, which freezes it in
    /// place when nothing else holds it and freezes a deep copy when
    /// something does. Nothing is refused: `const T a = b;` always compiles,
    /// and costs a copy exactly when `b` is shared.
    ///
    /// A **value enum** is in the same position as a `str` and for a stronger
    /// reason: the binding is already a copy nothing else can reach, its
    /// payloads are scalars so nothing under it is mutable either, and an
    /// enum's payload cannot be assigned in any case -- you build another
    /// enum. So there is nothing for `rt_snapshot` to freeze and nothing it
    /// could find to trap on, and the freeze is skipped rather than demoting
    /// the type. See docs/value-enums.md §4.
    pub(super) fn const_snapshots(&self, ty: Ty) -> bool {
        self.is_managed(ty) && self.underlying(ty) != Ty::Str
    }

    /// Refuse a `const` local of a type whose values can own a resource.
    ///
    /// A resource is what a destructor releases, and a value that owns one
    /// can be neither copied nor frozen (docs/destructors-decision.md): a
    /// snapshot's copy would release the resource a second time, under the
    /// original, and a frozen one would be half usable and its destructor
    /// would still change it. So a `const` may not hold one at all, even a
    /// fresh one that would be frozen in place rather than copied -- one
    /// rule, not one that depends on whether the value happens to be shared
    /// at that line. Refused here wherever the type says so; through an
    /// interface the compiler cannot see, and `rt_snapshot` traps instead.
    pub(super) fn refuse_const_resource(&self, ty: Ty, span: Span) -> Result<(), Diag> {
        let Some(owner) = self.resource_in(ty) else {
            return Ok(());
        };
        let top = self.tyname(ty);
        let owner = self.show_name(&self.typedefs[owner as usize].name);
        let why = if owner == top {
            "it owns a resource (it has a destructor)".to_string()
        } else {
            format!("it can hold `{owner}`, which owns a resource (it has a destructor)")
        };
        Err(Diag::new(
            span,
            format!(
                "`const` cannot hold `{top}`: {why}; a constant can neither freeze a \
                 resource nor copy one, so bind it without `const`"
            ),
        ))
    }

    /// Whether the type declares a destructor. Asked of the signatures
    /// rather than `TypeDef::destructor`, which is only filled in after
    /// every body is lowered, beside the vtables.
    pub(super) fn has_destructor(&self, tid: u32) -> bool {
        let name = &self.typedefs[tid as usize].name;
        self.sigs
            .contains_key(&format!("{name}.{}", super::DESTRUCTOR))
    }

    /// The first type with a destructor that a value of type `ty` can
    /// reach through its fields, variant payloads and elements -- a type
    /// "owns a resource" if it has a destructor or can hold one that does.
    /// An interface answers no: what implements it is not known here, which
    /// is why the runtime checks too. So does a channel: its header reads as
    /// immortal, so a snapshot never walks into it.
    pub(super) fn resource_in(&self, ty: Ty) -> Option<u32> {
        let mut seen = vec![false; self.typedefs.len()];
        self.resource_walk(ty, &mut seen)
    }

    fn resource_walk(&self, ty: Ty, seen: &mut [bool]) -> Option<u32> {
        let tid = self.tdef_of(self.underlying(ty))?;
        // Types are recursive (a list node holds a node), so each is looked
        // at once.
        if std::mem::replace(&mut seen[tid as usize], true) {
            return None;
        }
        let td = &self.typedefs[tid as usize];
        if td.is_interface || td.name.starts_with("Chan$") {
            return None;
        }
        if self.has_destructor(tid) || td.is_arena() {
            return Some(tid);
        }
        // A builtin collection's element (key, value) types are its
        // "fields" here; a struct's fields include an embedded value.
        let fields = self.field_surface[tid as usize].iter();
        let payloads = self.variant_surface[tid as usize].iter().flatten();
        fields
            .chain(payloads)
            .find_map(|t| self.resource_walk(*t, seen))
    }

    fn intern_str(&mut self, s: &str) -> u32 {
        match self.strings.iter().position(|x| x == s) {
            Some(i) => i as u32,
            None => {
                self.strings.push(s.to_string());
                (self.strings.len() - 1) as u32
            }
        }
    }

    // ---- evaluation -------------------------------------------------------

    /// The value of the constant `key`, computing it the first time. `span`
    /// is the use that asked, which is where a cycle is reported.
    fn const_value_of(&mut self, key: &str, span: Span) -> Result<CVal, Diag> {
        if let Some(v) = &self.consts[key].val {
            return Ok(v.clone());
        }
        // A cycle is refused with the whole chain, head repeated to close
        // the loop -- the same shape as an import cycle, and for the same
        // reason: the shortest description of a cycle is all of it.
        if let Some(at) = self.const_stack.iter().position(|k| k == key) {
            let mut chain = String::new();
            for k in &self.const_stack[at..] {
                chain.push_str(&self.const_name(k));
                chain.push_str("\n    uses ");
            }
            chain.push_str(&self.const_name(key));
            return Err(Diag::new(span, format!("constant cycle: {chain}")));
        }
        let decl = self.consts[key].decl.clone();
        self.const_stack.push(key.to_string());
        // Names in the initialiser mean what they mean in the declaring
        // module, whichever module's use got here first.
        let saved = std::mem::replace(&mut self.cur_module, decl.module.clone());
        let r = self
            .check_const_ty(decl.ty, decl.span)
            .and_then(|_| self.eval_as(&decl.init, decl.ty));
        self.cur_module = saved;
        self.const_stack.pop();
        let v = r.map_err(|d| d.in_module(&decl.module))?;
        self.consts.get_mut(key).expect("registered").val = Some(v.clone());
        Ok(v)
    }

    /// A constant's name as a reader of the current module writes it.
    fn const_name(&self, key: &str) -> String {
        match key.split_once('#') {
            Some((m, n)) if m == self.cur_module => n.to_string(),
            Some((m, n)) => format!("{m}.{n}"),
            None => key.to_string(),
        }
    }

    /// What a module constant may be: a value the compiler can compute and
    /// the emitted C can hold as static data.
    ///
    /// Every built-in collection, `List` and `bytes` included, because a
    /// `const` means the same thing wherever it is written: a `const
    /// List<int>` local is legal and frozen, so one at module level is too.
    /// A user struct too, whose fields are all of these (`check_const_struct`),
    /// laid out as a static instance (docs/const-decision.md, "The third
    /// decision"). Not an enum yet: an enum constant raises what an immortal
    /// payload means for `match`, which moves a payload out of an enum it
    /// holds the only reference to.
    fn check_const_ty(&self, t: Ty, span: Span) -> Result<(), Diag> {
        let mut seen = vec![false; self.typedefs.len()];
        self.check_const_ty_in(t, span, &mut seen)
    }

    /// `check_const_ty`, with the structs already being checked in `seen`:
    /// a type may reach itself (`type Node { List<Node> next; }`), and a
    /// constant of it is still a finite tree, written out by hand.
    fn check_const_ty_in(&self, t: Ty, span: Span, seen: &mut [bool]) -> Result<(), Diag> {
        if let Some(tid) = self.const_struct(t) {
            if std::mem::replace(&mut seen[tid as usize], true) {
                return Ok(());
            }
            return self.check_const_struct(tid, span, seen);
        }
        match t {
            Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Bytes => return Ok(()),
            Ty::User(_) if self.base_of(t).is_none() => {
                if let Some(e) = self.seq_elem(t) {
                    return self.check_const_ty_in(e, span, seen);
                }
                if let Some((k, v)) = self.map_kv(t) {
                    if k != Ty::Int && k != Ty::Str {
                        // A user type CAN be a map key at run time -- it
                        // declares `hash` and `eq` and the runtime calls
                        // them. A constant map is the one place it cannot:
                        // the table is static data, so the compiler has to
                        // place every key itself (`map_hash` above, kept bit
                        // for bit in step with runtime/rt.c), and the
                        // program's own `hash` does not exist until the
                        // program runs. Well bounded and additive to relax
                        // if constant evaluation ever grows up.
                        let has_hash = self
                            .tdef_of(self.underlying(k))
                            .is_some_and(|tid| self.reserved_method(tid, "hash").is_some());
                        let why = if has_hash {
                            format!(
                                "`{}` hashes itself, with its own `hash` method, and that \
                                 method does not exist until the program runs",
                                self.tyname(k)
                            )
                        } else {
                            format!("`{}` is neither", self.tyname(k))
                        };
                        return Err(Diag::new(
                            span,
                            format!(
                                "a module constant's map is laid out as static data, so \
                                 the compiler hashes every key itself, and it can only \
                                 hash an `int` or a `str`; {why}. Build the `{}` at run \
                                 time instead -- a `const` LOCAL of that type is fine, \
                                 because its table is copied rather than laid out.",
                                self.tyname(t)
                            ),
                        ));
                    }
                    return self.check_const_ty_in(v, span, seen);
                }
            }
            _ => {}
        }
        Err(Diag::new(
            span,
            format!(
                "a constant must be an int, float, bool, str or bytes, an Array, List \
                 or Map of those, or a type whose fields are; `{}` is not",
                self.tyname(t)
            ),
        ))
    }

    /// The struct `t` names, if it is one a constant could be: a type with
    /// fields and an object, not a collection, enum, interface, channel or
    /// distinct type.
    fn const_struct(&self, t: Ty) -> Option<u32> {
        if self.base_of(t).is_some() || self.seq_elem(t).is_some() || self.map_kv(t).is_some() {
            return None;
        }
        let tid = self.tdef_of(t)?;
        let td = &self.typedefs[tid as usize];
        (!td.is_enum && !td.has_no_object() && !td.name.starts_with("Chan$")).then_some(tid)
    }

    /// A struct a module constant can hold: no destructor -- a constant
    /// holds no I/O (docs/const-decision.md, "Constants hold no I/O"), and
    /// an immortal is never dropped, so its destructor would never run --
    /// and every field of a type a constant can be.
    fn check_const_struct(&self, tid: u32, span: Span, seen: &mut [bool]) -> Result<(), Diag> {
        let shown = self.show_name(&self.typedefs[tid as usize].name);
        if self.has_destructor(tid) {
            return Err(Diag::new(
                span,
                format!(
                    "a constant cannot hold `{shown}`: it owns a resource (it has a \
                     destructor), and a constant holds no I/O"
                ),
            ));
        }
        for f in &self.field_params[tid as usize] {
            self.check_const_ty_in(f.ty, span, seen).map_err(|d| {
                // Name the field: the type at fault may be far from the one
                // the constant was declared with.
                Diag::new(
                    span,
                    format!(
                        "{}; it is the type of field `{}` of `{shown}`",
                        d.msg, f.name
                    ),
                )
            })?;
        }
        Ok(())
    }

    /// Evaluate `e` where a value of type `want` is expected. A collection
    /// literal takes its type from here, as it does everywhere (§3.9).
    fn eval_as(&mut self, e: &Expr, want: Ty) -> Result<CVal, Diag> {
        match e {
            Expr::SeqLit(items, span) => {
                let elem = self.seq_elem_of(want, *span)?;
                let mut slots = Vec::new();
                for it in items {
                    let v = self.eval_as(it, elem)?;
                    slots.push(self.static_slot(v));
                }
                Ok(self.add_seq(want, elem, slots, e.span())?)
            }
            Expr::RepeatLit(fill, count, span) => {
                let elem = self.seq_elem_of(want, *span)?;
                let n = match self.eval_any(count)? {
                    (CVal::Int(n), _) => n,
                    (_, t) => {
                        return Err(Diag::new(count.span(), self.mismatch(Ty::Int, t)));
                    }
                };
                if n < 0 {
                    return Err(Diag::new(count.span(), "array length cannot be negative"));
                }
                if n > MAX_SLOTS {
                    return Err(Diag::new(
                        count.span(),
                        format!(
                            "a constant collection may hold at most {MAX_SLOTS} elements: \
                             it is written out in full in the compiled program"
                        ),
                    ));
                }
                let v = self.eval_as(fill, elem)?;
                let s = self.static_slot(v);
                Ok(self.add_seq(want, elem, vec![s; n as usize], fill.span())?)
            }
            Expr::MapLit(items, span) => {
                let Some((kt, vt)) = self.map_kv(want) else {
                    return Err(Diag::new(
                        *span,
                        format!("a map literal cannot be {}", self.tyname(want)),
                    ));
                };
                let mut entries: Vec<(CVal, CVal)> = Vec::new();
                for (k, v) in items {
                    let kv = self.eval_as(k, kt)?;
                    // Refused rather than last-one-wins: in a table written
                    // by hand, a key written twice is a mistake, and nothing
                    // at run time would ever show it.
                    if entries.iter().any(|(x, _)| *x == kv) {
                        return Err(Diag::new(
                            k.span(),
                            "this key is already in the map; a constant map may not \
                             repeat one",
                        ));
                    }
                    let vv = self.eval_as(v, vt)?;
                    entries.push((kv, vv));
                }
                if entries.len() as i64 > MAX_SLOTS {
                    return Err(Diag::new(
                        *span,
                        format!("a constant collection may hold at most {MAX_SLOTS} elements"),
                    ));
                }
                if self.is_ordered_map(want) {
                    return Ok(self.add_ordered_map(kt, vt, entries));
                }
                Ok(self.add_map(kt, vt, entries))
            }
            Expr::New(ty, args, span) => self.eval_new(*ty, want, args, *span),
            // `lib.Point(1, 2)`: the parser cannot tell a construction from
            // a call into another module, so it is settled here as in
            // `lower_qualified`.
            Expr::MethodCall(o, name, args, span)
                if matches!(&**o, Expr::Var(m, _) if self.module_in_scope(m)
                    && self.lookup(m).is_none()
                    && self.ty_named(&format!("{m}#{name}")).is_some()) =>
            {
                let Expr::Var(m, _) = &**o else {
                    unreachable!("matched above")
                };
                let ty = self
                    .ty_named(&format!("{m}#{name}"))
                    .expect("matched above");
                self.eval_new(ty, want, args, *span)
            }
            _ => {
                let (v, t) = self.eval_any(e)?;
                if t != want {
                    return Err(Diag::new(e.span(), self.mismatch(want, t)));
                }
                Ok(v)
            }
        }
    }

    /// A construction in a constant expression, `Point(0, 0)`: every
    /// argument, and every default left out, is itself a constant
    /// expression, and the instance is laid out as static data like a
    /// collection (`StaticObj::Struct`). The checks a run-time construction
    /// makes are made here too -- the type, privacy, the arguments' binding
    /// -- and a default is evaluated in the module that declared it, with
    /// its names, as it is lowered there (`lower_slot`).
    fn eval_new(&mut self, ty: Ty, want: Ty, args: &Args, span: Span) -> Result<CVal, Diag> {
        let Some(tid) = self.const_struct(ty) else {
            return Err(Diag::new(
                span,
                format!(
                    "`{}` cannot be built in a constant: only a type with fields is",
                    self.tyname(ty)
                ),
            ));
        };
        if ty != want {
            return Err(Diag::new(span, self.mismatch(want, ty)));
        }
        if !self.type_visible(tid) {
            return Err(Diag::new(
                span,
                self.not_visible(tid, "it cannot be constructed from here"),
            ));
        }
        self.check_construct_privacy(tid, args, span)?;
        let name = self.typedefs[tid as usize].name.clone();
        let fields = self.field_params[tid as usize].clone();
        let module = self.type_module[tid as usize].clone();
        let given = self.bind_args(&name, &fields, args, span)?;
        let mut slots = Vec::with_capacity(fields.len());
        for (e, f) in given.iter().zip(fields.iter()) {
            let is_default = f.default.as_ref().is_some_and(|d| std::ptr::eq(d, *e));
            let v = if is_default {
                let saved = std::mem::replace(&mut self.cur_module, module.clone());
                let r = self.eval_as(e, f.ty);
                let elsewhere = saved != module;
                self.cur_module = saved;
                r.map_err(|d| if elsewhere { d.in_module(&module) } else { d })?
            } else {
                self.eval_as(e, f.ty)?
            };
            slots.push(self.static_slot(v));
        }
        self.static_objs.push(StaticObj::Struct { tid, slots });
        Ok(CVal::Obj((self.static_objs.len() - 1) as u32))
    }

    /// The element type a sequence literal is written in: an Array's or a
    /// List's element, or for `bytes` an int, since a byte is an int from 0
    /// to 255 (§3.10).
    fn seq_elem_of(&self, want: Ty, span: Span) -> Result<Ty, Diag> {
        if want == Ty::Bytes {
            return Ok(Ty::Int);
        }
        self.seq_elem(want).ok_or_else(|| {
            Diag::new(
                span,
                format!("a sequence literal cannot be {}", self.tyname(want)),
            )
        })
    }

    /// Evaluate an expression that has a type of its own.
    fn eval_any(&mut self, e: &Expr) -> Result<(CVal, Ty), Diag> {
        self.eval_in(e, true)
    }

    /// `eval_any`, where `live` says whether the value is actually used.
    ///
    /// It is not in the operand `&&` or `||` skips: at run time that operand
    /// never runs, so `false && 1 / 0 == 1` is false and traps nothing, and a
    /// constant follows the run-time rules (§4.5). A skipped operand is still
    /// TYPE-checked -- it is still code, and `false && 1 + "a"` is as wrong
    /// as a constant as it is in a function -- but what would only fail when
    /// it ran (a division by zero, an overflow, a shift out of range, an
    /// infinite float, an oversized string) is not a failure there. Such a
    /// value is replaced by a placeholder of its type, which nothing reads.
    fn eval_in(&mut self, e: &Expr, live: bool) -> Result<(CVal, Ty), Diag> {
        match e {
            Expr::Int(n, _) => Ok((CVal::Int(*n), Ty::Int)),
            Expr::Float(x, _) => Ok((CVal::Float(*x), Ty::Float)),
            Expr::Bool(b, _) => Ok((CVal::Bool(*b), Ty::Bool)),
            Expr::Str(s, _) => Ok((CVal::Str(s.clone()), Ty::Str)),
            Expr::Var(n, span) => {
                let Some(key) = self.resolve_const(n) else {
                    if let Some(d) = self.foreign_const_hint(n, *span) {
                        return Err(d);
                    }
                    return Err(Diag::new(
                        *span,
                        format!(
                            "`{n}` is not a constant; a constant's value is computed by \
                             the compiler, from literals, operators and other constants"
                        ),
                    ));
                };
                let v = self.const_value_of(&key, *span)?;
                Ok((v, self.consts[&key].decl.ty))
            }
            Expr::Field(o, f, span) => match self.qualified_const(o, f, *span)? {
                Some(key) => {
                    let v = self.const_value_of(&key, *span)?;
                    Ok((v, self.consts[&key].decl.ty))
                }
                None => Err(self.not_constant(e)),
            },
            Expr::Un(op, x, span) => {
                let (v, t) = self.eval_in(x, live)?;
                match (op, v) {
                    (UnOp::Neg, CVal::Int(n)) => match n.checked_neg() {
                        Some(r) => Ok((CVal::Int(r), t)),
                        None if !live => Ok((CVal::Int(0), t)),
                        None => Err(Diag::new(
                            *span,
                            "integer overflow in -: at run time this would trap, so as \
                             a constant it is refused",
                        )),
                    },
                    // A sign flip, exactly as the run-time `-x` is: zero
                    // included, so `-0.0` is negative zero.
                    (UnOp::Neg, CVal::Float(x)) => Ok((CVal::Float(-x), t)),
                    (UnOp::BitNot, CVal::Int(n)) => Ok((CVal::Int(!n), t)),
                    (UnOp::Not, CVal::Bool(b)) => Ok((CVal::Bool(!b), t)),
                    _ => {
                        let o = match op {
                            UnOp::Neg => "-",
                            UnOp::Not => "!",
                            UnOp::BitNot => "~",
                        };
                        Err(Diag::new(
                            *span,
                            format!("cannot apply `{o}` to a value of type {}", self.tyname(t)),
                        ))
                    }
                }
            }
            Expr::Bin(op, l, r, span) => {
                let (a, at) = self.eval_in(l, live)?;
                // The left operand decides: the right one is not run.
                let decided = matches!(
                    (op, &a),
                    (BinOp::And, CVal::Bool(false)) | (BinOp::Or, CVal::Bool(true))
                );
                let (b, bt) = self.eval_in(r, live && !decided)?;
                if at != bt {
                    return Err(Diag::new(
                        *span,
                        format!(
                            "cannot apply `{}` to {} and {}; convert one of them",
                            op.spelling(),
                            self.tyname(at),
                            self.tyname(bt)
                        ),
                    ));
                }
                self.eval_bin(*op, a, b, at, *span, live)
            }
            _ => Err(self.not_constant(e)),
        }
    }

    fn not_constant(&self, e: &Expr) -> Diag {
        Diag::new(
            e.span(),
            "not a constant expression: a constant's value is computed by the \
             compiler, so it may use literals, operators, constructions and other \
             constants, but not calls, fields or indexing",
        )
    }

    /// One binary operator on two computed values of one type, by the same
    /// rules the run time applies (docs/reference.md §6.1). `live` is
    /// `eval_in`'s: in an operand that never runs, what would trap gives a
    /// placeholder instead of an error.
    fn eval_bin(
        &self,
        op: BinOp,
        a: CVal,
        b: CVal,
        t: Ty,
        span: Span,
        live: bool,
    ) -> Result<(CVal, Ty), Diag> {
        use BinOp::*;
        let err = |msg: String| Err(Diag::new(span, msg));
        // A failure of the arithmetic itself, as opposed to of the types.
        let fault = |msg: String, placeholder: CVal, t: Ty| {
            if live {
                Err(Diag::new(span, msg))
            } else {
                Ok((placeholder, t))
            }
        };
        let bad = || {
            Err(Diag::new(
                span,
                format!(
                    "cannot apply `{}` to {} and {}",
                    op.spelling(),
                    self.tyname(t),
                    self.tyname(t)
                ),
            ))
        };
        match (a, b) {
            (CVal::Int(x), CVal::Int(y)) => {
                let v = match op {
                    Add => x.checked_add(y),
                    Sub => x.checked_sub(y),
                    Mul => x.checked_mul(y),
                    Div | Rem if y == 0 => {
                        let what = if op == Div { "division" } else { "remainder" };
                        return fault(format!("{what} by zero"), CVal::Int(0), Ty::Int);
                    }
                    Div => x.checked_div(y),
                    Rem => x.checked_rem(y),
                    BitAnd => Some(x & y),
                    BitOr => Some(x | y),
                    BitXor => Some(x ^ y),
                    // On the bit pattern, as rt_ishl and rt_ishr do: `<<`
                    // discards what it shifts out, `>>` copies the sign.
                    Shl | Shr if !(0..=63).contains(&y) => {
                        return fault(
                            format!("shift count out of range in {}", op.spelling()),
                            CVal::Int(0),
                            Ty::Int,
                        );
                    }
                    Shl => Some(((x as u64) << y) as i64),
                    Shr => Some(x >> y),
                    Eq => return Ok((CVal::Bool(x == y), Ty::Bool)),
                    Ne => return Ok((CVal::Bool(x != y), Ty::Bool)),
                    Lt => return Ok((CVal::Bool(x < y), Ty::Bool)),
                    Le => return Ok((CVal::Bool(x <= y), Ty::Bool)),
                    Gt => return Ok((CVal::Bool(x > y), Ty::Bool)),
                    Ge => return Ok((CVal::Bool(x >= y), Ty::Bool)),
                    And | Or => return bad(),
                };
                match v {
                    Some(v) => Ok((CVal::Int(v), Ty::Int)),
                    None => fault(
                        format!(
                            "integer overflow in {}: at run time this would trap, so as a \
                             constant it is refused",
                            op.spelling()
                        ),
                        CVal::Int(0),
                        Ty::Int,
                    ),
                }
            }
            (CVal::Float(x), CVal::Float(y)) => {
                let v = match op {
                    Add => x + y,
                    Sub => x - y,
                    Mul => x * y,
                    Div => x / y,
                    Rem => {
                        return err("`%` is integer remainder; it does not apply to float".into())
                    }
                    Eq => return Ok((CVal::Bool(x == y), Ty::Bool)),
                    Ne => return Ok((CVal::Bool(x != y), Ty::Bool)),
                    Lt => return Ok((CVal::Bool(x < y), Ty::Bool)),
                    Le => return Ok((CVal::Bool(x <= y), Ty::Bool)),
                    Gt => return Ok((CVal::Bool(x > y), Ty::Bool)),
                    Ge => return Ok((CVal::Bool(x >= y), Ty::Bool)),
                    _ => return bad(),
                };
                // The rule a float literal already follows (§1.5): a value
                // the source cannot write is refused rather than kept. At run
                // time the same arithmetic gives an infinity or a NaN, which
                // is IEEE's answer; in a constant it is always a mistake.
                if !v.is_finite() {
                    let what = if v.is_nan() { "nan" } else { "an infinity" };
                    return fault(
                        format!(
                            "this `{}` gives {what}; a float constant must be finite, as a \
                             float literal must",
                            op.spelling()
                        ),
                        CVal::Float(0.0),
                        Ty::Float,
                    );
                }
                Ok((CVal::Float(v), Ty::Float))
            }
            (CVal::Bool(x), CVal::Bool(y)) => match op {
                And => Ok((CVal::Bool(x && y), Ty::Bool)),
                Or => Ok((CVal::Bool(x || y), Ty::Bool)),
                Eq => Ok((CVal::Bool(x == y), Ty::Bool)),
                Ne => Ok((CVal::Bool(x != y), Ty::Bool)),
                _ => bad(),
            },
            (CVal::Str(x), CVal::Str(y)) => match op {
                Add if x.len() + y.len() > MAX_STR_BYTES => fault(
                    format!(
                        "this `+` gives a string of {} bytes; a constant string may hold at \
                         most {MAX_STR_BYTES} bytes: it is written out in full in the \
                         compiled program",
                        x.len() + y.len()
                    ),
                    CVal::Str(String::new()),
                    Ty::Str,
                ),
                Add => Ok((CVal::Str(x + &y), Ty::Str)),
                Eq => Ok((CVal::Bool(x == y), Ty::Bool)),
                Ne => Ok((CVal::Bool(x != y), Ty::Bool)),
                _ => bad(),
            },
            // A collection has no operators.
            _ => bad(),
        }
    }

    // ---- static objects ---------------------------------------------------

    fn static_slot(&mut self, v: CVal) -> StaticSlot {
        match v {
            CVal::Int(n) => StaticSlot::Word(n),
            // The bit pattern, which is what rt_f2i would have stored.
            CVal::Float(x) => StaticSlot::Word(x.to_bits() as i64),
            CVal::Bool(b) => StaticSlot::Word(b as i64),
            CVal::Str(s) => StaticSlot::Str(self.intern_str(&s)),
            CVal::Obj(i) => StaticSlot::Obj(i),
        }
    }

    /// An Array, a List or a bytes of these slots, whichever `want` is. A
    /// byte outside 0..255 is refused, as it is in any bytes literal.
    fn add_seq(
        &mut self,
        want: Ty,
        elem: Ty,
        slots: Vec<StaticSlot>,
        span: Span,
    ) -> Result<CVal, Diag> {
        let obj = if want == Ty::Bytes {
            let mut bs = Vec::new();
            for s in &slots {
                match s {
                    StaticSlot::Word(v) if (0..=255).contains(v) => bs.push(*v as u8),
                    StaticSlot::Word(v) => {
                        return Err(Diag::new(
                            span,
                            format!("{v} is not a byte; a bytes element is 0 to 255"),
                        ));
                    }
                    _ => unreachable!("a bytes literal's elements were checked as int"),
                }
            }
            StaticObj::Bytes(bs)
        } else if self.is_list(want) {
            StaticObj::List {
                elem: self.irty(elem),
                slots,
            }
        } else {
            StaticObj::Array {
                elem: self.irty(elem),
                slots,
            }
        };
        self.static_objs.push(obj);
        Ok(CVal::Obj((self.static_objs.len() - 1) as u32))
    }

    /// Lay a map out the way `rt_map_set` would have left it, but at a size
    /// chosen once: the smallest power of two from 8 that keeps the load
    /// under the runtime's 70%, so a probe for an absent key always meets an
    /// empty slot and stops. Keys go in in source order, with the runtime's
    /// hash and linear probe.
    fn add_map(&mut self, kt: Ty, vt: Ty, entries: Vec<(CVal, CVal)>) -> CVal {
        let len = entries.len();
        let mut cap = 0usize;
        if len > 0 {
            cap = 8;
            while (len + 1) * 10 >= cap * 7 {
                cap *= 2;
            }
        }
        let mut table: Vec<Option<(StaticSlot, StaticSlot)>> = vec![None; cap];
        for (k, v) in entries {
            let mut i = (map_hash(&k) & (cap as u64 - 1)) as usize;
            while table[i].is_some() {
                i = (i + 1) & (cap - 1);
            }
            let (ks, vs) = (self.static_slot(k), self.static_slot(v));
            table[i] = Some((ks, vs));
        }
        self.static_objs.push(StaticObj::Map {
            key_is_str: kt == Ty::Str,
            val: self.irty(vt),
            len,
            table,
        });
        CVal::Obj((self.static_objs.len() - 1) as u32)
    }

    /// Lay an OrderedMap out the way the runtime would have left it
    /// (runtime/rt.c, "OrderedMap"): the entries in source order with room
    /// for a power of two of them, from 8, and above 8 an index of twice as
    /// many words.
    fn add_ordered_map(&mut self, kt: Ty, vt: Ty, entries: Vec<(CVal, CVal)>) -> CVal {
        let cap = match entries.len() {
            0 => 0,
            n => n.next_power_of_two().max(8),
        };
        let mut index = vec![0u64; if cap > 8 { cap * 2 } else { 0 }];
        if !index.is_empty() {
            for (at, (k, _)) in entries.iter().enumerate() {
                let h = map_hash(k) & 0xffff_ffff;
                let mut i = h as usize & (index.len() - 1);
                while index[i] != 0 {
                    i = (i + 1) & (index.len() - 1);
                }
                index[i] = h << 32 | (at as u64 + 1);
            }
        }
        let entries = entries
            .into_iter()
            .map(|(k, v)| (self.static_slot(k), self.static_slot(v)))
            .collect();
        self.static_objs.push(StaticObj::OrderedMap {
            key_is_str: kt == Ty::Str,
            val: self.irty(vt),
            cap,
            entries,
            index,
        });
        CVal::Obj((self.static_objs.len() - 1) as u32)
    }
}
