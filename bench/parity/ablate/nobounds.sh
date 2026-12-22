# Ablation knob 'nobounds' (measurement only; see abl.h): no index test in the inline array/list/bytes accessors. Upper bound for bounds-check elimination.
. "$ROOT/bench/parity/ablate/_lib.sh"
ABLATE_CFLAGS="-I $ABL_DIR -DABL_NOBOUNDS"
ablate_emitted() { abl_include "$1"; }
