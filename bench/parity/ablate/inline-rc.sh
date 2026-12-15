# Ablation knob 'inline-rc' (measurement only; see abl.h): rc_inc/rc_dec fast path (immortal test, count update) inlined; zero still calls rt.c. Upper bound for F2.
. "$ROOT/bench/parity/ablate/_lib.sh"
ABLATE_CFLAGS="-I $ABL_DIR -DABL_INLINE_RC"
ablate_emitted() { abl_include "$1"; }
