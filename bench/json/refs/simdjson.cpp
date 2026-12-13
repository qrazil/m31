// simdjson reference driver (runtime-dispatched kernel; the padded copy of the
// input is made once, and the parser is reused across iterations, which is
// how simdjson is meant to be used). Protocol in common.h, plus
//   --bench-od FILE ITERS   On-Demand: parse_traverse only (it has no DOM).
#include "common.h"
#include "simdjson.h"

using namespace simdjson;

static void walk(dom::element e, checksum_t *c) {
    c->nodes++;
    switch (e.type()) {
    case dom::element_type::ARRAY:
        for (dom::element item : dom::array(e))
            walk(item, c);
        break;
    case dom::element_type::OBJECT:
        for (dom::key_value_pair field : dom::object(e)) {
            c->strbytes += field.key.size();
            walk(field.value, c);
        }
        break;
    case dom::element_type::INT64:
        c->ints += (uint64_t)int64_t(e);
        break;
    case dom::element_type::UINT64:
        c->ints += uint64_t(e);
        break;
    case dom::element_type::DOUBLE:
        c->floatbits += double_bits(double(e));
        break;
    case dom::element_type::STRING:
        c->strbytes += std::string_view(e).size();
        break;
    default:
        break;
    }
}

static void walk_od(ondemand::value v, checksum_t *c) {
    c->nodes++;
    switch (v.type()) {
    case ondemand::json_type::array:
        for (auto item : v.get_array())
            walk_od(item.value(), c);
        break;
    case ondemand::json_type::object:
        for (auto field : v.get_object()) {
            c->strbytes += field.unescaped_key().value().size();
            walk_od(field.value(), c);
        }
        break;
    case ondemand::json_type::number: {
        ondemand::number n = v.get_number();
        if (n.is_int64())
            c->ints += (uint64_t)n.get_int64();
        else if (n.is_uint64())
            c->ints += n.get_uint64();
        else
            c->floatbits += double_bits(n.get_double());
        break;
    }
    case ondemand::json_type::string:
        c->strbytes += v.get_string().value().size();
        break;
    case ondemand::json_type::boolean:
        (void)v.get_bool().value();
        break;
    default:
        (void)v.is_null();
        break;
    }
}

static checksum_t od_once(ondemand::parser &p, const padded_string &json) {
    checksum_t c = {};
    ondemand::document doc = p.iterate(json);
    // A scalar document is not a value; every corpus file is a container.
    ondemand::value root = doc.get_value();
    walk_od(root, &c);
    return c;
}

int main(int argc, char **argv) {
    if (argc < 3)
        return usage();
    size_t len;
    char *buf = read_file(argv[2], &len);
    padded_string json(buf, len);
    if (!strcmp(argv[1], "--emit")) {
        dom::parser p;
        dom::element root = p.parse(json);
        std::string out = to_string(root);
        fwrite(out.data(), 1, out.size(), stdout);
        putchar('\n');
        return 0;
    }
    if (argc < 4)
        return usage();
    int iters = atoi(argv[3]);
    int64_t *tp = new int64_t[iters], *tt = new int64_t[iters], *tpt = new int64_t[iters], *ts = new int64_t[iters];
    uint64_t sink = 0;
    if (!strcmp(argv[1], "--bench-od")) {
        ondemand::parser p;
        checksum_t check = od_once(p, json);
        print_check(&check);
        for (int i = 0; i < iters; i++) {
            int64_t t0 = now_ns();
            checksum_t c = od_once(p, json);
            tpt[i] = now_ns() - t0;
            sink += c.nodes;
        }
        result("parse_traverse", tpt, iters);
        printf("SINK %llu\n", (unsigned long long)sink);
        return 0;
    }
    if (strcmp(argv[1], "--bench"))
        return usage();
    dom::parser p;
    checksum_t check = {};
    walk(p.parse(json), &check);
    print_check(&check);
    for (int i = 0; i < iters; i++) {
        int64_t t0 = now_ns();
        dom::element root = p.parse(json);
        int64_t t1 = now_ns();
        checksum_t c = {};
        walk(root, &c);
        int64_t t2 = now_ns();
        std::string out = to_string(root);
        int64_t t3 = now_ns();
        sink += c.nodes + out.size();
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
