/* Heap watch's word beside the header word (runtime/rt.h): a retain and a
 * release change the count and nothing else -- not a flag, and not the type
 * record, RC_HW_NOTE, the EPOCH field or RC_HW_SAMPLED in `hw` -- and so
 * does what a destructor's code sets the count with. Built with
 * -DRT_HEAPWATCH and run by runtime/tests/heapwatch_test.sh; prints "ok",
 * or what broke. */
#include "rt.h"

#include <stdio.h>

int main(void) {
    Obj *o = rt_int_to_str(12345);
    uint64_t hw = (o->hw & RT_HW_TY_MASK) | RC_HW_NOTE | (UINT64_C(40) << RC_EPOCH_SHIFT) |
                  RC_HW_SAMPLED;
    o->hw = hw;
    o->flags = RC_F_FROZEN;
    o->rc = 7;
    rc_inc(o);
    rc_dec(o, &rt_str_type);
    rc_dec(o, &rt_str_type);
    if (o->hw != hw || o->flags != RC_F_FROZEN || rt_rc_count(o) != 6) {
        printf("FAILED: a retain and two releases left %u, flags %x, hw %llx\n", o->rc, o->flags,
               (unsigned long long)o->hw);
        return 1;
    }
    rt_rc_set_count(o, 1);
    if (o->hw != hw || o->flags != RC_F_FROZEN || rt_rc_count(o) != 1) {
        printf("FAILED: rt_rc_set_count changed what is beside the count\n");
        return 1;
    }
    if (rt_hw_ty(o) != &rt_str_type) {
        printf("FAILED: the type record is not the one allocated with\n");
        return 1;
    }
    printf("ok\n");
    return 0;
}
