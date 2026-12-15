/* trees twin: bench/trees/trees.c with 40 trees instead of 16, as in
 * main.m31, and one change -- a Leaf is NULL instead
 * of a malloc'd node. m31 never allocates a Leaf: a payload-free variant is
 * one immortal static object (the emitted `imm_..._v0`), so only Branches
 * are allocated, refcounted and freed. Allocating C leaves would give C
 * twice the malloc/free calls and make m31 look better than it is.
 *
 * So both programs allocate exactly the 2^depth - 1 branches per tree and
 * free them all; m31 frees each when its count reaches zero, C in release(). */
#include <stdio.h>
#include <stdlib.h>

typedef struct Tree { struct Tree *l, *r; } Tree;

static Tree *build(int depth) {
    if (depth == 0) return NULL;
    Tree *t = malloc(sizeof *t);
    t->l = build(depth - 1);
    t->r = build(depth - 1);
    return t;
}

static long check(Tree *t) {
    if (t == NULL) return 1;
    return 1 + check(t->l) + check(t->r);
}

static void release(Tree *t) {
    if (t == NULL) return;
    release(t->l);
    release(t->r);
    free(t);
}

int main(void) {
    long total = 0;
    for (int i = 0; i < 40; i++) {
        Tree *t = build(18);
        total += check(t);
        release(t);
    }
    printf("%ld\n", total);
    return 0;
}
