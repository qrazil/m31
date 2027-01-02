//! The IR. See docs/ir-v0.md for the specification this implements.
//!
//! SSA with block parameters rather than phi nodes, three types, sixteen
//! instructions. Backends consume the POST-refcount form only, so no backend
//! ever reasons about ownership.

use std::fmt;

use crate::front::diag::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IrTy {
    I64,
    F64,
    I1,
    /// A reference, by what it refers to. The object's header does not say
    /// (runtime/rt.h), so every instruction that counts, releases or walks
    /// one takes the type from here.
    Ref(Rt),
    /// A value of interface `Module::types[u32]`: two words, the object and
    /// the table of its type's methods (`RtIface`, runtime/rt.h). Made from
    /// a `Ref` by `Inst::ToIface` and never from another interface.
    Iface(u32),
    /// A `simd8x16`: sixteen octets passed and returned by copy. Its C type
    /// and every operation on it come from the prelude the emitter writes
    /// (src/back/emit_c/simd.rs).
    Simd,
    /// A **value enum**: an enum whose every payload is a scalar or another
    /// value enum, so it is a tag and a union passed and returned by copy.
    /// `u32` is its index in `Module::types`.
    ///
    /// No header and no allocation. One whose variants carry a reference
    /// (`TypeDef::holds_ref`) is refcounted THROUGH that reference: `RcInc`
    /// and `RcDec` on it retain and release the payload the tag selects, so
    /// the lowering's ownership rules apply to it unchanged. See
    /// `docs/value-enums.md` for the rule and for why nothing observable
    /// changes.
    Val(u32),
}

/// What a reference refers to. A number is an index into `Module::types`; a
/// collection's or a channel's element types are its declaration's fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rt {
    Str,
    Bytes,
    Array(u32),
    List(u32),
    /// A list that holds its items themselves, side by side. A `Ref` to an
    /// item is the address of its place in the list: see
    /// src/middle/flat.rs.
    FlatList(u32),
    /// An array of structs, which holds them the same way. Every other array
    /// is an `Array`.
    FlatArray(u32),
    Map(u32),
    /// A map that keeps the order its keys were set in. The IR calls its
    /// operations by the names a Map's have, `rt_map_set`; the emitter picks
    /// the C function (src/back/emit_c/inst.rs, `runtime_name`).
    OrderedMap(u32),
    Chan(u32),
    /// The handle of an arena (runtime/arena.c).
    Arena(u32),
    /// A struct, a boxed enum, or a synthesised callback type.
    User(u32),
}

impl IrTy {
    /// The index in `Module::types` of what a value of this type is or
    /// refers to.
    pub fn type_id(self) -> Option<u32> {
        match self {
            IrTy::Ref(r) => match r {
                Rt::Array(i)
                | Rt::List(i)
                | Rt::FlatList(i)
                | Rt::FlatArray(i)
                | Rt::Map(i)
                | Rt::OrderedMap(i)
                | Rt::Chan(i)
                | Rt::Arena(i)
                | Rt::User(i) => Some(i),
                // No `_`: a new container that fell through here would be in
                // no loop group and release in no order.
                Rt::Str | Rt::Bytes => None,
            },
            IrTy::Iface(i) | IrTy::Val(i) => Some(i),
            _ => None,
        }
    }

    pub fn c_name(self) -> String {
        match self {
            IrTy::I64 => "int64_t".to_string(),
            IrTy::F64 => "double".to_string(),
            IrTy::I1 => "bool".to_string(),
            IrTy::Ref(_) => "Obj *".to_string(),
            IrTy::Iface(_) => "RtIface".to_string(),
            IrTy::Simd => "m31_simd8x16".to_string(),
            IrTy::Val(i) => format!("T{i}v"),
        }
    }

    /// Whether this shape is a reference to an object with a refcount, an
    /// interface value included. A value enum that holds a reference is refcounted too, but through its payload, and
    /// only `TypeDef::holds_ref` can say so: `Lowerer::rc_inc` asks both.
    pub fn is_managed(self) -> bool {
        matches!(self, IrTy::Ref(_) | IrTy::Iface(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Value(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub u32);

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}", self.0)
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "block{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Cmp {
    pub fn c_op(self) -> &'static str {
        match self {
            Cmp::Eq => "==",
            Cmp::Ne => "!=",
            Cmp::Lt => "<",
            Cmp::Le => "<=",
            Cmp::Gt => ">",
            Cmp::Ge => ">=",
        }
    }

    /// The result when both operands are the same value.
    ///
    /// Comparing a value with itself is legal and the answer does not depend
    /// on what it holds, so the emitter writes the answer rather than a C
    /// comparison the C compiler would warn about.
    pub fn holds_for_equal_operands(self) -> bool {
        matches!(self, Cmp::Eq | Cmp::Le | Cmp::Ge)
    }
}

/// `int`'s bit-counting methods over the 64-bit pattern. They never trap and
/// are defined for 0 (64 zeros either way), unlike C's builtins, so the
/// emitter guards the zero case itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitCount {
    Ones,
    TrailingZeros,
    LeadingZeros,
}

impl BitCount {
    pub fn name(self) -> &'static str {
        match self {
            BitCount::Ones => "count_ones",
            BitCount::TrailingZeros => "trailing_zeros",
            BitCount::LeadingZeros => "leading_zeros",
        }
    }
}

/// The `simd8x16` operations (docs/simd-decision.md). A load says whether
/// its source is a `str` or a `bytes`, which the IR type alone does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimdOp {
    Load { bytes: bool },
    LoadPadded { bytes: bool },
    Splat,
    Lane,
    Equal,
    LessThan,
    And,
    Or,
    Xor,
    AndNot,
    Not,
    Mask,
}

impl SimdOp {
    /// The method's name, and the suffix of its C helper.
    pub fn name(self) -> &'static str {
        match self {
            SimdOp::Load { .. } => "load",
            SimdOp::LoadPadded { .. } => "load_padded",
            SimdOp::Splat => "splat",
            SimdOp::Lane => "lane",
            SimdOp::Equal => "equal",
            SimdOp::LessThan => "less_than",
            SimdOp::And => "and",
            SimdOp::Or => "or",
            SimdOp::Xor => "xor",
            SimdOp::AndNot => "and_not",
            SimdOp::Not => "not",
            SimdOp::Mask => "mask",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    /// The bit operations. `&` `|` `^` cannot overflow; the shifts trap on a
    /// count outside 0..63, where C would be undefined. None of them has a
    /// float form -- the lowerer refuses a float operand.
    And,
    Or,
    Xor,
    Shl,
    Shr,
    /// Two's-complement wrapping `+` `-` `*`, for hashes and PRNGs, which
    /// are defined modulo 2^64 and would trap under the checked ops.
    WrapAdd,
    WrapSub,
    WrapMul,
    /// The high 64 bits of the unsigned 128-bit product.
    UMulHigh,
    /// A rotate of the low 32 bits; a count outside 0..31 traps.
    Rotr32,
    Rotl32,
    /// An operation above that src/middle/prove.rs showed cannot trap.
    Plain(PlainOp),
}

/// An operation without its check. `UDiv` and `URem` are `/` and `%` of two
/// numbers that are never negative, which C divides faster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    UDiv,
    URem,
    Shl,
    Shr,
}

impl PlainOp {
    /// `op` without its check, if it has one; `positive` says that neither
    /// operand is ever negative.
    pub fn of(op: ArithOp, positive: bool) -> Option<PlainOp> {
        Some(match op {
            ArithOp::Add => PlainOp::Add,
            ArithOp::Sub => PlainOp::Sub,
            ArithOp::Mul => PlainOp::Mul,
            ArithOp::Div if positive => PlainOp::UDiv,
            ArithOp::Div => PlainOp::Div,
            ArithOp::Rem if positive => PlainOp::URem,
            ArithOp::Rem => PlainOp::Rem,
            ArithOp::Shl => PlainOp::Shl,
            ArithOp::Shr => PlainOp::Shr,
            _ => return None,
        })
    }
}

impl ArithOp {
    /// The operation itself, whether its check is still there or not.
    pub fn checked(self) -> ArithOp {
        let ArithOp::Plain(p) = self else {
            return self;
        };
        match p {
            PlainOp::Add => ArithOp::Add,
            PlainOp::Sub => ArithOp::Sub,
            PlainOp::Mul => ArithOp::Mul,
            PlainOp::Div | PlainOp::UDiv => ArithOp::Div,
            PlainOp::Rem | PlainOp::URem => ArithOp::Rem,
            PlainOp::Shl => ArithOp::Shl,
            PlainOp::Shr => ArithOp::Shr,
        }
    }

