/* The object header (runtime/rt.h, struct Obj): its size and where each part
 * of the word sits, and the trap when a count overflows.
 *
 *   header_test layout      checks, exit 0
 *   header_test overflow    must end in rt_trap */
#include <stdio.h>
#include <string.h>
#include "rt.h"

#define CHECK(c)                                                  \
    do {                                                          \
        if (!(c)) {                                               \
            fprintf(stderr, "line %d: %s\n", __LINE__, #c);       \
            return 1;                                             \
        }                                                         \
    } while (0)

static Str lit = { RT_STATIC_HDR(7, &rt_str_type), 2, "hi" };

static int layout(void) {
    /* The word, little-endian: count, flags, tag, spare. */
    Obj o;
    memset(&o, 0, sizeof o);
    o.rc = 0x80000001u;
    o.flags = 0xA5;
    o.tag = 0xC3;
    o.spare = 0xBEEF;
    uint64_t w;
    memcpy(&w, &o, sizeof w);
    CHECK(w == UINT64_C(0xBEEFC3A580000001));
    printf("sizeof(Obj) = %zu\n", sizeof(Obj));

    /* A static object is never counted, and reads as frozen. */
    CHECK(lit.hdr.tag == 7);
    CHECK(!rt_is_mutable(&lit.hdr));
    rc_inc(&lit.hdr);
    rc_dec(&lit.hdr, &rt_str_type);
    rc_dec(&lit.hdr, &rt_str_type);
    CHECK(lit.hdr.rc == 0);

    /* Counting leaves the other parts alone. */
    Obj *s = rt_int_to_str(12345);
    unsigned spare = s->spare; /* where its memory is from (alloc.h) */
    CHECK(s->rc == 1 && s->flags == 0 && s->tag == 0 && spare <= 1);
    s->tag = 0xFF;
    s->spare = 0xFFFF;
    for (int i = 0; i < 1000; i++) rc_inc(s);
    CHECK(s->rc == 1001 && s->flags == 0 && s->tag == 0xFF && s->spare == 0xFFFF);
    for (int i = 0; i < 1000; i++) rc_dec(s, &rt_str_type);
    CHECK(s->rc == 1);
    s->spare = (uint16_t)spare;
    rc_dec(s, &rt_str_type);
    return 0;
}

static int overflow(void) {
    Obj *s = rt_int_to_str(12345);
    s->rc = RC_OVERFLOW - 2;
    rc_inc(s); /* the largest count there is */
    CHECK(s->rc == RC_OVERFLOW - 1 && s->flags == 0);
    rc_inc(s);
    fprintf(stderr, "a count went past 2^31 - 1\n");
    return 1;
}

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "overflow") == 0) return overflow();
    return layout();
}
