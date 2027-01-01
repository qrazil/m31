/* The allocator for small blocks (runtime/alloc.c has the design).
 *
 * #included by rt.c, like greenthread.c, so no build line names it. What it
 * serves is the memory the runtime itself hands out and takes back: counted
 * objects, channels, and the buffers of List, Map, bytes and Chan, up to
 * RT_SMALL_MAX bytes each. Anything larger is glibc's (the C library's),
 * and so is everything that belongs to the scheduler, the reactor, heap
 * watch or C code outside the runtime. malloc itself is never replaced.
 *
 * A pointer does not say which of the two it came from, so whoever frees
 * has to know:
 *   - a buffer's owner knows its capacity, and passes the size
 *     (rt_buf_free, rt_buf_resize);
 *   - an object carries it in its header: `spare` is RT_SPARE_SMALL for a
 *     small block and 0 for one of glibc's (rt.c, obj_new and obj_free).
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

#define RT_SMALL_MAX 256

/* The RC_SPARE_SOURCE part (rt.h) of `spare` in an object that is a small
 * block. */
#define RT_SPARE_SMALL 1

/* Whether a block of `n` bytes is a small one. Nothing asks for 0 bytes. */
static inline bool rt_is_small(size_t n) {
    return !RT_ALLOC_GLIBC && n <= RT_SMALL_MAX;
}

/* What a size class holds, for heap watch. */
typedef struct {
    uint64_t held;   /* bytes of the pages it has */
    uint64_t unused; /* of those, bytes in no live block */
} RtMemUse;

#define RT_MEM_CLASSES (RT_SMALL_MAX / 8 + 1)

#endif
