# Ablation knob 'nostackcheck' (measurement only; see abl.h): rt_stack_check() becomes a no-op in every emitted function. Upper bound for F3.
. "$ROOT/bench/parity/ablate/_lib.sh"
ABLATE_CFLAGS="-I $ABL_DIR -DABL_NOSTACKCHECK"
ablate_emitted() { abl_include "$1"; }
