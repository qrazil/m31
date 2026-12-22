//! lib/math.m31 functions whose bodies become one CPU instruction.
//!
//! `math.sqrt`, `trunc`, `floor`, `ceil`, `round`, `fabs`, `copysign` and
//! `fma` are exactly rounded IEEE operations, like `/`: there is one right
//! answer and the CPU computes it in one instruction. Their m31 bodies give
//! the same bits and stay in lib/math.m31 as the specification, but in
//! software `sqrt` alone cost 54 ns against 2.2 ns
//! (docs/c-parity.md, S1). So when the lowerer reaches one of these
//! functions it does not lower the m31 body: the function becomes a single
//! call to the runtime helper named here, a `static inline` in
//! runtime/rt.h, which is the instruction (rt.h says which one on which
//! target, and why it is never libm). Callers are untouched: they still call
//! `fn_math_sqrt`, which the C compiler inlines, so `math.sqrt(x)` in a loop
//! is one `sqrtsd`, and the function still works as a value.
//!
//! Only the stdlib `math` module qualifies (module names are globally
//! unique, so a program cannot declare another one), only a plain function
//! (no receiver), and only with the exact signature below: a change to the
//! library that the table does not know about lowers the m31 body as before.
//! Everything else in lib/math.m31 is m31 and stays m31.
//!
//! With `M31C_MATH_SPEC` set in the compiler's environment, nothing is
//! replaced and the m31 bodies are compiled as written. That is a test hook,
//! like `M31C_FFITEST`: tests/math/test_ulp.sh builds its driver both ways
//! and requires the same bits, so the instructions are checked against the
//! specification and the specification against mpmath.

use crate::front::ast::{bare, Func, Ty};

/// (name in lib/math.m31, number of `float` parameters, runtime helper).
/// Each takes floats and returns a float.
const TABLE: &[(&str, usize, &str)] = &[
    ("sqrt", 1, "rt_fsqrt"),
    ("trunc", 1, "rt_ftrunc"),
    ("floor", 1, "rt_ffloor"),
    ("ceil", 1, "rt_fceil"),
    ("round", 1, "rt_fround"),
    ("fabs", 1, "rt_ffabs"),
    ("copysign", 2, "rt_fcopysign"),
    ("fma", 3, "rt_ffma"),
];

/// Whether `func` is one of the runtime helpers above: pure (it reads its
/// float arguments and nothing else, never allocates, never calls back).
pub fn is_math_builtin(func: &str) -> bool {
    TABLE.iter().any(|(_, _, helper)| *helper == func)
}

/// The runtime helper `f`'s body becomes, if it is one of the table's.
pub(super) fn math_builtin(f: &Func) -> Option<&'static str> {
    if f.module != "math" || f.recv.is_some() || f.is_prim || !f.tparams.is_empty() {
        return None;
    }
    if std::env::var_os("M31C_MATH_SPEC").is_some() {
        return None;
    }
    let name = bare(&f.name);
    let (_, arity, helper) = TABLE.iter().find(|(n, _, _)| *n == name)?;
    let floats =
        f.params.len() == *arity && f.params.iter().all(|p| p.ty == Ty::Float && !p.is_const);
    (floats && f.ret == Ty::Float).then_some(*helper)
}
