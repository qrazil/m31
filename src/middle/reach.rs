//! Which types of object a value can lead to, and which of them can change.
//!
//! What the `const` passes (src/middle/views.rs) ask about types: whether a
//! write to one type can touch an object reached from another, and whether
//! anything behind a value can change at all. A distinct type is erased in
//! the IR, so it never appears here.

use std::collections::HashMap;

use super::ir::{Inst, IrTy, Module, Rt};
use super::keeps::is_lambda;

/// A set of types: one bit per entry of `Module::types`, one for `bytes` and
/// one for "any type there could be".
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Set(Vec<u64>);

impl Set {
    pub fn add(&mut self, i: usize) {
        if self.0.len() <= i / 64 {
            self.0.resize(i / 64 + 1, 0);
        }
        self.0[i / 64] |= 1 << (i % 64);
    }

    pub fn has(&self, i: usize) -> bool {
        self.0.get(i / 64).is_some_and(|w| w >> (i % 64) & 1 != 0)
    }

    /// Add everything in `o`; whether that changed anything.
    pub fn join(&mut self, o: &Set) -> bool {
        if self.0.len() < o.0.len() {
            self.0.resize(o.0.len(), 0);
        }
        let mut grew = false;
        for (a, b) in self.0.iter_mut().zip(&o.0) {
            grew |= *b & !*a != 0;
            *a |= b;
        }
        grew
    }

    pub fn and(&self, o: &Set) -> Set {
        Set(self.0.iter().zip(&o.0).map(|(a, b)| a & b).collect())
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        let words = self.0.iter().enumerate().filter(|(_, w)| **w != 0);
        words.flat_map(|(k, w)| {
            (0..64)
                .filter(move |b| w >> b & 1 != 0)
                .map(move |b| k * 64 + b)
        })
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }
}

pub struct Types {
    /// The types an interface value can hold, by the interface.
    behind: HashMap<u32, Set>,
    /// Everything reached from an interface value, by the interface. Kept,
    /// since one can hold hundreds of types and be asked about by as many.
    beyond: HashMap<u32, Set>,
    /// Everything reached from an object of a type, the object included.
    deep: Vec<Set>,
    /// Everything reached from an object of a type, the object left out.
    below: Vec<Set>,
    /// Whether an object of a type, or anything it reaches, can change.
    changes: Vec<bool>,
    /// What an arena can hold, and lead to: everything reached from a type the
    /// program builds in one, and the `Arena` itself. Empty without arenas.
    arenas: Set,
    bytes: usize,
}

impl Types {
    /// With `open`, an interface may also hold types this program does not
    /// have: what a library function may be given one day.
    pub fn of(m: &Module, open: bool) -> Types {
        let n = m.types.len();
        let (bytes, any) = (n, n + 1);
        let mut behind: HashMap<u32, Set> = HashMap::new();
        let mut t = Types {
            behind: HashMap::new(),
            beyond: HashMap::new(),
            deep: vec![Set::default(); n],
            below: vec![Set::default(); n],
            changes: vec![false; n],
            arenas: Set::default(),
            bytes,
        };
        if open {
            for i in (0..n).filter(|i| m.types[*i].is_interface) {
                behind.entry(i as u32).or_default().add(any);
            }
        }
        for f in &m.funcs {
            for i in f.blocks.iter().flat_map(|b| &b.insts) {
                if let Inst::ToIface { dst, src } = i {
                    if let IrTy::Iface(to) = f.ty_of(*dst) {
                        let from = t.held(f.ty_of(*src));
                        behind.entry(to).or_default().join(&from);
                    }
                }
            }
        }
        t.behind = behind;

        let parts: Vec<Vec<IrTy>> = m
            .types
            .iter()
            .map(|d| {
                let fields = d.fields.iter().map(|(_, t)| *t);
                fields
                    .chain(d.variants.iter().flat_map(|v| v.payload.iter().copied()))
                    .collect()
            })
            .collect();
        for (i, set) in t.deep.iter_mut().enumerate() {
            set.add(i);
        }
        loop {
            let mut grew = false;
            let beyond: HashMap<u32, Set> = (t.behind.iter())
                .map(|(i, held)| (*i, t.from(held, &t.deep)))
                .collect();
            t.beyond = beyond;
            for (i, part) in parts.iter().enumerate() {
                for p in part {
                    let held = t.reach(*p);
                    grew |= t.below[i].join(&held);
                }
                let below = t.below[i].clone();
                grew |= t.deep[i].join(&below);
            }
            if !grew {
                break;
            }
        }
        if let Some(arena) = m.types.iter().position(|d| d.is_arena()) {
            t.arenas.add(arena);
            for made in &m.arena_types {
                // By its number: not every entry says what kind of type it is.
                match made.type_id() {
                    Some(i) => t.arenas.join(&t.deep[i as usize]),
                    None => t.arenas.join(&t.reach(*made)),
                };
            }
        }
        loop {
            let mut grew = false;
            for (i, part) in parts.iter().enumerate() {
                let d = &m.types[i];
                // No instance of a `const type` changes, at any depth; a
                // channel is how two threads share, not a part of a value.
                if t.changes[i] || d.is_frozen || d.name.starts_with("Chan$") {
                    continue;
                }
                let own = d.is_chan || !(d.fields.is_empty() || d.is_enum || is_lambda(d));
                if own || part.iter().any(|p| t.can_change(*p)) {
                    t.changes[i] = true;
                    grew = true;
                }
            }
            if !grew {
                return t;
            }
        }
    }

