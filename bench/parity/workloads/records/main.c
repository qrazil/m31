/* records twin: the same objects, each malloc'd and freed on its own, held
 * by an array of pointers that grows as m31's List does (8, then doubling).
 * The struct is what a C program would write: the three fields, no count. */
#include <stdio.h>
#include <stdlib.h>

#define RECORDS 1000000
#define ROUNDS 20

typedef struct {
    long id;
    long amount;
    long kind;
} Record;

static long run(long round) {
    Record **records = NULL;
    long len = 0, cap = 0;
    for (long i = 0; i < RECORDS; i++) {
        Record *r = malloc(sizeof *r);
        if (r == NULL) abort();
        r->id = i;
        r->amount = i * 7 + round;
        r->kind = i & 3;
        if (len == cap) {
            cap = cap == 0 ? 8 : cap * 2;
            records = realloc(records, (size_t)cap * sizeof *records);
            if (records == NULL) abort();
        }
        records[len++] = r;
    }
    long total = 0;
    for (long i = 0; i < len; i++) {
        if (records[i]->kind == 1) total += records[i]->amount;
    }
    for (long i = 0; i < len; i++) free(records[i]);
    free(records);
    return total;
}

int main(void) {
    long sum = 0;
    for (long round = 0; round < ROUNDS; round++) sum += run(round);
    printf("%ld\n", sum);
    return 0;
}