    /// Runtime helper implementing this op. Add/sub/mul are checked and trap
    /// on overflow (docs/ir-v0.md §3); div and rem trap on zero and on the
    /// one signed-overflow case, INT64_MIN / -1.
    /// The plain C operator, for floats -- where IEEE already defines every
    /// case and there is nothing to check.
    pub fn c_op(self) -> &'static str {
        match self {
            ArithOp::Add => "+",
            ArithOp::Sub => "-",
            ArithOp::Mul => "*",
            ArithOp::Div => "/",
            ArithOp::Rem => "%",
            ArithOp::And | ArithOp::Or | ArithOp::Xor | ArithOp::Shl | ArithOp::Shr => {
                unreachable!("bit operations have no float form")
            }
            ArithOp::WrapAdd
            | ArithOp::WrapSub
            | ArithOp::WrapMul
            | ArithOp::UMulHigh
            | ArithOp::Rotr32
            | ArithOp::Rotl32 => {
                unreachable!("an int's methods have no float form")
            }
            ArithOp::Plain(_) => unreachable!("only an int operation has a check to lose"),
        }
    }

    pub fn rt_fn(self) -> &'static str {
        match self {
            ArithOp::Add => "rt_iadd",
            ArithOp::Sub => "rt_isub",
            ArithOp::Mul => "rt_imul",
            ArithOp::Div => "rt_idiv",
            ArithOp::Rem => "rt_irem",
            ArithOp::And => "rt_iand",
            ArithOp::Or => "rt_ior",
            ArithOp::Xor => "rt_ixor",
            ArithOp::Shl => "rt_ishl",
            ArithOp::Shr => "rt_ishr",
            ArithOp::WrapAdd => "rt_wrapping_add",
            ArithOp::WrapSub => "rt_wrapping_sub",
            ArithOp::WrapMul => "rt_wrapping_mul",
            ArithOp::UMulHigh => "rt_unsigned_mul_high",
            ArithOp::Rotr32 => "rt_rotr32",
            ArithOp::Rotl32 => "rt_rotl32",
            ArithOp::Plain(p) => match p {
                PlainOp::Add => "rt_plain_add",
                PlainOp::Sub => "rt_plain_sub",
                PlainOp::Mul => "rt_plain_mul",
                PlainOp::Div => "rt_plain_div",
                PlainOp::Rem => "rt_plain_rem",
                PlainOp::UDiv => "rt_plain_udiv",
                PlainOp::URem => "rt_plain_urem",
                PlainOp::Shl => "rt_plain_shl",
                PlainOp::Shr => "rt_plain_shr",
            },
        }
    }
}

/// A vtable slot: an interface method's name and its IR-level shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub name: String,
    pub params: Vec<IrTy>,
    pub ret: Option<IrTy>,
}

/// One variant of an enum: its name and the IR types of its payload slots.
/// Its index in `TypeDef::variants` is the runtime tag.
#[derive(Debug, Clone)]
pub struct Variant {
    pub name: String,
    pub payload: Vec<IrTy>,
}

impl Variant {
    pub fn holds_ref(&self) -> bool {
        self.payload.iter().any(|p| p.is_managed())
    }
}

/// A user-defined type's layout. The emitter turns each of these into a C
/// struct and, if any field is a `ref`, a drop function that releases them.
#[derive(Debug, Clone)]
pub struct TypeDef {
    pub name: String,
    pub fields: Vec<(String, IrTy)>,
    /// An interface has no fields and is never allocated; it exists so a
    /// value can be typed by what it can do rather than what it is.
    pub is_interface: bool,
    /// A channel: the runtime owns its layout, so the emitter produces no
    /// struct, no drop function and no TypeInfo for it. Field 0 records the
    /// element type and is never stored.
    pub is_chan: bool,
    /// A distinct type: identical representation to its base, a different
    /// identity to the type checker, and no existence at all at runtime.
    pub is_distinct: bool,
    /// A `const type`: every object of it is frozen for good from its
    /// construction.
    pub is_frozen: bool,
    /// One entry per interface-method slot in the program: the IR name of
    /// this type's implementation, or `None` if it has none.
    pub vtable: Vec<Option<String>>,
    /// Non-empty only for an enum. An enum is laid out as a tag and a union
    /// of one struct per variant that carries a payload (src/back/emit_c/,
    /// `emit_enum_body`), and which members hold references depends on the
    /// tag -- so its drop and walk functions switch on it.
    pub variants: Vec<Variant>,
    pub is_enum: bool,
    /// A **value enum**: laid out as a tag and a union, passed and returned
    /// by copy, never allocated and never refcounted. Set only on an enum,
    /// and only when every payload of every variant is a scalar or another
    /// value enum -- see `docs/value-enums.md` for the rule, the proof that
    /// nothing observable changes, and the cases that are excluded.
    ///
    /// A value enum has no object: no header, no TypeInfo, no drop, walk or
    /// copy function, and no vtable. Its values are `IrTy::Val(tid)`. One
    /// may carry a reference (`holds_ref`), at most one per variant, and is
    /// then never stored inside anything (docs/value-enums.md §7).
    pub is_value: bool,
    /// The IR name of the type's destructor (`File.drop`), if it declares
    /// one. The drop function calls it before releasing any field, so the
    /// destructor still sees a whole object (docs/destructors-decision.md).
    pub destructor: Option<String>,
    /// The IR names of the three RESERVED methods the runtime calls on this
    /// type, each present only if the type declares it with exactly the one
    /// signature it may have: `int T.cmp(T)`, `int T.hash()`, `bool T.eq(T)`.
    /// They go into the TypeInfo beside the destructor, which is the same
    /// idea -- a method of a known name that nothing in the program calls by
    /// name -- and are what `sort` and a Map keyed on a user type reach for.
    pub cmp: Option<String>,
    pub hash: Option<String>,
    pub eq: Option<String>,
    /// Beside `destructor`: the type's name as the program spells it
    /// (`io.File`, `Wrap<Res>`). It goes into the TypeInfo so that the
    /// runtime can name the type when a `const` meets a value that owns a
    /// resource -- which only happens through an interface, where the
    /// compiler could not see the type (docs/destructors-decision.md).
    pub resource: Option<String>,
    /// The type's name as the program spells it, for every type with an
    /// object: what heap watch's ledger and reports call it (`Conn`,
    /// `net.Conn`, `Box<int>`).
    pub display: String,
    /// Whether releasing a value of this type may run a destructor, its own
    /// or that of anything it holds (src/middle/ordered.rs).
    pub ordered: bool,
    /// The loop group: types with the same number lead back to each other
    /// (src/middle/type_loops.rs). 0 for a type that is in none, and for
    /// every type of a program without arenas.
    pub group: u32,
}

/// The name of the built-in arena type.
pub const ARENA: &str = "Arena";

impl TypeDef {
    /// Whether this is the built-in `Arena`.
    pub fn is_arena(&self) -> bool {
        self.is_chan && self.name == ARENA
    }

    /// Whether the emitter produces no object for this type at all: no C
    /// struct with a header, no TypeInfo, no drop, walk or copy function.
    ///
    /// An interface has no layout of its own, a channel's and a collection's
    /// layout belongs to the runtime, a distinct type is erased to its base,
    /// and a value enum is a plain C struct passed by copy.
    pub fn has_no_object(&self) -> bool {
        self.is_interface || self.is_chan || self.is_distinct || self.is_value
    }

    /// Whether this boxed enum's tag is the 8-bit tag of the object header
    /// (runtime/rt.h). An enum with more than 256 variants keeps a tag word
    /// of its own in front of its payload.
    pub fn tag_in_header(&self) -> bool {
        self.is_enum && !self.is_value && self.variants.len() <= 256
    }

    /// Whether this is a value enum some variant of which carries a
    /// reference: refcounted through that payload (`RcInc`/`RcDec` on it
    /// retain and release the payload its tag selects), and never stored in
    /// a field, a payload or a slot (docs/value-enums.md §7).
    pub fn holds_ref(&self) -> bool {
        self.is_value && self.variants.iter().any(|v| v.holds_ref())
    }

    /// The one type of object, besides text and arrays, that a value enum
    /// carries: `Cursor` for an `Option<Cursor>`. That is what `stack(f())`
    /// builds in the frame when `f` returns such an enum.
    pub fn carried(&self) -> Option<IrTy> {
        let parts = self.variants.iter().flat_map(|v| v.payload.iter().copied());
        let mut objects = parts.filter(|t| {
            matches!(
                t,
                IrTy::Ref(
                    Rt::User(_)
                        | Rt::List(_)
                        | Rt::FlatList(_)
                        | Rt::Map(_)
                        | Rt::OrderedMap(_)
                        | Rt::Bytes
                )
            )
        });
        let first = objects.next().filter(|_| self.is_value)?;
        objects.all(|t| t == first).then_some(first)
    }

