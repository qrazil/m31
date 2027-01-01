//! `stack(f(x))`: what `f` returns is built in the frame of the caller
//! (docs/reference.md §7.7).
//!
//! The lowering gave the call a place in its frame, `rt_stack_room`, as the
//! last argument, and put `IN_ROOM` behind the name of what is called. Here
//! each such name gets its function: the one the program has, with one more
//! parameter, in which the construction that is returned says `Place::Room`.
//! Made once, and only when somebody asks for it. The same for a method called
//! through an interface, as one more dispatch slot.
//!
//! That works only if what the function returns is always new:
//!
//!   - every value it may return leads back to a construction in its body, or
//!     to a call of a function of which the same is true;
//!   - once one has been built, no way leads to another: there is one place for
//!     it. A way may still lead to `return None`, as behind a `?`. The caller
//!     then ends the object that is left in the place, which is too late where
//!     a destructor can tell.
//!
//! Who keeps the object besides is for src/middle/stack.rs to ask.
//!
//! An `Option` and every other enum that is a plain value is no object. What is
//! built in the frame then is the object it carries (`TypeDef::carried`).

use std::collections::{BTreeSet, HashMap, HashSet};

use super::ir::{
    stack_call, Func, Inst, IrTy, Module, ParamSource, Place, Rt, Slot, Source, Term, Value,
    IN_ROOM,
};
use super::keeps::gives_parts;
use super::loops::{inst_dsts, inst_uses_mut, successors, term_uses_mut};
use super::reach::Types;
use super::views::called;
use crate::front::diag::{Diag, Span};

/// Where an instruction is: the block and its place there.
type At = (usize, usize);

/// Why a function cannot build what it returns in its caller's frame.
struct Not {
    func: String,
    module: String,
    line: u32,
    why: String,
}

/// Give every function that is asked for by a name with `IN_ROOM` its body.
pub fn settle(m: &mut Module) -> Result<(), Diag> {
    let mut asked: Vec<(usize, At)> = Vec::new();
    for (fi, f) in m.funcs.iter().enumerate() {
        for (b, block) in f.blocks.iter().enumerate() {
            let here = block.insts.iter().enumerate();
            let here = here.filter(|(_, i)| wanted(i).is_some());
            asked.extend(here.map(|(i, _)| (fi, (b, i))));
        }
    }
    if asked.is_empty() {
        return Ok(());
    }
    let funcs = m.funcs.iter().enumerate();
    let index = funcs.map(|(i, f)| (f.name.clone(), i)).collect();
    let types = Types::of(m, false);
    let mut maker = Maker {
        m,
        index,
        types,
        slots: HashMap::new(),
    };
    for (fi, (b, i)) in asked {
        let mut inst = maker.m.funcs[fi].blocks[b].insts[i].clone();
        if let Err(not) = maker.callee(&mut inst) {
            let source = &maker.m.sources[fi];
            let name = wanted(&inst).expect("asked for");
            let site = (source.stack.iter()).find(|s| super::stack::builds(&inst, s.val));
            let moved = site.and_then(|s| s.moved);
            return Err(Diag::new(source.insts[b][i], not.say(name, source, moved))
                .in_module(&source.module.clone()));
        }
        maker.m.funcs[fi].blocks[b].insts[i] = inst;
    }
    Ok(())
}

/// The function or method that a call wants to build here, by the name the
/// program has for it.
fn wanted(i: &Inst) -> Option<&str> {
    match i {
        Inst::Call { func: name, .. } | Inst::CallIface { name, .. } => name.strip_suffix(IN_ROOM),
        _ => None,
    }
}

impl Not {
    fn say(&self, asked: &str, from: &Source, moved: Option<&str>) -> String {
        let of = if self.module == from.module || self.module.is_empty() {
            String::new()
        } else {
            format!(" of module `{}`", self.module)
        };
        let (who, asked) = (called(&self.func), called(asked));
        let through = if who == asked {
            String::new()
        } else {
            format!("`{asked}` gives back what `{who}` returns, and ")
        };
        let (why, line) = (&self.why, self.line);
        if let Some(into) = moved {
            return format!(
                "{through}what `{who}` returns cannot be built in {into}: {why} (line \
                 {line}{of}); put a copy in it with `clone(..)`"
            );
        }
        format!(
            "{through}`{who}` cannot build its result on the stack of the caller: {why} (line \
             {line}{of}); leave out `stack`, or build a copy with `stack(clone(..))`"
        )
    }
}

