/* points twin: an array of structs that grows by doubling, as the FlatList
 * does. A point is 16 bytes here and 24 in m31, which has a header in front
 * of each. Sums are checked for overflow in m31, so they are here too. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct { int64_t xpos, ypos; } Point;
typedef struct { Point *items; int64_t len, cap; } Points;

static int64_t add(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_add_overflow(a, b, &r)) abort();
    return r;
}

static int64_t sub(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_sub_overflow(a, b, &r)) abort();
    return r;
}

static void push(Points *p, Point x) {
    if (p->len == p->cap) {
        p->cap = p->cap == 0 ? 8 : p->cap * 2;
        p->items = realloc(p->items, (size_t)p->cap * sizeof(Point));
        if (p->items == NULL) abort();
    }
    p->items[p->len++] = x;
}

__attribute__((noinline)) static void move(Points *p, int64_t step) {
    for (int64_t i = 0; i < p->len; i++) {
        Point *at = &p->items[i];
        at->xpos = add(at->xpos, step);
        at->ypos ^= at->xpos;
    }
}

__attribute__((noinline)) static int64_t total(Points *p) {
    int64_t sum = 0;
    for (int64_t i = 0; i < p->len; i++) {
        sum = sub(add(sum, p->items[i].xpos), p->items[i].ypos);
    }
    return sum;
}

int main(void) {
    Points points = { NULL, 0, 0 };
    for (int64_t i = 0; i < 1000000; i++) push(&points, (Point){ i, i * 3 });
    int64_t sum = 0;
    for (int64_t round = 0; round < 200; round++) {
        move(&points, round);
        sum = add(sum, total(&points));
    }
    printf("%lld\n", (long long)sum);
    free(points.items);
    return 0;
}
