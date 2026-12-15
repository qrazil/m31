/* dyncall twin: the same two loops with hand-rolled vtables, the shape m31
 * compiles to -- an interface value is one pointer to an object whose
 * header points at a table of functions (the Java model, docs/types.md §4),
 * and a capturing lambda is an object holding its captures, dispatched the
 * same way. Objects are malloc'd one by one, as m31's are; the shapes are
 * picked by the same LCG, so gcc cannot devirtualize either loop.
 *
 * Not in the twin: m31's per-call stack probe, its overflow checks on
 * `*`, `+` and `/`, the bounds check on shapes[i] and ops[i & 3], and the
 * refcount traffic, if any, of reading an element into a temporary. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define SHAPES 1024
#define SHAPE_ROUNDS 100000
#define OP_CALLS 100000000
#define MASK 0xFFFFF

typedef struct Shape Shape;
typedef struct { int64_t (*area)(const Shape *); } ShapeVT;
struct Shape { const ShapeVT *vt; };

typedef struct { Shape hdr; int64_t side; } Square;
typedef struct { Shape hdr; int64_t width, height; } Rect;
typedef struct { Shape hdr; int64_t base, height; } Tri;

static int64_t square_area(const Shape *s) { const Square *q = (const Square *)s; return q->side * q->side; }
static int64_t rect_area(const Shape *s) { const Rect *r = (const Rect *)s; return r->width * r->height; }
static int64_t tri_area(const Shape *s) { const Tri *t = (const Tri *)s; return t->base * t->height / 2; }

static const ShapeVT SQUARE_VT = { square_area };
static const ShapeVT RECT_VT = { rect_area };
static const ShapeVT TRI_VT = { tri_area };

typedef struct Op Op;
typedef struct { int64_t (*apply)(const Op *, int64_t); } OpVT;
struct Op { const OpVT *vt; int64_t k; };   /* one captured int */

static int64_t op_add(const Op *o, int64_t x) { return (x + o->k) & MASK; }
static int64_t op_mul(const Op *o, int64_t x) { return (x * o->k) & MASK; }
static int64_t op_xor(const Op *o, int64_t x) { return x ^ o->k; }
static int64_t op_shr(const Op *o, int64_t x) { return (x >> 1) + o->k; }

static const OpVT ADD_VT = { op_add }, MUL_VT = { op_mul }, XOR_VT = { op_xor }, SHR_VT = { op_shr };

static Op *op_new(const OpVT *vt, int64_t k) {
    Op *o = malloc(sizeof *o);
    o->vt = vt;
    o->k = k;
    return o;
}

int main(void) {
    Shape **shapes = malloc(SHAPES * sizeof *shapes);
    int64_t state = 7;
    for (int64_t i = 0; i < SHAPES; i++) {
        state = (state * 1103515245 + 12345) & 0x7FFFFFFF;
        int64_t size = (state >> 8) % 100 + 1;
        int64_t kind = (state >> 16) % 3;
        if (kind == 0) {
            Square *q = malloc(sizeof *q);
            q->hdr.vt = &SQUARE_VT; q->side = size;
            shapes[i] = &q->hdr;
        } else if (kind == 1) {
            Rect *r = malloc(sizeof *r);
            r->hdr.vt = &RECT_VT; r->width = size; r->height = size + 3;
            shapes[i] = &r->hdr;
        } else {
            Tri *t = malloc(sizeof *t);
            t->hdr.vt = &TRI_VT; t->base = size; t->height = size + 5;
            shapes[i] = &t->hdr;
        }
    }

    int64_t area_sum = 0;
    for (int64_t round = 0; round < SHAPE_ROUNDS; round++)
        for (int64_t i = 0; i < SHAPES; i++)
            area_sum = area_sum + shapes[i]->vt->area(shapes[i]);
    printf("%lld\n", (long long)area_sum);

    Op *ops[4] = { op_new(&ADD_VT, 12345), op_new(&MUL_VT, 3), op_new(&XOR_VT, 0x5A5A5), op_new(&SHR_VT, 7) };
    int64_t x = 1;
    for (int64_t i = 0; i < OP_CALLS; i++) {
        Op *o = ops[i & 3];
        x = o->vt->apply(o, x);
    }
    printf("%lld\n", (long long)x);

    for (int64_t i = 0; i < SHAPES; i++) free(shapes[i]);
    free(shapes);
    for (int i = 0; i < 4; i++) free(ops[i]);
    return 0;
}