struct Maker<'a> {
    m: &'a mut Module,
    index: HashMap<String, usize>,
    types: Types,
    /// The dispatch slot that builds in the caller's place, by the plain one.
    slots: HashMap<u32, u32>,
}

/// What a function may return, as far back as it is known.
#[derive(Default)]
struct Sources {
    builds: BTreeSet<At>,
    /// It may return something without an object, like `None`.
    nothing: bool,
}

/// Where every value of a function comes from.
struct Defs {
    made: HashMap<Value, At>,
    /// What each parameter of a block may be.
    given: HashMap<Value, Vec<Value>>,
}

impl Defs {
    fn of(f: &Func) -> Defs {
        let mut made = HashMap::new();
        let mut given: HashMap<Value, Vec<Value>> = HashMap::new();
        for (b, block) in f.blocks.iter().enumerate() {
            for (i, inst) in block.insts.iter().enumerate() {
                made.extend(inst_dsts(inst).into_iter().map(|d| (d, (b, i))));
            }
            for (to, args) in super::stack::edges(&block.term) {
                for (p, a) in f.block(to).params.iter().zip(args) {
                    given.entry(*p).or_default().push(*a);
                }
            }
        }
        Defs { made, given }
    }
}

impl Maker<'_> {
    /// Make sure that what `i` calls is there, and call it.
    fn callee(&mut self, i: &mut Inst) -> Result<(), Not> {
        match i {
            Inst::Call { func, .. } => {
                let name = func.strip_suffix(IN_ROOM).expect("asked for").to_string();
                self.version(&name)
            }
            Inst::CallIface { slot, .. } => {
                // In the body of a version it may be the right one already.
                if !self.m.iface_slots[*slot as usize].name.ends_with(IN_ROOM) {
                    *slot = self.slot(*slot)?;
                }
                Ok(())
            }
            _ => unreachable!("not a call"),
        }
    }

    /// The slot behind which every method of `slot` builds in the caller's
    /// place.
    fn slot(&mut self, slot: u32) -> Result<u32, Not> {
        if let Some(s) = self.slots.get(&slot) {
            return Ok(*s);
        }
        let new = self.m.iface_slots.len();
        self.slots.insert(slot, new as u32);
        let Slot {
            name,
            mut params,
            ret,
        } = self.m.iface_slots[slot as usize].clone();
        params.push(self.place(ret.expect("it gives back an object")));
        self.m.iface_slots.push(Slot {
            name: format!("{name}{IN_ROOM}"),
            params,
            ret,
        });
        let mut said = self.m.slot_const[slot as usize].clone();
        said.push(false);
        self.m.slot_const.push(said);
        for t in 0..self.m.types.len() {
            let method = self.m.types[t].vtable.get(slot as usize).cloned();
            let Some(name) = method.flatten() else {
                continue;
            };
            self.version(&name)?;
            let table = &mut self.m.types[t].vtable;
            table.resize(new + 1, None);
            table[new] = Some(format!("{name}{IN_ROOM}"));
        }
        Ok(new as u32)
    }

    /// The type of the object that a function returning a `ret` builds.
    fn place(&self, ret: IrTy) -> IrTy {
        match ret {
            IrTy::Val(t) => self.m.types[t as usize]
                .carried()
                .expect("the lowering asked for it"),
            t => t,
        }
    }

    /// The function `name` with the place of its result as one more parameter.
    fn version(&mut self, name: &str) -> Result<(), Not> {
        let new = format!("{name}{IN_ROOM}");
        if self.index.contains_key(&new) {
            return Ok(());
        }
        let fi = self.index[name];
        let mut f = self.m.funcs[fi].clone();
        let source = self.m.sources[fi].clone();
        let object = self.place(f.ret.expect("it gives back an object"));
        let not = |span: Span, why: &str| Not {
            func: name.to_string(),
            module: source.module.clone(),
            line: span.line,
            why: why.to_string(),
        };

        // A `const type` is made constant where it is built.
        let mut frozen = Vec::new();
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            let Inst::Call {
                dst: Some(d),
                func,
                args,
            } = i
            else {
                continue;
            };
            if func == "rt_snapshot" && self.only_constant(f.ty_of(*d)) {
                frozen.push((*d, args[0]));
            }
        }

        // What each `return` may give back.
        let defs = Defs::of(&f);
        let mut returns: HashMap<usize, Sources> = HashMap::new();
        for (b, block) in f.blocks.iter().enumerate() {
            let Term::Ret { val: Some(v) } = &block.term else {
                continue;
            };
            let found = self.sources(&f, &defs, &frozen, *v, object);
            let found = found.map_err(|(at, why)| {
                not(at.map_or(source.terms[b], |(b, i)| source.insts[b][i]), why)
            })?;
            returns.insert(b, found);
        }
        let builds: BTreeSet<At> = returns
            .values()
            .flat_map(|s| s.builds.iter().copied())
            .collect();
        // What is built and not returned the caller ends with its block. That
        // is later than it would be, and a destructor would show it.
        let ends = self.types.released(object);
        let shows = ends
            .iter()
            .any(|t| self.m.types.get(t).is_some_and(|t| t.destructor.is_some()));
        for at in &builds {
            if let Some(span) = goes_on(&f, &source, &returns, &builds, *at, shows) {
                return Err(not(
                    span,
                    "once it has built one it may build or return another",
                ));
            }
        }
        let built: HashSet<Value> = builds
            .iter()
            .flat_map(|(b, i)| inst_dsts(&f.blocks[*b].insts[*i]))
            .collect();
        for (d, o) in frozen.into_iter().filter(|(_, o)| built.contains(o)) {
            let (b, i) = defs.made[&d];
            f.blocks[b].insts[i] = Inst::Call {
                dst: None,
                func: "rt_stack_freeze".to_string(),
                args: vec![o],
            };
            rename(&mut f, d, o);
        }

        let room = Value(f.types.len() as u32);
        f.types.push(object);
        if f.blocks[0].params == f.params {
            f.blocks[0].params.push(room);
        }
        f.params.push(room);
        f.name.clone_from(&new);
        let mut source_new = source.clone();
        source_new.params.push(ParamSource {
            name: String::new(),
            span: Span::new(0, 0),
            is_receiver: false,
            may_be_const: false,
        });
        // It is there before its callees are, which may call it.
        let at = self.m.funcs.len();
        self.index.insert(new, at);
        self.m.funcs.push(f.clone());
        self.m.sources.push(source_new);

        for (b, i) in &builds {
            let inst = &mut f.blocks[*b].insts[*i];
            match inst {
                Inst::Alloc { place, .. }
                | Inst::EnumPack { place, .. }
                | Inst::EnumClone { place, .. } => *place = Place::Room(room),
                Inst::Call { func, args, .. } if func.starts_with("rt_") => {
                    func.push_str("_room");
                    args.insert(0, room);
                }
                Inst::Call {
                    func: name, args, ..
                }
                | Inst::CallIface { name, args, .. } => {
                    name.push_str(IN_ROOM);
                    args.push(room);
                }
                _ => unreachable!("not a construction"),
            }
        }
        let calls = f.blocks.iter_mut().flat_map(|b| &mut b.insts);
        for i in calls.filter(|i| wanted(i).is_some()) {
            self.callee(i)?;
        }
        // Nobody counts the references to it.
        for (block, spans) in f.blocks.iter_mut().zip(&mut self.m.sources[at].insts) {
            let keep: Vec<bool> = (block.insts.iter())
                .map(|i| match i {
                    Inst::RcInc { val } | Inst::RcDec { val } => {
                        !built.contains(val) || matches!(f.types[val.0 as usize], IrTy::Val(_))
                    }
                    _ => true,
                })
                .collect();
            let mut k = keep.iter();
            block.insts.retain(|_| *k.next().expect("as many"));
            let mut k = keep.iter();
            spans.retain(|_| *k.next().expect("as many"));
        }
        self.m.funcs[at] = f;
        Ok(())
    }

    /// Whether an object of this `const type` holds nothing that could still
    /// change, so that to freeze it is to freeze all of it.
    fn only_constant(&self, t: IrTy) -> bool {
        let IrTy::Ref(Rt::User(t)) = t else {
            return false;
        };
        let t = &self.m.types[t as usize];
        t.is_frozen
            && !t.is_enum
            && t.fields.iter().all(|(_, f)| match f {
                IrTy::I64 | IrTy::F64 | IrTy::I1 | IrTy::Simd | IrTy::Ref(Rt::Str) => true,
                IrTy::Ref(Rt::User(f)) => self.m.types[*f as usize].is_frozen,
                _ => false,
            })
    }

    /// Everything `v` may be, or the instruction that gives something else and
    /// what that is.
    fn sources(
        &self,
        f: &Func,
        defs: &Defs,
        frozen: &[(Value, Value)],
        v: Value,
        object: IrTy,
    ) -> Result<Sources, (Option<At>, &'static str)> {
        const EXISTS: &str = "it may return an object that exists already";
        let mut out = Sources::default();
        let (mut seen, mut todo) = (HashSet::new(), vec![v]);
        while let Some(v) = todo.pop() {
            if !seen.insert(v) {
                continue;
            }
            if let Some((_, o)) = frozen.iter().find(|(d, _)| *d == v) {
                todo.push(*o);
                continue;
            }
            if let Some(from) = defs.given.get(&v) {
                todo.extend(from);
                continue;
            }
            let Some(&at) = defs.made.get(&v) else {
                return Err((None, EXISTS));
            };
            let carries = matches!(f.ty_of(v), IrTy::Val(_));
            match &f.blocks[at.0].insts[at.1] {
                Inst::EnumPack { args, .. } if carries => {
                    let held = args.iter().filter(|a| f.ty_of(**a) == object);
                    let before = todo.len();
                    todo.extend(held);
                    out.nothing |= todo.len() == before;
                }
                // The object a call just gave back in an `Option`.
                Inst::EnumPayload { obj, tid, .. }
                    if matches!(f.ty_of(*obj), IrTy::Val(_))
                        && self.m.types[*tid as usize].carried() == Some(object) =>
                {
                    todo.push(*obj)
                }
                Inst::EnumPack { args, .. } if args.is_empty() => out.nothing = true,
                Inst::Alloc { place, .. }
                | Inst::EnumPack { place, .. }
                | Inst::EnumClone { place, .. } => match place {
                    Place::Heap => {
                        out.builds.insert(at);
                    }
                    Place::Arena(_) => return Err((Some(at), "it builds it in an arena")),
                    Place::Stack | Place::Room(_) => {
                        return Err((Some(at), "it builds it on its own stack"))
                    }
                },
                Inst::CallIface { .. } => {
                    out.builds.insert(at);
                }
                Inst::Call { func, .. } if self.index.contains_key(func) => {
                    out.builds.insert(at);
                }
                Inst::Call { func, .. } if stack_call(&format!("{func}_on")).is_some() => {
                    // In a program with arenas a copy takes along what it is
                    // linked to.
                    let linked = || {
                        self.types
                            .meet(&self.types.below(object), &self.types.held(object))
                    };
                    if func == "rt_clone" && linked() {
                        return Err((
                            Some(at),
                            "`clone` may copy more than one object in a program with arenas",
                        ));
                    }
                    out.builds.insert(at);
                }
                Inst::Call { func, .. } if func.starts_with("rt_") && !gives_parts(func) => {
                    return Err((Some(at), "a built-in function makes it"))
                }
                _ => return Err((Some(at), EXISTS)),
            }
        }
        Ok(out)
    }
}

