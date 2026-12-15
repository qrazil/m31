# Ablation knob 'static-fns' (measurement only): every fn_* gets internal linkage (static). Upper bound for F1.
# Every fn_* that the emitted C declares or defines at column 0 becomes
# `static`, so gcc may inline it, clone it and drop its out-of-line copy.
# Nothing outside the TU names an fn_* (main() calls fn___main in the same
# file; the runtime calls the program only through pointers), so the build
# still links.
ablate_emitted() {
    sed -i -E '/^(static|typedef|extern|struct|union|enum|return|#)/! s/^([A-Za-z_][A-Za-z0-9_]* \**)(fn_[A-Za-z0-9_]+\()/static \1\2/' "$1"
}
