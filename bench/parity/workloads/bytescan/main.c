/* bytescan twin: the same 1 MiB of LCG text and the same 100 rounds of
 * line/word count, base64 encode into a preallocated buffer, decode back
 * and memcmp. Plain pointer indexing where m31 has bounds-checked byte_at
 * and bytes indexing; the encode table is a static char array where m31
 * reads a string constant with byte_at. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define SIZE 1048576
#define ROUNDS 100

static const char ALPHABET[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

static void scan(const uint8_t *text, int64_t n, int64_t out[2]) {
    int64_t lines = 0, words = 0;
    int in_word = 0;
    for (int64_t i = 0; i < n; i++) {
        int64_t c = text[i];
        if (c == '\n') lines = lines + 1;
        if (c == ' ' || c == '\n') {
            in_word = 0;
        } else if (!in_word) {
            in_word = 1;
            words = words + 1;
        }
    }
    out[0] = lines;
    out[1] = words;
}

static void encode(const uint8_t *text, int64_t n, uint8_t *out) {
    int64_t i = 0, o = 0;
    for (; i + 3 <= n; i += 3, o += 4) {
        int64_t v = ((int64_t)text[i] << 16) | ((int64_t)text[i + 1] << 8) | text[i + 2];
        out[o] = ALPHABET[(v >> 18) & 63];
        out[o + 1] = ALPHABET[(v >> 12) & 63];
        out[o + 2] = ALPHABET[(v >> 6) & 63];
        out[o + 3] = ALPHABET[v & 63];
    }
    int64_t rest = n - i;
    if (rest == 1) {
        int64_t v = (int64_t)text[i] << 16;
        out[o] = ALPHABET[(v >> 18) & 63];
        out[o + 1] = ALPHABET[(v >> 12) & 63];
        out[o + 2] = '=';
        out[o + 3] = '=';
    } else if (rest == 2) {
        int64_t v = ((int64_t)text[i] << 16) | ((int64_t)text[i + 1] << 8);
        out[o] = ALPHABET[(v >> 18) & 63];
        out[o + 1] = ALPHABET[(v >> 12) & 63];
        out[o + 2] = ALPHABET[(v >> 6) & 63];
        out[o + 3] = '=';
    }
}

static int64_t decode(const uint8_t *src, int64_t n, const int64_t *table, uint8_t *out) {
    int64_t o = 0;
    for (int64_t i = 0; i < n; i += 4) {
        int64_t v = (table[src[i]] << 18) | (table[src[i + 1]] << 12);
        out[o++] = (uint8_t)((v >> 16) & 255);
        if (src[i + 2] != '=') {
            v = v | (table[src[i + 2]] << 6);
            out[o++] = (uint8_t)((v >> 8) & 255);
            if (src[i + 3] != '=') {
                v = v | table[src[i + 3]];
                out[o++] = (uint8_t)(v & 255);
            }
        }
    }
    return o;
}

int main(void) {
    uint8_t *raw = malloc(SIZE);
    int64_t state = 4242;
    for (int64_t i = 0; i < SIZE; i++) {
        state = (state * 1103515245 + 12345) & 0x7FFFFFFF;
        int64_t r = (state >> 16) % 32;
        raw[i] = r == 0 ? '\n' : r < 6 ? ' ' : (uint8_t)('a' + r - 6);
    }
    /* m31's text is a separate str decoded from raw; so is this. */
    uint8_t *text = malloc(SIZE);
    memcpy(text, raw, SIZE);
    int64_t table[256] = { 0 };
    for (int64_t i = 0; i < 64; i++) table[(uint8_t)ALPHABET[i]] = i;

    int64_t enc_size = (SIZE + 2) / 3 * 4;
    uint8_t *encoded = calloc(enc_size, 1);
    uint8_t *decoded = calloc(SIZE, 1);
    int64_t counts[2], lines = 0, words = 0, sum = 0, good = 0;
    for (int64_t round = 0; round < ROUNDS; round++) {
        scan(text, SIZE, counts);
        lines = lines + counts[0];
        words = words + counts[1];
        encode(text, SIZE, encoded);
        sum = sum + encoded[round * 997 % enc_size];
        int64_t got = decode(encoded, enc_size, table, decoded);
        if (got == SIZE && memcmp(decoded, raw, SIZE) == 0) good = good + 1;
    }
    printf("%lld\n%lld\n%lld\n%lld\n%lld\n", (long long)lines, (long long)words,
           (long long)enc_size, (long long)sum, (long long)good);
    free(raw); free(text); free(encoded); free(decoded);
    return 0;
}
