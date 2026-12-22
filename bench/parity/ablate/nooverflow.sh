# Ablation knob 'nooverflow' (measurement only; see abl.h): checked + - * wrap; / % keep only the divide-by-zero trap. Upper bound for overflow-check elimination.
. "$ROOT/bench/parity/ablate/_lib.sh"
ABLATE_CFLAGS="-I $ABL_DIR -DABL_NOOVERFLOW"
ablate_emitted() { abl_include "$1"; }