    /// Whether this type holds references, and therefore needs a drop
    /// function. Types that hold none pay no call when freed.
    pub fn needs_drop(&self) -> bool {
        if self.is_value {
            // Every payload is a scalar or another value enum: there is
            // nothing to release, and nothing holds this to release it.
            return false;
        }
        if self.is_enum {
            return self.variants.iter().any(|v| v.holds_ref());
        }
        self.fields.iter().any(|(_, t)| t.is_managed())
    }

    /// Whether the type needs a drop function at all: to release fields,
    /// to run a destructor, or both. `needs_drop` alone decides the walk
    /// function, which only cares about references.
    pub fn has_drop_fn(&self) -> bool {
        self.needs_drop() || self.destructor.is_some()
    }

    /// Whether every value of this type can be one shared static object.
    ///
    /// A type with no fields has nothing to tell two of its values apart:
    /// the object is a bare header, and the header is the same for every
    /// instance. So the emitter writes ONE static instance with
    /// `RC_F_IMMORTAL` and every construction yields it, instead of a
    /// `rt_alloc` per construction (docs/closures-decision.md, "A callback
    /// with no captures is a static, immortal object"). Nothing observable
    /// changes: `==` on a user type is its `eq` method and never identity,
    /// and an `eq` on a field-less type has nothing to read.
    ///
    /// Four kinds of type are excluded because they are not really
    /// field-less:
    ///
    ///   - an interface, a channel and a distinct type have no object of
    ///     their own at all -- no struct, no TypeInfo, nothing to point at;
    ///   - an enum's `fields` is empty but its object carries a tag and
    ///     payload slots, so its values differ.
    ///
    /// And one because sharing would change behaviour: a type that declares
    /// a DESTRUCTOR keeps allocating. An immortal is never dropped, so its
    /// `drop` would never run -- silently, at every site -- and a `const`
    /// binding of one would stop trapping on the resource it owns. Refusing
    /// the combination outright was the alternative, but a field-less type
    /// with a destructor is a legitimate guard object whose whole content is
    /// its effect, and this optimisation is not a reason to outlaw it. It
    /// loses nothing that matters: a synthesised callback type never has a
    /// destructor, which is the case this exists for.
    pub fn is_immortal_singleton(&self) -> bool {
        !self.is_interface
            && !self.is_chan
            && !self.is_distinct
            && !self.is_enum
            && self.destructor.is_none()
            && self.fields.is_empty()
    }

    /// Whether variant `tag` of this **boxed** enum has no payload, and can
    /// therefore be one shared static instance rather than a fresh
    /// allocation per construction (docs/perf-board.md item 5).
    ///
    /// A value enum already pays nothing to construct -- it is a plain
    /// struct, not an object -- so this only matters for a boxed one, which
    /// otherwise calls `rt_alloc` for every construction regardless of
    /// whether the tag has anything to distinguish one value from another. A
    /// payload-free variant has none, by the same argument
    /// `is_immortal_singleton` makes for a field-less type: nothing about it
    /// can differ between two constructions, so one shared object serves
    /// every one of them. `Option.None` is the case this exists for -- it is
    /// constructed constantly, and `Option<T>` is boxed whenever `T` is a
    /// reference.
    ///
    /// Excluded exactly as `is_immortal_singleton` excludes a destructor:
    /// an immortal is never dropped, so a guard variant's effect would never
    /// run.
    pub fn is_immortal_variant(&self, tag: usize) -> bool {
        self.is_enum
            && !self.is_value
            && self.destructor.is_none()
            && self
                .variants
                .get(tag)
                .map(|v| v.payload.is_empty())
                .unwrap_or(false)
    }

    /// The variant of this **boxed** enum that is `NULL` instead of an
    /// object: the payload-free one, if there is exactly one. `Option.None`,
    /// a tree's `Leaf` and a list's `End` are what it is for: testing for
    /// one reads no memory.
    ///
    /// Only inside a value of the enum's own type. In an interface value the
    /// object is never `NULL`, so `Inst::ToIface` puts the variant's shared
    /// static object there (`is_immortal_variant`). A method called through
    /// the interface gets that object as `this`, so a value of this type can
    /// be either of the two, and a read of the tag accepts both.
    pub fn null_variant(&self) -> Option<usize> {
        let mut free = (0..self.variants.len()).filter(|k| self.is_immortal_variant(*k));
        match (free.next(), free.next()) {
            (Some(k), None) => Some(k),
            _ => None,
        }
    }

    /// Whether variant `tag` is the OS-errno passthrough variant of one of
    /// the three stdlib error enums the compiler special-cases by name --
    /// `io#Error`, `net#Error`, `term#Error` -- each of which has exactly
    /// one `Other(int)` variant carrying a raw Linux errno
    /// (docs/errors-decision.md, "the OS-errno class needs a real
    /// mechanism").
    ///
    /// Every OTHER variant of these three types is payload-free and already
    /// gets the ordinary 8-byte `{ tag: int64 }` layout for free, same as
    /// any other payload-free value enum. `Other` cannot join them the same
    /// way, because its payload is not fixed at compile time -- but it CAN
    /// still avoid a union member, by packing the errno directly into the
    /// tag word instead of beside it: `OS_ERRNO_TAG_BASE | errno`. The
    /// reserved high bit can never collide with a real enum's small number
    /// of ordinary declaration-order tags (0, 1, 2, ...), so a plain
    /// `tag >= OS_ERRNO_TAG_BASE` test is exactly "this is `Other`" --
    /// `Inst::EnumPack` computes the tag this way instead of using the
    /// constant every other variant uses, `Inst::EnumPayload` reads the
    /// errno back out of it with a mask instead of a union read, and
    /// `lower::lower_match` emits the range test instead of an equality
    /// test when dispatching to this one arm. `emit_enum_body` skips a
    /// union member for it entirely, which is what takes these three types
    /// from 16 bytes to 8.
    ///
    /// Named explicitly rather than detected structurally -- "a value enum
    /// with every variant payload-free except one carrying a single `int`"
    /// -- because that shape says nothing about the RANGE of the int. A
    /// general one can be negative or exceed 32 bits, and either would be
    /// silently corrupted by this packing; it is sound only because a Linux
    /// errno is always a small non-negative number. The corpus has over a
    /// dozen fixtures with this exact structural shape for unrelated
    /// reasons (`corpus/core/1281`, `1283`, `1285`, ... -- deliberately
    /// exercising the ordinary value-enum rule on an int payload), and a
    /// structural rule would have reached into every one of them.
    pub fn os_errno_variant(&self, tag: usize) -> bool {
        self.is_enum
            && self.is_value
            && matches!(self.name.as_str(), "io#Error" | "net#Error" | "term#Error")
            && self
                .variants
                .get(tag)
                .is_some_and(|v| v.name == "Other" && v.payload == [IrTy::I64])
    }
}

/// The reserved high bit that marks a computed tag -- see
/// `TypeDef::os_errno_variant`. `1 << 32` keeps the errno itself in the
/// tag's low 32 bits untouched by the marker, so recovering it is a plain
/// mask (`tag & 0xFFFFFFFF`) and no ordinary declaration-order tag (always
/// a handful of small integers starting at 0) can ever reach it.
pub const OS_ERRNO_TAG_BASE: i64 = 1i64 << 32;

/// Where a construction puts its object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Heap,
    /// In the arena of this handle.
    Arena(Value),
    /// In the frame of the function, until an `Inst::StackEnd` names it.
    Stack,
    /// In the frame of the caller, which gave the function this place for its
    /// result (src/middle/stack_calls.rs).
    Room(Value),
}

impl Place {
    pub fn arena(&self) -> Option<Value> {
        match self {
            Place::Arena(a) => Some(*a),
            Place::Heap | Place::Stack | Place::Room(_) => None,
        }
    }

    /// The value that says where: an arena's handle, or the caller's place.
    pub fn handle(mut self) -> Option<Value> {
        self.handle_mut().copied()
    }

