# Ablation knob 'slowcall' (measurement only; see abl.h): one extra noipa call per emitted function: a known slowdown for testing the regression guard.
. "$ROOT/bench/parity/ablate/_lib.sh"
ABLATE_CFLAGS="-I $ABL_DIR -DABL_SLOWCALL"
ablate_emitted() { abl_include "$1" && abl_enter "$1"; }
