# Ablation knob 'nofrozen' (measurement only; see abl.h): rt_check_mutable removed from field stores and element stores. Upper bound for the frozen-check cost.
. "$ROOT/bench/parity/ablate/_lib.sh"
ABLATE_CFLAGS="-I $ABL_DIR -DABL_NOFROZEN"
ablate_emitted() { abl_include "$1"; }