    /// The objects a value of this type can be. A value enum has none of its
    /// own: it stands for the objects it carries.
    pub fn held(&self, t: IrTy) -> Set {
        let mut s = Set::default();
        match t {
            IrTy::Ref(Rt::Bytes) => s.add(self.bytes),
            IrTy::Ref(
                Rt::Array(i)
                | Rt::List(i)
                | Rt::FlatList(i)
                | Rt::FlatArray(i)
                | Rt::Map(i)
                | Rt::OrderedMap(i)
                | Rt::Arena(i)
                | Rt::User(i),
            )
            | IrTy::Val(i) => s.add(i as usize),
            IrTy::Iface(i) => return self.behind.get(&i).cloned().unwrap_or_default(),
            IrTy::Ref(Rt::Str | Rt::Chan(_)) | IrTy::I64 | IrTy::F64 | IrTy::I1 | IrTy::Simd => {}
        }
        s
    }

    fn from(&self, held: &Set, table: &[Set]) -> Set {
        let mut out = Set::default();
        for i in held.iter() {
            if let Some(s) = table.get(i) {
                out.join(s);
            }
        }
        for i in [self.bytes, self.bytes + 1] {
            if held.has(i) && std::ptr::eq(table, self.deep.as_slice()) {
                out.add(i);
            }
        }
        out
    }

    /// Everything a value of this type leads to, itself included.
    pub fn reach(&self, t: IrTy) -> Set {
        match t {
            IrTy::Iface(i) => self.beyond.get(&i).cloned().unwrap_or_default(),
            _ => self.from(&self.held(t), &self.deep),
        }
    }

    /// Everything that may come to its end with the last reference to a value
    /// of this type, or that goes with it to another thread. With any object of
    /// an arena, a piece of text included, that is the whole arena, so in a
    /// program with arenas it is always all they can hold.
    pub fn released(&self, t: IrTy) -> Set {
        let mut s = self.reach(t);
        s.join(&self.arenas);
        s
    }

    /// What an arena can hold.
    pub fn arenas(&self) -> &Set {
        &self.arenas
    }

    /// The same as `reach`, without the object itself.
    pub fn below(&self, t: IrTy) -> Set {
        self.from(&self.held(t), &self.below)
    }

    /// Whether the two can have a type in common.
    pub fn meet(&self, a: &Set, b: &Set) -> bool {
        let any = self.bytes + 1;
        (a.has(any) && !b.is_empty()) || (b.has(any) && !a.is_empty()) || !a.and(b).is_empty()
    }

    /// Whether the set has types this program does not know.
    pub fn open(&self, s: &Set) -> bool {
        s.has(self.bytes + 1)
    }

    /// Whether anything can change that is reached through a value of this
    /// type: false for a number, text and a `const type`, whose reference may
    /// be kept by anybody.
    pub fn can_change(&self, t: IrTy) -> bool {
        match t {
            IrTy::Ref(Rt::Bytes) => true,
            IrTy::Iface(i) => self.behind.get(&i).is_some_and(|s| {
                // Past the table: `bytes`, or a type not known.
                s.iter()
                    .any(|i| self.changes.get(i).copied().unwrap_or(true))
            }),
            IrTy::Ref(
                Rt::Array(i)
                | Rt::List(i)
                | Rt::FlatList(i)
                | Rt::FlatArray(i)
                | Rt::Map(i)
                | Rt::OrderedMap(i)
                | Rt::Arena(i)
                | Rt::User(i),
            )
            | IrTy::Val(i) => self.changes[i as usize],
            IrTy::Ref(Rt::Str | Rt::Chan(_)) | IrTy::I64 | IrTy::F64 | IrTy::I1 | IrTy::Simd => {
                false
            }
        }
    }
}
