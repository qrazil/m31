/* sha256 twin: the same plain FIPS 180-4 SHA-256 on uint32_t, where m31
 * keeps each word in an int masked to 32 bits. Same input (1 MiB of the same
 * LCG bytes), same block loop, same tail handling, same 150 rounds.
 *
 * The word representation is chosen with -DWORD= (c_variants):
 *
 *   u32     uint32_t words, rotate (x >> n) | (x << (32 - n)), which gcc
 *           turns into one ror. The primary twin.
 *   mask64  int64_t words kept in 0 .. 2^32-1, masked with & 0xFFFFFFFF
 *           after every add, and a rotate built from two shifts, an or and
 *           a mask: the shape m31 emits today, without m31's probe, shift
 *           range checks, overflow checks and bounds checks. Sizes what the
 *           missing u32 costs on its own (docs/decisions/parity-rotl32-u32.md).
 *   rot64   int64_t words masked after every add like mask64, but the
 *           rotate is a native 32-bit rotate of the low word: what an
 *           int method rotr32 would give with no new type.
 *
 * All three print the same digests.
 *
 *   main [path]   with a path, also write the 1 MiB input there, so
 *                 `sha256sum path` can be checked against line 1. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define SIZE 1048576
#define ROUNDS 150

static const uint32_t K[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
};

#define U32 1
#define MASK64 2
#define ROT64 3
#define CAT(a, b) a##b
#define WORD_ID(x) CAT(WORD_, x)
#define WORD_u32 U32
#define WORD_mask64 MASK64
#define WORD_rot64 ROT64
#ifndef WORD
#define WORD u32
#endif
#define W WORD_ID(WORD)

#if W == U32
typedef uint32_t word;
#define M(x) (x)
static word rotr(word x, int n) { return (x >> n) | (x << (32 - n)); }
#elif W == MASK64
typedef int64_t word;
#define M(x) ((x) & 0xFFFFFFFF)
static word rotr(word x, int n) { return M((x >> n) | (x << (32 - n))); }
#elif W == ROT64
typedef int64_t word;
#define M(x) ((x) & 0xFFFFFFFF)
static word rotr(word x, int n) { uint32_t v = (uint32_t)x; return (word)((v >> n) | (v << (32 - n))); }
#else
#error "WORD must be u32, mask64 or rot64"
#endif

static void compress(word *h, word *w, const uint8_t *src, int64_t off) {
    int t;
    for (t = 0; t < 16; t++) {
        int64_t p = off + 4 * t;
        w[t] = ((word)src[p] << 24) | ((word)src[p + 1] << 16) | ((word)src[p + 2] << 8) | src[p + 3];
    }
    for (; t < 64; t++) {
        word x = w[t - 15], y = w[t - 2];
        word s0 = rotr(x, 7) ^ rotr(x, 18) ^ (x >> 3);
        word s1 = rotr(y, 17) ^ rotr(y, 19) ^ (y >> 10);
        w[t] = M(w[t - 16] + s0 + w[t - 7] + s1);
    }
    word a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7];
    for (t = 0; t < 64; t++) {
        word big1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
        word ch = (e & f) ^ (M(~e) & g);
        word t1 = M(hh + big1 + ch + K[t] + w[t]);
        word big0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
        word maj = (a & b) ^ (a & c) ^ (b & c);
        word t2 = M(big0 + maj);
        hh = g; g = f; f = e; e = M(d + t1);
        d = c; c = b; b = a; a = M(t1 + t2);
    }
    h[0] = M(h[0] + a); h[1] = M(h[1] + b); h[2] = M(h[2] + c); h[3] = M(h[3] + d);
    h[4] = M(h[4] + e); h[5] = M(h[5] + f); h[6] = M(h[6] + g); h[7] = M(h[7] + hh);
}

static void sha256(const uint8_t *data, int64_t n, uint8_t digest[32]) {
    word h[8] = { 0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19 };
    word w[64];
    int64_t off = 0;
    for (; off + 64 <= n; off += 64) compress(h, w, data, off);
    int64_t rest = n - off;
    int64_t tail_size = rest >= 56 ? 128 : 64;
    uint8_t tail[128] = { 0 };
    for (int64_t i = 0; i < rest; i++) tail[i] = data[off + i];
    tail[rest] = 0x80;
    uint64_t bits = (uint64_t)n * 8;
    for (int i = 0; i < 8; i++) tail[tail_size - 1 - i] = (uint8_t)(bits >> (8 * i));
    compress(h, w, tail, 0);
    if (tail_size == 128) compress(h, w, tail, 64);
    for (int i = 0; i < 8; i++) {
        digest[4 * i] = (uint8_t)(h[i] >> 24);
        digest[4 * i + 1] = (uint8_t)(h[i] >> 16);
        digest[4 * i + 2] = (uint8_t)(h[i] >> 8);
        digest[4 * i + 3] = (uint8_t)h[i];
    }
}

static void print_hex(const uint8_t d[32]) {
    for (int i = 0; i < 32; i++) printf("%02x", d[i]);
    printf("\n");
}

int main(int argc, char **argv) {
    uint8_t *input = malloc(SIZE);
    int64_t state = 12345;
    for (int64_t i = 0; i < SIZE; i++) {
        state = (state * 1103515245 + 12345) & 0x7FFFFFFF;
        input[i] = (uint8_t)((state >> 16) & 255);
    }
    if (argc > 1) {
        FILE *f = fopen(argv[1], "wb");
        if (f == NULL || fwrite(input, 1, SIZE, f) != SIZE || fclose(f) != 0) {
            perror(argv[1]);
            return 1;
        }
    }
    uint8_t digest[32];
    sha256(input, SIZE, digest);
    print_hex(digest);
    for (int round = 0; round < ROUNDS; round++) {
        input[0] = (uint8_t)(round & 255);
        sha256(input, SIZE, digest);
    }
    print_hex(digest);
    free(input);
    return 0;
}
