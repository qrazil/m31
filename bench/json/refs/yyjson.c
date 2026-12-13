/* yyjson reference driver (immutable DOM, default flags: strict RFC 8259,
 * UTF-8 validated). Protocol in common.h. */
#include "common.h"
#include "yyjson.h"

static void walk(yyjson_val *v, checksum_t *c) {
    c->nodes++;
    switch (yyjson_get_type(v)) {
    case YYJSON_TYPE_NUM:
        if (yyjson_is_real(v))
            c->floatbits += double_bits(yyjson_get_real(v));
        else
            c->ints += (uint64_t)yyjson_get_sint(v);
        break;
    case YYJSON_TYPE_STR:
        c->strbytes += yyjson_get_len(v);
        break;
    case YYJSON_TYPE_ARR: {
        size_t i, max;
        yyjson_val *item;
        yyjson_arr_foreach(v, i, max, item) walk(item, c);
        break;
    }
    case YYJSON_TYPE_OBJ: {
        size_t i, max;
        yyjson_val *key, *item;
        yyjson_obj_foreach(v, i, max, key, item) {
            c->strbytes += yyjson_get_len(key);
            walk(item, c);
        }
        break;
    }
    default:
        break;
    }
}

static yyjson_doc *parse(const char *buf, size_t len) {
    yyjson_read_err err;
    yyjson_doc *doc = yyjson_read_opts((char *)buf, len, 0, NULL, &err);
    if (!doc) {
        fprintf(stderr, "yyjson: %s at %zu\n", err.msg, err.pos);
        exit(1);
    }
    return doc;
}

int main(int argc, char **argv) {
    if (argc < 3)
        return usage();
    size_t len;
    char *buf = read_file(argv[2], &len);
    if (!strcmp(argv[1], "--emit")) {
        yyjson_doc *doc = parse(buf, len);
        size_t n;
        char *out = yyjson_write(doc, 0, &n);
        fwrite(out, 1, n, stdout);
        putchar('\n');
        return 0;
    }
    if (strcmp(argv[1], "--bench") || argc < 4)
        return usage();
    int iters = atoi(argv[3]);
    checksum_t check = {0};
    yyjson_doc *first = parse(buf, len);
    walk(yyjson_doc_get_root(first), &check);
    yyjson_doc_free(first);
    print_check(&check);
    int64_t *tp = calloc(iters, 8), *tt = calloc(iters, 8), *tpt = calloc(iters, 8), *ts = calloc(iters, 8);
    uint64_t sink = 0;
    for (int i = 0; i < iters; i++) {
        int64_t t0 = now_ns();
        yyjson_doc *doc = parse(buf, len);
        int64_t t1 = now_ns();
        checksum_t c = {0};
        walk(yyjson_doc_get_root(doc), &c);
        int64_t t2 = now_ns();
        size_t n;
        char *out = yyjson_write(doc, 0, &n);
        int64_t t3 = now_ns();
        sink += c.nodes + n;
        free(out);
        yyjson_doc_free(doc);
        tp[i] = t1 - t0;
        tt[i] = t2 - t1;
        tpt[i] = t2 - t0;
        ts[i] = t3 - t2;
    }
    result("parse", tp, iters);
    result("traverse", tt, iters);
    result("parse_traverse", tpt, iters);
    result("stringify", ts, iters);
    printf("SINK %llu\n", (unsigned long long)sink);
    return 0;
}
