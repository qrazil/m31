# Ablation knob 'inline-strbyte' (measurement only; see abl.h): str.byte_at inlined (same bounds check) instead of a call into rt.c. Upper bound for an inline rt_str_byte_at.
. "$ROOT/bench/parity/ablate/_lib.sh"
ABLATE_CFLAGS="-I $ABL_DIR -DABL_INLINE_STRBYTE"
ablate_emitted() { abl_include "$1"; }
