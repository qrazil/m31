/* stdlib_text: the benchmark repo's stdlib-text C twin, unchanged but for this line. */
/* stdlib-text in C: <string.h> (strtok_r, strstr, memcpy), <ctype.h>
 * (tolower) and <stdlib.h> (strtol). C has no join or replace, so those
 * are the usual hand-written loops over strstr and memcpy. */
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LINE_COUNT 900000
#define LCG_MOD 2147483647L
#define LCG_MUL 48271L
#define MODULUS 1000000007L

static long state = 42;
static long next(void) {
    state = state * LCG_MUL % LCG_MOD;
    return state;
}

/* Every occurrence of from in text replaced by to; caller frees. */
static char *replace(const char *text, const char *from, const char *to) {
    size_t from_len = strlen(from), to_len = strlen(to), count = 0;
    for (const char *p = text; (p = strstr(p, from)) != NULL; p += from_len) count++;
    char *out = malloc(strlen(text) + count * (to_len - from_len) + 1);
    char *o = out;
    const char *p = text, *hit;
    while ((hit = strstr(p, from)) != NULL) {
        memcpy(o, p, hit - p); o += hit - p;
        memcpy(o, to, to_len); o += to_len;
        p = hit + from_len;
    }
    strcpy(o, p);
    return out;
}

int main(void) {
    char vocab[1000][10];
    for (int w = 0; w < 1000; w++) {
        long size = 2 + next() % 8;
        for (long k = 0; k < size; k++) {
            long c = next() % 52;
            vocab[w][k] = (char)(c < 26 ? 97 + c : 65 + c - 26);
        }
        vocab[w][size] = '\0';
    }
    const char *seps[] = {" ", "  ", "\t", " \t "};

    long total_size = 0, number_sum = 0, hash = 0;
    char line[512], joined[512];
    char *words[16];
    for (long i = 0; i < LINE_COUNT; i++) {
        long tokens = 8 + next() % 8;
        size_t len = 0;
        for (long j = 0; j < tokens; j++) {
            if (j > 0) {
                const char *sep = seps[next() % 4];
                size_t n = strlen(sep);
                memcpy(line + len, sep, n); len += n;
            }
            if (next() % 5 == 0) {
                len += snprintf(line + len, sizeof line - len, "%ld", next() % 2000001 - 1000000);
            } else {
                const char *word = vocab[next() % 1000];
                size_t n = strlen(word);
                memcpy(line + len, word, n); len += n;
            }
        }
        line[len] = '\0';

        int nwords = 0;
        char *save;
        for (char *tok = strtok_r(line, " \t\n\r\f\v", &save); tok != NULL;
             tok = strtok_r(NULL, " \t\n\r\f\v", &save)) {
            words[nwords++] = tok;
        }
        size_t jl = 0;
        for (int k = 0; k < nwords; k++) {
            char *word = words[k];
            if (word[0] == '-' || isdigit((unsigned char)word[0])) {
                char *end;
                number_sum += strtol(word, &end, 10);
                if (*end != '\0') { fprintf(stderr, "not a number: %s\n", word); return 1; }
            }
            if (k > 0) joined[jl++] = ' ';
            size_t n = strlen(word);
            memcpy(joined + jl, word, n); jl += n;
        }
        joined[jl] = '\0';
        for (size_t k = 0; k < jl; k++) joined[k] = (char)tolower((unsigned char)joined[k]);
        char *replaced = replace(joined, "an", "<AN>");
        long count = 0;
        for (const char *p = replaced; (p = strstr(p, "e")) != NULL; p++) count++;
        long size = (long)strlen(replaced);
        total_size += size;
        hash = (hash * 31 + size * 1009 + count) % MODULUS;
        free(replaced);
    }
    printf("%ld %ld %ld\n", total_size, number_sum, hash);
    return 0;
}
