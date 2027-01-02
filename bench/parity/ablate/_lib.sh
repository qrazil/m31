# Shared by the knob files in this directory; not a knob itself (ablate.sh
# --list skips names starting with _). Sourced by bench/parity/run.sh through
# a knob file, with $ROOT set to the repo root.
#
# A knob file sets ABLATE_CFLAGS / ABLATE_LDFLAGS and may define
# ablate_emitted <out.c>, which edits the tmp copy of the emitted C in place
# (see run.sh, "Ablation hook"). Every knob here is measurement only.
ABL_DIR=$ROOT/bench/parity/ablate

# abl_include <out.c>: put `#include "abl.h"` right after `#include "rt.h"`,
# so abl.h's overrides see rt.h and apply to everything the program emits.
abl_include() {
    grep -q '^#include "rt.h"$' "$1" || { echo "ablate: no #include \"rt.h\" line in $1" >&2; return 1; }
    sed -i 's|^#include "rt.h"$|#include "rt.h"\n#include "abl.h" /* bench/parity/ablate */|' "$1"
}

# abl_enter <out.c>: make `ABL_ENTER();` the first statement of every function
# of the program. m31c writes a comment in front of each.
abl_enter() {
    awk '/^\/\* stack: own / { next_body = 1 }
         { print }
         next_body && /\{$/ { print "    ABL_ENTER();"; next_body = 0 }' "$1" >"$1.abl"
    grep -q 'ABL_ENTER();' "$1.abl" || { echo "ablate: no function found in $1" >&2; return 1; }
    mv "$1.abl" "$1"
}
