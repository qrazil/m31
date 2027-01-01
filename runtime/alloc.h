/* The allocator (runtime/alloc.c has the design).
 *
 * #included by rt.c, like greenthread.c, so no build line names it. What it
 * serves is the memory the runtime itself hands out and takes back: counted
 * objects, channels, and the buffers of List, Map, bytes and Chan. What
 * belongs to the scheduler, the reactor, heap watch or C code outside the
 * runtime is glibc's (the C library's). malloc itself is never replaced.
 *
 * A block is one of three kinds, by its size, and a pointer does not say
 * which, so whoever frees has to know:
 *   - a buffer's owner knows its capacity, and passes the size
 *     (rt_buf_free, rt_buf_resize);
 *   - an object carries the kind in its header, in the low 8 bits of `spare`
 *     (rt.c, obj_new and obj_free). The high 8 bits are not the
 *     allocator's: it writes the field when it makes the object and only
 *     reads its own bits after that.
 *
 * The switch: -DRT_ALLOC_GLIBC=1 leaves everything to glibc. It is the
 * default under AddressSanitizer, whose own malloc poisons what is freed: a
 * free list would hide a use after free from it. */
#ifndef RT_ALLOC_H
#define RT_ALLOC_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifndef RT_ALLOC_GLIBC
#if defined(__SANITIZE_ADDRESS__)
#define RT_ALLOC_GLIBC 1
#elif defined(__has_feature)
#if __has_feature(address_sanitizer)
#define RT_ALLOC_GLIBC 1
#endif
#endif
#endif
#ifndef RT_ALLOC_GLIBC
#define RT_ALLOC_GLIBC 0
#endif

/* The kinds: small blocks in pages of 4 KB, middle ones in pages of 64 KB,
 * and large ones, each a mapping of its own. */
#define RT_SMALL_MAX 256
#define RT_MIDDLE_MAX 32768

/* Obj.spare & RT_SPARE_KIND. Values that are the allocator's alone. */
#define RT_SPARE_KIND   0xFFu
#define RT_SPARE_GLIBC  0
#define RT_SPARE_SMALL  1
#define RT_SPARE_MIDDLE 2
#define RT_SPARE_LARGE  3

/* The kind of a block of `n` bytes. Nothing asks for 0 bytes. */
static inline unsigned rt_mem_kind(size_t n) {
    if (RT_ALLOC_GLIBC) return RT_SPARE_GLIBC;
    return n <= RT_SMALL_MAX ? RT_SPARE_SMALL : n <= RT_MIDDLE_MAX ? RT_SPARE_MIDDLE : RT_SPARE_LARGE;
}

/* What a size class holds, for heap watch. src/tools/heapwatch.rs knows the
 * classes too: 0 is the spare pages, 1 to 32 are 8 bytes apart, 33 to 46 are
 * 384, 512, 768, 1024 and so on to 32768, and RT_MEM_LARGE is every large
 * block. */
typedef struct {
    uint64_t held;   /* bytes of the pages it has */
    uint64_t unused; /* of those, bytes in no live block */
} RtMemUse;

#define RT_MEM_CLASSES 47
#define RT_MEM_LARGE   RT_MEM_CLASSES
#define RT_MEM_USES    (RT_MEM_CLASSES + 1)

#endif