    pub fn handle_mut(&mut self) -> Option<&mut Value> {
        match self {
            Place::Arena(v) | Place::Room(v) => Some(v),
            Place::Heap | Place::Stack => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Inst {
    /// `v = <n>`
    IConst { dst: Value, val: i64 },
    /// `v = <x>` -- a float constant, emitted with enough digits to round
    /// trip exactly.
    FConst { dst: Value, val: f64 },
    /// `v = <true|false>`
    BConst { dst: Value, val: bool },
    /// `v = <string literal>`; immortal, see docs/ir-v0.md §5.4
    SConst { dst: Value, idx: u32 },
    /// `v = <static object>` -- a module constant's collection, built by the
    /// compiler and emitted as static data. Immortal and borrowed, exactly
    /// like a string literal; `idx` indexes `Module::statics`.
    KConst { dst: Value, idx: u32 },
    /// `v = <op> a, b`  -- traps rather than wrapping, except for the
    /// explicitly wrapping ops
    Arith {
        dst: Value,
        op: ArithOp,
        lhs: Value,
        rhs: Value,
    },
    /// `v = icmp <cond> a, b`
    ICmp {
        dst: Value,
        cmp: Cmp,
        lhs: Value,
        rhs: Value,
    },
    /// `v = not a`
    Not { dst: Value, src: Value },
    /// `v = count_ones a` (or trailing/leading zeros): an int in, an int
    /// out, pure, no trap.
    BitCount {
        dst: Value,
        op: BitCount,
        src: Value,
    },
    /// `v = simd8x16.<op> args`. It reads at most the `str` or `bytes` in
    /// its first argument, writes nothing, and may trap.
    Simd {
        dst: Value,
        op: SimdOp,
        args: Vec<Value>,
    },
    /// `v? = call f(args)`
    Call {
        dst: Option<Value>,
        func: String,
        args: Vec<Value>,
    },
    /// `v = iface src` -- `src`, a `Ref(Rt::User(_))`, as an interface value:
    /// the same object beside its type's method table. It counts nothing;
    /// `dst` is the same reference as `src`.
    ToIface { dst: Value, src: Value },
    /// `v? = call_iface v.<slot>(args)` -- dynamic dispatch through the
    /// receiver's method table. The first argument is the receiver.
    CallIface {
        dst: Option<Value>,
        slot: u32,
        name: String,
        args: Vec<Value>,
        ret: Option<IrTy>,
    },
    /// `v = alloc <type>`; refcount 1, fields uninitialised. The lowering
    /// always follows this with a store to every field.
    Alloc { dst: Value, tid: u32, place: Place },
    /// `v = enum <type>.<tag>(args)` -- allocate, write the tag, write the
    /// payload. One instruction rather than three because a half-built enum
    /// has a tag that does not describe its slots, and nothing should be able
    /// to observe that state.
    EnumPack {
        dst: Value,
        tid: u32,
        tag: u32,
        args: Vec<Value>,
        place: Place,
    },
    /// `ok, v = parse f(src)` -- a runtime call that reports success
    /// separately from the value it produces, writing the value through an
    /// out-parameter. Parsing needs it: "did it work" and "what is it" are
    /// two answers, and a sentinel would have to be a value the input could
    /// not produce, which for a float does not exist.
    ParseInto {
        ok: Value,
        dst: Value,
        func: String,
        src: Value,
    },
    /// `v = tag obj` -- which variant this is, as its declaration index.
    EnumTag { dst: Value, obj: Value, tid: u32 },
    /// `v = payload obj.<tag>.<idx>` -- one payload slot. For a boxed enum
    /// the slot is a machine word and the destination's type says how to read
    /// it; for a value enum (`IrTy::Val`) the payload is a typed member of
    /// the variant's union arm, which is why `tag` is carried here.
    ///
    /// The lowering only emits this where the tag is already known -- every
    /// site is a `match` arm, a `?`, or `Option.or`, and each of those has
    /// just tested the tag.
    EnumPayload {
        dst: Value,
        obj: Value,
        tid: u32,
        tag: u32,
        idx: u32,
    },
    /// `v = enum_clone obj` -- a second object with the same tag and the
    /// same payload, each reference in it retained once more.
    ///
    /// An enum has no fields, so the field-by-field copy `clone` uses for a
    /// struct would copy nothing at all; and which payload slots hold
    /// references depends on the tag, so the retains have to switch on it.
    /// Only ever emitted for a BOXED enum -- cloning a value enum is the
    /// assignment that binds the result.
    EnumClone {
        dst: Value,
        src: Value,
        tid: u32,
        place: Place,
    },
    /// `take obj.<idx>` -- clear one payload slot, without releasing what it
    /// held. The +1 the enum was holding now belongs to whoever read the slot
    /// (with `EnumPayload`) just before: ownership has moved OUT of the enum.
    ///
    /// Emitted only where the enum is known to be the sole owner, so that
    /// nothing else can observe the hole. A cleared slot reads as null, and
    /// the drop function generated for an enum skips a null slot.
    EnumTake {
        obj: Value,
        tid: u32,
        tag: u32,
        idx: u32,
    },
    /// `v = load obj.<field>`
    LoadField {
        dst: Value,
        obj: Value,
        tid: u32,
        idx: u32,
    },
    /// `store obj.<field>, v`
    ///
    /// Deliberately dumb: any retain or release the store implies is emitted
    /// by the lowering as separate rc_inc/rc_dec instructions, so no backend
    /// has to reason about ownership (docs/ir-v0.md §4).
    StoreField {
        obj: Value,
        tid: u32,
        idx: u32,
        val: Value,
    },
    /// `spawn f(args)` -- run `f` on its own thread. The emitter generates
    /// one argument struct and one trampoline per spawned function.
    Spawn { func: String, args: Vec<Value> },
    /// `rc_inc v`
    RcInc { val: Value },
    /// `rc_dec v`
    RcDec { val: Value },
    /// `stack_dying v..`, then `stack_dead v..` -- the objects one
    /// `stack(..)` built come to their end. Between the two stands what
    /// releases what they hold: their destructors run, and nothing else may
    /// look at them. After the second their place in the frame holds nothing.
    /// src/middle/stack.rs checks that no reference outlives them; the
    /// emitter writes code for it in a debug build only.
    StackEnd { vals: Vec<Value>, dead: bool },
    /// `site <loc>` -- the source line the allocations after it in the same
    /// block are made at, for heap watch (docs/heap-watch-design.md, "The
    /// ledger"). `loc` indexes `Module::locs`. It emits no instruction of
    /// its own: the emitter gives each user-type allocation a TypeInfo of
    /// its site, and tells the runtime the line before a runtime call that
    /// may allocate. The lowering puts one before every allocating
    /// instruction whose line differs from the last one in its block, so
    /// every allocation has one in front of it in the same block.
    Site { loc: u32 },
}

/// Whether a call to runtime function `func` may make an object -- a `str`
/// from `concat`, a `List` from a literal, `bytes` pushed by a primitive --
/// so that heap watch needs to know the source line it is made at
/// (`Inst::Site`). Every `rt_` function may, except the ones listed here,
/// which only read, move what they were given, or grow a buffer that is not
/// an object of its own. A function wrongly left off the list costs one
/// call to `rt_hw_at`; one wrongly on it has its objects counted against an
/// older line.
pub fn rt_call_allocates(func: &str) -> bool {
    const NEVER: &[&str] = &[
        "rt_arena_hold",
        "rt_arena_unhold",
        "rt_print",
        "rt_print_bool",
        "rt_print_str",
        "rt_index_get",
        "rt_index_set",
        "rt_index_get_at",
        "rt_index_set_at",
        "rt_seq_data_addr",
        "rt_len",
        "rt_len_of",
        "rt_bytes_len",
        "rt_bytes_get",
        "rt_bytes_set",
        "rt_bytes_get_at",
        "rt_bytes_set_at",
        "rt_bytes_data_addr",
        "rt_bytes_push",
        "rt_bytes_pop",
        "rt_bytes_clear",
        "rt_bytes_truncate",
        "rt_bytes_drop_front",
        "rt_bytes_extend",
        "rt_bytes_extend_str",
        "rt_bytes_room",
        "rt_put_word",
        "rt_put_text",
        "rt_map_slots",
        "rt_has_slot",
        "rt_key_at",
        "rt_entry_at",
        "rt_bytes_eq",
        "rt_bytes_find",
        "rt_bytes_starts_with",
        "rt_bytes_ends_with",
        "rt_str_eq",
        "rt_str_byte_at",
        "rt_str_byte_at_ptr",
        "rt_str_word_at",
        "rt_str_data_addr",
        "rt_str_find",
        "rt_str_find_from",
        "rt_str_starts_with",
        "rt_str_ends_with",
        "rt_str_parse_int",
        "rt_list_push",
        "rt_list_put",
        "rt_list_room",
        "rt_list_pop",
        "rt_list_insert",
        "rt_list_remove_at",
        "rt_list_clear",
        "rt_flat_at",
        "rt_flat_clear",
        "rt_flat_done",
        "rt_flat_len",
        "rt_flat_put",
        "rt_flat_push",
        "rt_flat_reserve",
        "rt_flat_reverse",
        "rt_flat_set",
        "rt_flat_sort",
        "rt_flat_truncate",
        "rt_flat_use",
        "rt_array_put",
        "rt_map_find",
        "rt_map_has",
        "rt_map_set",
        "rt_map_remove",
        "rt_map_len",
        "rt_map_end",
        "rt_map_next",
        "rt_map_key_at",
        "rt_map_val_at",
        "rt_map_enter",
        "rt_map_leave",
        "rt_map_clear",
        "rt_seq_reverse",
        "rt_seq_contains",
        "rt_seq_index_of",
        "rt_sort_int",
        "rt_sort_str",
        "rt_sort_float",
        "rt_sort_obj",
        "rt_chan_new",
        "rt_chan_send",
        "rt_chan_recv",
        "rt_chan_close",
        "rt_check_unique",
        "rt_freeze_enter",
        "rt_view",
        "rt_freeze_leave",
        "rt_panic",
        "rt_exit",
        "rt_i2f_val",
        "rt_f2i_checked",
        "rt_fsqrt",
        "rt_ftrunc",
        "rt_ffloor",
        "rt_fceil",
        "rt_fround",
        "rt_ffabs",
        "rt_fcopysign",
        "rt_ffma",
        "rt_out_flush",
        "rt_hw_forever",
        "rt_hw_send",
        "rt_hw_receive",
        "rt_stack_drop",
        "rt_stack_room",
        "rt_stack_freeze",
        "rt_hw_epoch_enter",
        "rt_hw_epoch_leave",
        // Checks, conversions and system calls: an int in, an int out, or
        // ints pushed into a List or bytes written into a buffer the
        // caller made -- never an object of their own.
        "rt_check_mutable",
        "rt_is_mutable",
        "rt_i2f",
        "rt_f2i",
        "rt_open",
        "rt_close",
        "rt_seek",
        "rt_fsync",
        "rt_read",
        "rt_read_chunk",
        "rt_write",
        "rt_write_str",
        "rt_fstat",
        "rt_stat",
        "rt_unlink",
        "rt_rmdir",
        "rt_mkdir",
        "rt_listdir",
        "rt_symlink",
        "rt_readlink",
        "rt_rename",
        "rt_getcwd",
        "rt_socket",
        "rt_connect",
        "rt_bind",
        "rt_listen",
        "rt_shutdown",
        "rt_setsockopt",
        "rt_getsockopt",
        "rt_wait_io",
        "rt_wait_io_timeout",
        "rt_poll",
        "rt_pipe",
        "rt_kill",
        "rt_proc_wait",
        "rt_ignore_sigpipe",
        "rt_clock",
        "rt_clock_monotonic",
        "rt_entropy",
        "rt_isatty",
        "rt_tcget",
        "rt_tcset",
        "rt_winsize",
        "rt_set_winsize",
        "rt_term_arm",
        "rt_term_disarm",
    ];
    let func = known_call(func).map_or(func, |(base, _)| base);
    func.starts_with("rt_") && !NEVER.contains(&func)
}

/// One machine-word slot of a static collection, as the compiler computed
/// it. A float is already its bit pattern and a bool is 0 or 1 -- the same
/// word the runtime would have stored -- so the emitter writes numbers and
/// addresses and never has to know what they meant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StaticSlot {
    Word(i64),
    /// A string literal, by its index in `Module::strings`.
    Str(u32),
    /// Another static collection, by its index in `Module::statics`.
    Obj(u32),
}

/// A module constant's collection, laid out exactly as the runtime lays out
/// the same collection built at run time (runtime/rt.h), with
/// RC_F_IMMORTAL set. The runtime cannot tell one from the other except by that
/// flag, which is the point: every read path is the ordinary one.
#[derive(Debug, Clone)]
pub enum StaticObj {
    /// An `Arr` of `elem`s.
    Array { elem: IrTy, slots: Vec<StaticSlot> },
    /// An array of structs: copies of these, each a `Struct` before it.
    FlatArray { elem: IrTy, items: Vec<u32> },
    /// A `Lst`, whose slots live in a buffer of their own -- a static array
    /// here, never reallocated, because nothing may push to it.
    List { elem: IrTy, slots: Vec<StaticSlot> },
    /// A `Bytes`: one octet per element, not a slot.
    Bytes(Vec<u8>),
    /// A `Map`'s open-addressed table, already hashed: `table.len()` is the
    /// capacity, a power of two, and `None` is an empty slot. There are no
    /// tombstones, because nothing was ever removed.
    Map {
        key_is_str: bool,
        val: IrTy,
        len: usize,
        table: Vec<Option<(StaticSlot, StaticSlot)>>,
    },
    /// An `OrderedMap`: its entries in order, room for `cap` of them, and
    /// the words of its index, none for a small one (runtime/rt.c,
    /// "OrderedMap").
    OrderedMap {
        key_is_str: bool,
        val: IrTy,
        cap: usize,
        entries: Vec<(StaticSlot, StaticSlot)>,
        index: Vec<u64>,
    },
    /// An instance of a user struct, `T{tid}`: one slot per field, in
    /// declaration order. A `Word` in a float field is the float's bit
    /// pattern, and in a bool field 0 or 1; the emitter reads the field's
    /// type to write it back out as C.
    Struct { tid: u32, slots: Vec<StaticSlot> },
}

#[derive(Debug, Clone)]
pub enum Term {
    Jump {
        to: BlockId,
        args: Vec<Value>,
    },
    Brif {
        cond: Value,
        then: BlockId,
        then_args: Vec<Value>,
        els: BlockId,
        els_args: Vec<Value>,
    },
    Ret {
        val: Option<Value>,
    },
}

#[derive(Debug, Clone)]
pub struct Block {
    pub id: BlockId,
    pub params: Vec<Value>,
    pub insts: Vec<Inst>,
    pub term: Term,
}

#[derive(Debug, Clone)]
pub struct Func {
    pub name: String,
    pub params: Vec<Value>,
    pub ret: Option<IrTy>,
    pub blocks: Vec<Block>,
    /// Type of every value the function defines, indexed by `Value.0`.
    pub types: Vec<IrTy>,
    pub entry: BlockId,
    /// The parameters declared `const`, a `const` method's receiver among
    /// them. Nothing the callee runs changes what one leads to
    /// (src/middle/views.rs sees to that), so the loop passes may read its
    /// metadata once across any call (src/middle/hoist.rs).
    pub frozen_params: Vec<Value>,
}

impl Func {
    pub fn ty_of(&self, v: Value) -> IrTy {
        self.types[v.0 as usize]
    }

    pub fn block(&self, id: BlockId) -> &Block {
        self.blocks
            .iter()
            .find(|b| b.id == id)
            .expect("dangling block id")
    }
}

#[derive(Debug, Clone)]
pub struct Module {
    pub funcs: Vec<Func>,
    /// Interned string literals; `SConst.idx` indexes this.
    pub strings: Vec<String>,
    /// The collections module constants hold, already built; `KConst.idx`
    /// indexes this. An entry only ever refers to entries before it, so
    /// emitting them in order defines everything before it is named.
    pub statics: Vec<StaticObj>,
    /// User-defined types; `Alloc.tid` and the field instructions index this.
    pub types: Vec<TypeDef>,
    /// The type of everything that is built in an arena somewhere. Once the
    /// loop groups are known, with one type of a group come all others: a
    /// clone takes them along.
    pub arena_types: Vec<IrTy>,
    /// Interface method names, one per dispatch slot. Assigned once for the
    /// whole program, so a vtable index is a constant at every call site.
    /// One dispatch slot per distinct interface method NAME AND SHAPE.
    ///
    /// Keyed by the shape as well as the name because the call site casts
    /// the stored pointer to the signature it computed: two interfaces
    /// declaring `m` with different parameters must not share a slot, or one
    /// call would invoke the other's function through the wrong type. The
    /// shape is IR-level, so `int area()` and `Price area()` still share --
    /// the cast is identical and a distinct type is erased.
    pub iface_slots: Vec<Slot>,
    /// For each slot, whether every interface that declares it says `const`:
    /// before the method, then before each parameter.
    pub slot_const: Vec<Vec<bool>>,
    /// The exact set of runtime symbol names (`rt_open`, `rt_read`, ...) that
    /// a `prim` call site's name-transform rule produces (docs/stdlib-seam.md
    /// §2: strip the module qualifier, strip the reserved `__`, prefix
    /// `rt_`). `Inst::Call.func` cannot itself distinguish a genuine foreign
    /// call crossing the C seam from an ordinary internal runtime helper
    /// call the lowering emits directly (`rt_concat`, `rt_chan_send`, ...) --
    /// both are plain `rt_`-prefixed strings by the time they reach this IR.
    /// This set is precomputed once, program-wide, by the lowerer (which
    /// alone knows which signatures came from an actual `prim` declaration),
    /// so `src/back/emit_c/` can tell the two apart at the one place it matters:
    /// deciding which call sites need `rt_enter_blocking`/`rt_exit_blocking`
    /// around them (docs/concurrency-decision.md, "Blocking FFI", Phase 3).
    /// A plain `HashSet`, not iterated for emission order -- only ever
    /// queried with `.contains`, so it cannot be the source of the
    /// HashMap-iteration nondeterminism this project has a gate against.
    pub prim_targets: std::collections::HashSet<String>,
    /// Every `prim "c"`, by callee symbol (`rt_k_aes_ctr`): what the emitter
    /// needs to turn a call of that symbol into the checked call
    /// (docs/ffi-decision.md). A `BTreeMap` because the emitter walks it to
    /// declare the callees, and emission order must be deterministic.
    pub natives: std::collections::BTreeMap<String, NativeSig>,
    /// Every source line an allocation is made at, as (file, line); `Site`
    /// indexes this. Entry 0 is "unknown", for an allocation with no line.
    /// The lowering records the MODULE; `name_site_files` turns it into the
    /// file a report names, which is never a path on the machine that
    /// compiled it, so the emitted C is the same everywhere.
    pub locs: Vec<(String, u32)>,
    /// Where each function's instructions come from, parallel to `funcs`.
    /// True only as the lowering leaves it: the loop passes move code, and
    /// do not keep it up. src/middle/views.rs reads it before them.
    pub sources: Vec<Source>,
    /// The locks src/middle/views.rs put around calls, for `-v`.
    pub locks: Vec<super::views::Lock>,
    /// What could say `const` and does not, if asked for.
    pub missing: Vec<super::views::Missing>,
    /// The checks src/middle/prove.rs had to leave in loops, if asked for.
    pub kept: super::kept::Kept,
}

/// Where a function, its parameters and its instructions are written.
#[derive(Debug, Clone, Default)]
pub struct Source {
    pub module: String,
    /// By block and instruction, then the terminator of each block.
    pub insts: Vec<Vec<Span>>,
    pub terms: Vec<Span>,
    /// Parallel to `Func::params`, the receiver first.
    pub params: Vec<ParamSource>,
    /// The objects `stack(..)` builds here, and every assignment to a local
    /// of a reference type, for src/middle/stack.rs.
    pub stack: Vec<StackSite>,
    pub assigned: Vec<Assigned>,
    /// The values that refer to an item of a flat collection, and what the program
    /// calls them ("`p`"), for src/middle/flat.rs. A later entry for the
    /// same value counts.
    pub items: Vec<(Value, String, Span)>,
    /// Nobody wrote it: a method that a type has through an embedded one, and
    /// all it does is call that.
    pub forwards: bool,
}

/// One object built in the frame.
#[derive(Debug, Clone)]
pub struct StackSite {
    pub val: Value,
    /// Its type, as the program writes it.
    pub shown: String,
    pub span: Span,
    /// How deep the block is that it ends with.
    pub depth: usize,
    /// It is moved into this at once, "a FlatList", and so does not end
    /// here: `push(f(x))`.
    pub moved: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct Assigned {
    pub val: Value,
    pub name: String,
    pub span: Span,
    /// How deep the block is that declares the local.
    pub depth: usize,
}

#[derive(Debug, Clone)]
pub struct ParamSource {
    /// As a diagnostic names it: "`xs` is a `const` parameter".
    pub name: String,
    pub span: Span,
    /// The object a method is called for: `const` belongs before the method.
    pub is_receiver: bool,
    /// The parameter does not say `const` and could: it is written in a
    /// function that is not generic, its type can change and owns no
    /// resource, and the body never assigns it. Whether the body changes
    /// what it leads to is for src/middle/views.rs to say.
    pub may_be_const: bool,
}

/// One `prim "c"`, as the emitter needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSig {
    /// The declared name without `__k_`, for trap messages.
    pub name: String,
    pub nonblocking: bool,
    /// `int` result (true) or `void`.
    pub returns_int: bool,
    /// One per `Inst::Call` argument, in order.
    pub params: Vec<NativeParam>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeParam {
    /// Passed as a 64-bit integer; `allowed` empty means any value.
    Scalar { name: String, allowed: Vec<i64> },
    /// Evaluated, never passed.
    Range { name: String },
    /// Passed as a pointer to element `lo` after `0 <= lo <= hi <= size`.
    Span {
        name: String,
        /// `Array<int>` (8-byte elements) rather than `bytes`.
        ints: bool,
        writes: bool,
        lo: NativeExpr,
        hi: NativeExpr,
    },
}

/// A span bound; `Param` indexes the call's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeExpr {
    Lit(i64),
    Param(usize),
    Add(Box<NativeExpr>, Box<NativeExpr>),
    Mul(Box<NativeExpr>, Box<NativeExpr>),
}

impl Module {
    /// Name each line's file: from `files` (module -> file, from the
    /// loader), else after the module itself, `net.http` as `net/http.m31`.
    pub fn name_site_files(&mut self, files: &std::collections::HashMap<String, String>) {
        for (i, (module, _)) in self.locs.iter_mut().enumerate() {
            if i == 0 {
                continue; // "?": no line at all
            }
            *module = match files.get(module.as_str()) {
                Some(f) => f.clone(),
                None if module.is_empty() => "main.m31".to_string(),
                None => format!("{}.m31", module.replace('.', "/")),
            };
        }
    }

    /// Check that no `IrTy::Val` has reached a position that needs an object.
    ///
    /// A value enum is the one shape in the IR that is neither a machine word
    /// nor an `Obj *` (docs/value-enums.md). Everywhere that *is* one of
    /// those -- a refcount operation, a runtime slot, an interface receiver --
    /// the lowering has to have demoted the type back to a boxed enum first.
    /// It does, by re-lowering (`lower::lower_program`); this is the check
    /// that says so, because a missed case here would be a silent miscompile
    /// -- a struct handed to something that will read it as a pointer -- and
    /// the C compiler would not catch all of them.
    ///
    /// It is a defect in the compiler if this ever fires, so it reports the
    /// instruction and panics rather than raising a diagnostic.
    ///
    /// It also checks that every reference has the type the place it goes to
    /// says it has (`verify_types`).
    pub fn verify(&self) {
        self.verify_types();
        let bad = |f: &Func, v: Value| matches!(f.ty_of(v), IrTy::Val(_));
        // A value enum carrying a reference is refcounted through it, and
        // is never stored inside anything (docs/value-enums.md §7).
        let counted = |f: &Func, v: Value| match f.ty_of(v) {
            IrTy::Val(t) => self.types[t as usize].holds_ref(),
            _ => false,
        };
        for f in &self.funcs {
            let ice = |what: &str, i: &Inst| -> ! {
                panic!(
                    "internal error: {what}, in `{}`: {}\n\
                     (see docs/value-enums.md; lower::lower_program decides \
                     which enums are values)",
                    f.name.replace('#', "."),
                    show_inst(i)
                )
            };
            for b in &f.blocks {
                for i in &b.insts {
                    match i {
                        // The refcount pass only ever touches `Ref`, and a
                        // value enum that holds one.
                        Inst::RcInc { val } | Inst::RcDec { val }
                            if bad(f, *val) && !counted(f, *val) =>
                        {
                            ice("a value enum reached a refcount operation", i)
                        }
                        // No field, payload or slot releases what it holds,
                        // so one that carries a reference is never put in one.
                        Inst::StoreField { val, .. } if counted(f, *val) => {
                            ice("a value enum holding a reference reached a field", i)
                        }
                        Inst::EnumPack { args, .. } if args.iter().any(|a| counted(f, *a)) => {
                            ice("a value enum holding a reference reached a payload", i)
                        }
                        Inst::EnumTake { obj, .. } | Inst::EnumClone { src: obj, .. }
                            if bad(f, *obj) =>
                        {
                            ice("a value enum reached an instruction for an object", i)
                        }
                        // The runtime's generic slot is one machine word, and
                        // every collection and channel argument rides in one.
                        Inst::Call { func, args, dst } if func.starts_with("rt_") => {
                            if args.iter().any(|a| bad(f, *a)) {
                                ice("a value enum reached a runtime call's argument", i);
                            }
                            if dst.is_some_and(|d| bad(f, d)) {
                                ice("a value enum reached a runtime call's result", i);
                            }
                        }
                        // A field of `Ref` shape holds a pointer. (An enum's
                        // payload is NOT in this list: a boxed enum has the
                        // same tag-and-union layout as a value one, so it can
                        // carry a value enum inline.)
                        Inst::StoreField { tid, idx, val, .. }
                            if self.types[*tid as usize].fields[*idx as usize]
                                .1
                                .is_managed()
                                && bad(f, *val) =>
                        {
                            ice("a value enum reached a reference-typed field", i)
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Check that a value's type is the type of the place it is put in, for
    /// every place. An object's header does not say what it is
    /// (runtime/rt.h), so a reference whose static type is wrong -- a struct
    /// given where its interface is wanted, with no `Inst::ToIface` between
    /// -- is released with another type's drop function. To C both are an
    /// `Obj *`, so nothing after this would notice.
    fn verify_types(&self) {
        let by_name: std::collections::HashMap<&str, &Func> =
            self.funcs.iter().map(|g| (g.name.as_str(), g)).collect();
        for f in &self.funcs {
            let check = |v: Value, want: IrTy, at: &dyn Fn() -> String| {
                let is = f.ty_of(v);
                if is != want {
                    panic!(
                        "internal error: {v} is a {is:?} where a {want:?} belongs, in `{}`: {}",
                        f.name.replace('#', "."),
                        at()
                    );
                }
            };
            for b in &f.blocks {
                for i in &b.insts {
                    let at = || show_inst(i);
                    for (v, want) in self.expected(f, &by_name, i) {
                        check(v, want, &at);
                    }
                }
                let at = || show_term(&b.term);
                let edge = |to: BlockId, args: &[Value]| {
                    for (a, p) in args.iter().zip(&f.block(to).params) {
                        check(*a, f.ty_of(*p), &at);
                    }
                };
                match &b.term {
                    Term::Jump { to, args } => edge(*to, args),
                    Term::Brif {
                        then,
                        then_args,
                        els,
                        els_args,
                        ..
                    } => {
                        edge(*then, then_args);
                        edge(*els, els_args);
                    }
                    Term::Ret { val: Some(v) } => {
                        check(*v, f.ret.expect("a function returning a value"), &at)
                    }
                    Term::Ret { val: None } => {}
                }
            }
        }
    }

    /// The values `i` reads or defines whose type something other than the
    /// value itself decides, with that type.
    fn expected(
        &self,
        f: &Func,
        by_name: &std::collections::HashMap<&str, &Func>,
        i: &Inst,
    ) -> Vec<(Value, IrTy)> {
        let field = |tid: u32, idx: u32| self.types[tid as usize].fields[idx as usize].1;
        let payload = |tid: u32, tag: u32, idx: usize| {
            self.types[tid as usize].variants[tag as usize].payload[idx]
        };
        match i {
            Inst::Call { dst, func, args } => {
                if let Some(g) = by_name.get(func.as_str()) {
                    let mut out: Vec<_> = args
                        .iter()
                        .zip(&g.params)
                        .map(|(a, p)| (*a, g.ty_of(*p)))
                        .collect();
                    if let (Some(d), Some(r)) = (dst, g.ret) {
                        out.push((*d, r));
                    }
                    return out;
                }
                // The runtime's collections: a slot holds the element type.
                let (Some(seq), Some(last)) = (args.first(), args.last()) else {
                    return Vec::new();
                };
                let IrTy::Ref(rt) = f.ty_of(*seq) else {
                    return Vec::new();
                };
                let func = known_call(func).map_or(func.as_str(), |(base, _)| base);
                match (func, rt) {
                    (
                        "rt_index_set" | "rt_index_set_at" | "rt_list_push" | "rt_list_insert"
                        | "rt_array_put" | "rt_chan_send",
                        Rt::Array(t) | Rt::List(t) | Rt::Chan(t),
                    ) => vec![(*last, field(t, 0))],
                    (
                        "rt_index_get" | "rt_list_pop" | "rt_list_remove_at" | "rt_chan_recv",
                        Rt::Array(t) | Rt::List(t) | Rt::Chan(t),
                    ) => dst.iter().map(|d| (*d, field(t, 0))).collect(),
                    (
                        "rt_flat_push" | "rt_flat_put" | "rt_flat_set",
                        Rt::FlatList(t) | Rt::FlatArray(t),
                    ) => vec![(*last, field(t, 0))],
                    ("rt_flat_at" | "rt_flat_pop", Rt::FlatList(t) | Rt::FlatArray(t)) => {
                        dst.iter().map(|d| (*d, field(t, 0))).collect()
                    }
                    ("rt_map_set", Rt::Map(t) | Rt::OrderedMap(t)) => {
                        vec![(args[1], field(t, 0)), (args[2], field(t, 1))]
                    }
                    ("rt_map_key_at", Rt::Map(t) | Rt::OrderedMap(t)) => {
                        dst.iter().map(|d| (*d, field(t, 0))).collect()
                    }
                    ("rt_map_val_at", Rt::Map(t) | Rt::OrderedMap(t)) => {
                        dst.iter().map(|d| (*d, field(t, 1))).collect()
                    }
                    ("rt_map_find", Rt::Map(t) | Rt::OrderedMap(t)) => {
                        vec![(args[1], field(t, 0))]
                    }
                    _ => Vec::new(),
                }
            }
            Inst::Spawn { func, args } => match by_name.get(func.as_str()) {
                Some(g) => args
                    .iter()
                    .zip(&g.params)
                    .map(|(a, p)| (*a, g.ty_of(*p)))
                    .collect(),
                None => Vec::new(),
            },
            Inst::LoadField { dst, obj, tid, idx } => {
                vec![(*obj, IrTy::Ref(Rt::User(*tid))), (*dst, field(*tid, *idx))]
            }
            Inst::StoreField { obj, tid, idx, val } => {
                vec![(*obj, IrTy::Ref(Rt::User(*tid))), (*val, field(*tid, *idx))]
            }
            Inst::EnumPack { tid, tag, args, .. } => args
                .iter()
                .enumerate()
                .map(|(k, a)| (*a, payload(*tid, *tag, k)))
                .collect(),
            Inst::EnumPayload {
                dst, tid, tag, idx, ..
            } => vec![(*dst, payload(*tid, *tag, *idx as usize))],
            _ => Vec::new(),
        }
    }
}

/// The runtime functions that build in an arena: `rt_list_new_in` is
/// `rt_list_new` with the arena's handle as an argument in front of the
/// others. The name without the `_in`, if `func` is one of them.
pub fn arena_call(func: &str) -> Option<&str> {
    let base = func.strip_suffix("_in")?;
    matches!(
        base,
        "rt_array_blank"
            | "rt_array_new"
            | "rt_bytes_fill"
            | "rt_bytes_new"
            | "rt_clone"
            | "rt_flat_array"
            | "rt_flat_new"
            | "rt_list_new"
            | "rt_list_repeat"
            | "rt_list_slice"
            | "rt_bytes_split"
            | "rt_bytes_substr"
            | "rt_bytes_trim"
            | "rt_map_new"
            | "rt_snapshot"
            | "rt_str_split"
            | "rt_str_substr"
            | "rt_str_trim"
    )
    .then_some(base)
}

/// The runtime functions that build in the frame of the function:
/// `rt_list_new_on` is `rt_list_new`, with the same arguments. The name
/// without the `_on`, if `func` is one of them.
pub fn stack_call(func: &str) -> Option<&str> {
    let base = func.strip_suffix("_on")?;
    matches!(
        base,
        "rt_array_blank"
            | "rt_array_new"
            | "rt_bytes_fill"
            | "rt_bytes_new"
            | "rt_clone"
            | "rt_flat_array"
            | "rt_flat_new"
            | "rt_list_new"
            | "rt_list_repeat"
            | "rt_map_new"
    )
    .then_some(base)
}

/// The runtime functions that build in a place the caller gave, which comes
/// in front of the other arguments: `rt_list_new_room`.
pub fn room_call(func: &str) -> Option<&str> {
    let base = func.strip_suffix("_room")?;
    let here = format!("{base}_on");
    stack_call(&here).is_some().then_some(base)
}

/// What the version of a function is called that builds its result in the
/// frame of its caller (src/middle/stack_calls.rs).
pub const IN_ROOM: &str = "$room";

/// What the version of a recursive function is called that checks neither
/// the stack nor what src/middle/bounded.rs proved.
pub const FAST: &str = "$fast";

/// The runtime function of a call, wherever it builds.
pub fn plain_call(func: &str) -> &str {
    (arena_call(func).or(stack_call(func)))
        .or(room_call(func))
        .unwrap_or(func)
}

/// The runtime function and the arguments of a call, without the arena or
/// the caller's place it may build in.
pub fn without_arena<'a>(func: &'a str, args: &'a [Value]) -> (&'a str, &'a [Value]) {
    match arena_call(func).or(room_call(func)) {
        Some(base) => (base, &args[1..]),
        None => (plain_call(func), args),
    }
}

/// A call of an accessor that src/middle/prove.rs showed some checks of to be
/// unnecessary: `rt_bytes_set_at_known_iv` is `rt_bytes_set_at` with an index
/// known to be in range (`i`) and a value known to be a byte (`v`); `m` is an
/// object known not to be locked. The accessor and the letters.
pub fn known_call(func: &str) -> Option<(&str, &str)> {
    func.split_once("_known_")
        .filter(|(base, _)| base.starts_with("rt_"))
}

/// Whether the emitted program makes the checks the compiler removed all the
/// same, each as an assertion about the compiler (runtime/rt.h, RT_PROVEN).
pub fn keep_checks() -> bool {
    std::env::var_os("M31C_KEEP_CHECKS").is_some_and(|v| v == "assert")
}

// ---- textual form, for -emit-ir and for debugging -----------------------

impl fmt::Display for Module {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for t in &self.types {
            let fs: Vec<String> = t
                .fields
                .iter()
                .map(|(n, ty)| format!("{n}: {ty:?}"))
                .collect();
            // Module-qualified names are interned with `#`, which cannot
            // appear in source. The dump shows the spelling a reader would
            // write instead.
            // An enum's shape is not in its fields -- it has none -- and
            // which representation it got is the one thing a reader of this
            // dump cannot work out for themselves, so say it.
            let variants: Vec<String> = t
                .variants
                .iter()
                .map(|v| {
                    if v.payload.is_empty() {
                        v.name.clone()
                    } else {
                        let ps: Vec<String> = v.payload.iter().map(|p| format!("{p:?}")).collect();
                        format!("{}({})", v.name, ps.join(", "))
                    }
                })
                .collect();
            let body = if t.is_enum {
                variants.join("; ")
            } else {
                fs.join(", ")
            };
            let kind = if t.is_value { "value enum" } else { "type" };
            writeln!(f, "{kind} {} {{ {body} }}", t.name.replace('#', "."))?;
        }
        if !self.types.is_empty() {
            writeln!(f)?;
        }
        for (i, s) in self.strings.iter().enumerate() {
            writeln!(f, "str{i} = {s:?}")?;
        }
        if !self.strings.is_empty() {
            writeln!(f)?;
        }
        for (i, k) in self.statics.iter().enumerate() {
            writeln!(f, "k{i} = {k:?}")?;
        }
        if !self.statics.is_empty() {
            writeln!(f)?;
        }
        for func in &self.funcs {
            write!(f, "{func}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Func {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let params: Vec<String> = self
            .params
            .iter()
            .map(|p| format!("{p}: {:?}", self.ty_of(*p)))
            .collect();
        let ret = match self.ret {
            Some(t) => format!(" -> {t:?}"),
            None => String::new(),
        };
        writeln!(
            f,
            "func {}({}){} {{",
            self.name.replace('#', "."),
            params.join(", "),
            ret
        )?;
        for b in &self.blocks {
            let bp: Vec<String> = b
                .params
                .iter()
                .map(|p| format!("{p}: {:?}", self.ty_of(*p)))
                .collect();
            if bp.is_empty() {
                writeln!(f, "{}:", b.id)?;
            } else {
                writeln!(f, "{}({}):", b.id, bp.join(", "))?;
            }
            for i in &b.insts {
                writeln!(f, "    {}", show_inst(i))?;
            }
            writeln!(f, "    {}", show_term(&b.term))?;
        }
        writeln!(f, "}}")
    }
}

fn args(vs: &[Value]) -> String {
    vs.iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn in_place(place: &Place) -> String {
    match place {
        Place::Heap => String::new(),
        Place::Arena(a) => format!(" in {a}"),
        Place::Stack => " on stack".to_string(),
        Place::Room(r) => format!(" at {r}"),
    }
}

fn show_inst(i: &Inst) -> String {
    match i {
        Inst::IConst { dst, val } => format!("{dst} = iconst {val}"),
        Inst::FConst { dst, val } => format!("{dst} = fconst {val:?}"),
        Inst::BConst { dst, val } => format!("{dst} = bconst {val}"),
        Inst::SConst { dst, idx } => format!("{dst} = sconst str{idx}"),
        Inst::KConst { dst, idx } => format!("{dst} = kconst k{idx}"),
        Inst::Arith { dst, op, lhs, rhs } => {
            let name = match op {
                ArithOp::Add => "iadd",
                ArithOp::Sub => "isub",
                ArithOp::Mul => "imul",
                ArithOp::Div => "idiv",
                ArithOp::Rem => "irem",
                ArithOp::And => "iand",
                ArithOp::Or => "ior",
                ArithOp::Xor => "ixor",
                ArithOp::Shl => "ishl",
                ArithOp::Shr => "ishr",
                ArithOp::WrapAdd => "wadd",
                ArithOp::WrapSub => "wsub",
                ArithOp::WrapMul => "wmul",
                ArithOp::UMulHigh => "umulh",
                ArithOp::Rotr32 => "rotr32",
                ArithOp::Rotl32 => "rotl32",
                ArithOp::Plain(p) => match p {
                    PlainOp::Add => "iadd.plain",
                    PlainOp::Sub => "isub.plain",
                    PlainOp::Mul => "imul.plain",
                    PlainOp::Div => "idiv.plain",
                    PlainOp::Rem => "irem.plain",
                    PlainOp::UDiv => "udiv.plain",
                    PlainOp::URem => "urem.plain",
                    PlainOp::Shl => "ishl.plain",
                    PlainOp::Shr => "ishr.plain",
                },
            };
            format!("{dst} = {name} {lhs}, {rhs}")
        }
        Inst::ICmp { dst, cmp, lhs, rhs } => {
            format!("{dst} = icmp {} {lhs}, {rhs}", cmp.c_op())
        }
        Inst::EnumPack {
            dst,
            tid,
            tag,
            args,
            place,
        } => {
            let a: Vec<String> = args.iter().map(|v| v.to_string()).collect();
            let at = in_place(place);
            format!("{dst} = enum T{tid}.{tag}({}){at}", a.join(", "))
        }
        Inst::ParseInto { ok, dst, func, src } => {
            format!("{ok}, {dst} = parse {func}({src})")
        }
        Inst::EnumTag { dst, obj, tid } => format!("{dst} = tag T{tid} {obj}"),
        Inst::EnumPayload {
            dst,
            obj,
            tid,
            tag,
            idx,
        } => format!("{dst} = payload T{tid} {obj}.{tag}.{idx}"),
        Inst::EnumTake { obj, tid, tag, idx } => format!("take T{tid} {obj}.{tag}.{idx}"),
        Inst::EnumClone {
            dst,
            src,
            tid,
            place,
        } => format!("{dst} = enum_clone T{tid} {src}{}", in_place(place)),
        Inst::Not { dst, src } => format!("{dst} = not {src}"),
        Inst::BitCount { dst, op, src } => format!("{dst} = {} {src}", op.name()),
        Inst::Simd { dst, op, args: a } => format!("{dst} = simd.{} {}", op.name(), args(a)),
        Inst::Call { dst, func, args: a } => match dst {
            Some(d) => format!("{d} = call {func}({})", args(a)),
            None => format!("call {func}({})", args(a)),
        },
        Inst::Alloc { dst, tid, place } => {
            format!("{dst} = alloc type{tid}{}", in_place(place))
        }
        Inst::LoadField { dst, obj, tid, idx } => {
            format!("{dst} = load {obj}.type{tid}[{idx}]")
        }
        Inst::StoreField { obj, tid, idx, val } => {
            format!("store {obj}.type{tid}[{idx}], {val}")
        }
        Inst::CallIface {
            dst,
            slot,
            name,
            args: a,
            ..
        } => match dst {
            Some(d) => format!("{d} = call_iface [{slot}]{name}({})", args(a)),
            None => format!("call_iface [{slot}]{name}({})", args(a)),
        },
        Inst::ToIface { dst, src } => format!("{dst} = iface {src}"),
        Inst::Spawn { func, args: a } => format!("spawn {func}({})", args(a)),
        Inst::RcInc { val } => format!("rc_inc {val}"),
        Inst::RcDec { val } => format!("rc_dec {val}"),
        Inst::StackEnd { vals, dead: false } => format!("stack_dying {}", args(vals)),
        Inst::StackEnd { vals, dead: true } => format!("stack_dead {}", args(vals)),
        Inst::Site { loc } => format!("site {loc}"),
    }
}

fn show_term(t: &Term) -> String {
    match t {
        Term::Jump { to, args: a } if a.is_empty() => format!("jump {to}"),
        Term::Jump { to, args: a } => format!("jump {to}({})", args(a)),
        Term::Brif {
            cond,
            then,
            then_args,
            els,
            els_args,
        } => {
            let ta = if then_args.is_empty() {
                String::new()
            } else {
                format!("({})", args(then_args))
            };
            let ea = if els_args.is_empty() {
                String::new()
            } else {
                format!("({})", args(els_args))
            };
            format!("brif {cond}, {then}{ta}, {els}{ea}")
        }
        Term::Ret { val: Some(v) } => format!("ret {v}"),
        Term::Ret { val: None } => "ret".to_string(),
    }
}
