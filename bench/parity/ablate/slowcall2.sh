# Ablation knob 'slowcall2' (measurement only; see abl.h): two extra noipa calls per emitted function: the known slowdown parity-check.sh --selftest uses.
. "$ROOT/bench/parity/ablate/_lib.sh"
ABLATE_CFLAGS="-I $ABL_DIR -DABL_SLOWCALL2"
ablate_emitted() { abl_include "$1" && abl_enter "$1"; }
