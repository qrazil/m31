//! `simd8x16`: the constructors and methods of the one vector type, and the
//! storage positions it is refused in (docs/simd-decision.md). Each call
//! becomes one `Inst::Simd`.

use super::{Lowerer, Val};
use crate::front::ast::*;
use crate::front::diag::{Diag, Span};
use crate::middle::ir::{Inst, IrTy, SimdOp};

impl Lowerer {
    /// `simd8x16.load(data, at)`, `.load_padded(data, at, fill)` and
    /// `.splat(value)`.
    pub(super) fn lower_simd_static(
        &mut self,
        ty: Ty,
        name: &str,
        args: &Args,
        span: Span,
    ) -> Result<Val, Diag> {
        let arity = match name {
            "load" => 2,
            "load_padded" => 3,
            "splat" => 1,
            _ => {
                return Err(Diag::new(
                    span,
                    format!(
                        "`{}` has no static method `{name}`; a vector is made \
                         by `load`, `load_padded` or `splat`",
                        vector_name(ty)
                    ),
                ))
            }
        };
        self.simd_arity(name, arity, args, span)?;
        if name == "splat" {
            let v = self.simd_lane_value(&args.pos[0])?;
            return Ok(self.simd_push(SimdOp::Splat, vec![v], ty, ty));
        }
        let data = self.lower_expr(&args.pos[0])?;
        let bytes = match self.underlying(data.ty) {
            Ty::Str => false,
            Ty::Bytes => true,
            _ => {
                return Err(Diag::new(
                    args.pos[0].span(),
                    format!(
                        "`{name}` loads from a `str` or a `bytes`, not {}",
                        self.a_ty(data.ty)
                    ),
                ))
            }
        };
        // Held across the other arguments, which may run code that drops the
        // last reference to it.
        let may_run = args.pos[1..].iter().any(|a| self.may_run_code(a, true));
        let data = self.hold(&args.pos[0], data, may_run);
        let at = self.arg_of(&args.pos[1], Ty::Int)?;
        let mut vals = vec![data.val(), at];
        let op = if name == "load" {
            SimdOp::Load { bytes }
        } else {
            vals.push(self.simd_lane_value(&args.pos[2])?);
            SimdOp::LoadPadded { bytes }
        };
        Ok(self.simd_push(op, vals, ty, ty))
    }

    /// The methods on a `simd8x16` value.
    pub(super) fn lower_simd_method(
        &mut self,
        o: &Val,
        m: &str,
        args: &Args,
        span: Span,
    ) -> Result<Val, Diag> {
        let ty = self.underlying(o.ty);
        let (op, arity, ret) = match m {
            "lane" => (SimdOp::Lane, 1, Ty::Int),
            "mask" => (SimdOp::Mask, 0, Ty::Int),
            "not" => (SimdOp::Not, 0, ty),
            "equal" => (SimdOp::Equal, 1, ty),
            "less_than" => (SimdOp::LessThan, 1, ty),
            "and" => (SimdOp::And, 1, ty),
            "or" => (SimdOp::Or, 1, ty),
            "xor" => (SimdOp::Xor, 1, ty),
            "and_not" => (SimdOp::AndNot, 1, ty),
            "lookup" => (SimdOp::Lookup, 1, ty),
            _ => {
                let name = vector_name(ty);
                return Err(Diag::new(span, format!("`{name}` has no method `{m}`")));
            }
        };
        self.simd_arity(m, arity, args, span)?;
        let mut vals = vec![o.val()];
        if arity == 1 {
            // A lookup table is always sixteen octets, whatever indexes it.
            let want = match op {
                SimdOp::Lane => Ty::Int,
                SimdOp::Lookup => Ty::Simd,
                _ => ty,
            };
            vals.push(self.arg_of(&args.pos[0], want)?);
        }
        Ok(self.simd_push(op, vals, ty, ret))
    }

    /// Refuse a vector where it would have to be stored. The positions that
    /// are types (fields, elements, type arguments) are refused during
    /// monomorphisation; these are the ones only an expression reaches.
    pub(super) fn refuse_simd_outside_locals(
        &self,
        ty: Ty,
        span: Span,
        what: &str,
    ) -> Result<(), Diag> {
        let ty = self.underlying(ty);
        if !ty.is_simd() {
            return Ok(());
        }
        Err(Diag::new(
            span,
            format!(
                "a `{}` cannot be {what}; it lives only in locals, parameters and \
                 return values. Keep its `mask()` or its lanes instead",
                vector_name(ty)
            ),
        ))
    }

    pub(super) fn simd_has_no_text(&self, span: Span) -> Diag {
        Diag::new(
            span,
            "a vector has no text form; print `lane(i)` or `mask()`",
        )
    }

    fn simd_arity(&self, name: &str, want: usize, args: &Args, span: Span) -> Result<(), Diag> {
        if args.pos.len() == want && args.named.is_empty() {
            return Ok(());
        }
        let takes = match want {
            0 => "no arguments",
            1 => "one argument",
            2 => "two arguments",
            _ => "three arguments",
        };
        Err(Diag::new(span, format!("`{name}` takes {takes}")))
    }

    /// An `int` that becomes a lane: a constant outside 0..255 is refused
    /// here, anything computed traps at run time.
    fn simd_lane_value(&mut self, e: &Expr) -> Result<crate::middle::ir::Value, Diag> {
        self.check_byte_literal(e)?;
        self.arg_of(e, Ty::Int)
    }

    fn simd_push(
        &mut self,
        op: SimdOp,
        args: Vec<crate::middle::ir::Value>,
        vector: Ty,
        ty: Ty,
    ) -> Val {
        let dst = self.new_val(match ty {
            Ty::Simd => IrTy::Simd,
            Ty::Simd32 => IrTy::Simd32,
            _ => IrTy::I64,
        });
        let wide = vector == Ty::Simd32;
        self.push(Inst::Simd {
            dst,
            op,
            args,
            wide,
        });
        Val::new(dst, ty, false)
    }
}

fn vector_name(ty: Ty) -> &'static str {
    if ty == Ty::Simd32 {
        "simd8x32"
    } else {
        "simd8x16"
    }
}