/// `d` is another name for `o` from now on.
fn rename(f: &mut Func, d: Value, o: Value) {
    let to = |v: &mut Value| {
        if *v == d {
            *v = o;
        }
    };
    for block in &mut f.blocks {
        block.insts.iter_mut().for_each(|i| inst_uses_mut(i, to));
        term_uses_mut(&mut block.term, to);
    }
}

/// Whether some way from the construction `at` leads to another one, or, where
/// that `shows`, to a `return` of nothing: the line of that.
fn goes_on(
    f: &Func,
    source: &Source,
    returns: &HashMap<usize, Sources>,
    builds: &BTreeSet<At>,
    at: At,
    shows: bool,
) -> Option<Span> {
    let number: HashMap<_, _> = f
        .blocks
        .iter()
        .enumerate()
        .map(|(n, b)| (b.id, n))
        .collect();
    let (mut seen, mut todo) = (HashSet::new(), vec![(at.0, at.1 + 1)]);
    while let Some((b, from)) = todo.pop() {
        if let Some((b, i)) = builds.range((b, from)..(b + 1, 0)).next() {
            return Some(source.insts[*b][*i]);
        }
        if shows && returns.get(&b).is_some_and(|s| s.nothing) {
            return Some(source.terms[b]);
        }
        for to in successors(&f.blocks[b].term) {
            if seen.insert(to) {
                todo.push((number[&to], 0));
            }
        }
    }
    None
}
