# Ablation knob 'static-link' (measurement only): -static link of the m31 side (non-PIE fallback without libc.a).
# The m31 program is linked with -static, so libc calls (malloc, free, memcpy) are direct and no PLT or
# dynamic loader is involved. The C twin stays dynamic, as the reference.
#
# -static needs glibc's static archive (libc.a, Fedora package glibc-static).
# Without it this knob falls back to a non-PIE build (-fno-pie, -no-pie):
# absolute addressing for globals and TLS, still dynamically linked. The
# flags actually used are in the results header ("# ablate: ...").
if [ -n "$(${CC:-cc} -print-file-name=libc.a | grep /)" ] && [ -f "$(${CC:-cc} -print-file-name=libc.a)" ]; then
    ABLATE_LDFLAGS="-static"
else
    ABLATE_CFLAGS="-fno-pie"
    ABLATE_LDFLAGS="-no-pie"
fi
