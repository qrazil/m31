// RapidJSON reference driver: Document (DOM, not in situ), full-precision
// doubles and UTF-8 validation on, so it does the work the others do.
// Protocol in common.h.
#include "common.h"
#include "rapidjson/document.h"
#include "rapidjson/stringbuffer.h"
#include "rapidjson/writer.h"

using namespace rapidjson;

static const unsigned FLAGS = kParseFullPrecisionFlag | kParseValidateEncodingFlag;

static void walk(const Value &v, checksum_t *c) {
    c->nodes++;
    if (v.IsObject()) {
        for (auto m = v.MemberBegin(); m != v.MemberEnd(); ++m) {
            c->strbytes += m->name.GetStringLength();
            walk(m->value, c);
        }
    } else if (v.IsArray()) {
        for (auto &item : v.GetArray())
            walk(item, c);
    } else if (v.IsString()) {
        c->strbytes += v.GetStringLength();
    } else if (v.IsNumber()) {
        if (v.IsInt64())
            c->ints += (uint64_t)v.GetInt64();
        else if (v.IsUint64())
            c->ints += v.GetUint64();
        else
            c->floatbits += double_bits(v.GetDouble());
    }
}

static void parse(Document &doc, const char *buf, size_t len) {
    doc.Parse<FLAGS>(buf, len);
    if (doc.HasParseError()) {
        fprintf(stderr, "rapidjson: error %d at %zu\n", (int)doc.GetParseError(), doc.GetErrorOffset());
        exit(1);
    }
}

int main(int argc, char **argv) {
    if (argc < 3)
        return usage();
    size_t len;
    char *buf = read_file(argv[2], &len);
    if (!strcmp(argv[1], "--emit")) {
        Document doc;
        parse(doc, buf, len);
        StringBuffer sb;
        Writer<StringBuffer> w(sb);
        doc.Accept(w);
        fwrite(sb.GetString(), 1, sb.GetSize(), stdout);
        putchar('\n');
        return 0;
    }
    if (strcmp(argv[1], "--bench") || argc < 4)
        return usage();
    int iters = atoi(argv[3]);
    checksum_t check = {};
    {
        Document doc;
        parse(doc, buf, len);
        walk(doc, &check);
    }
    print_check(&check);
    int64_t *tp = new int64_t[iters], *tt = new int64_t[iters], *tpt = new int64_t[iters], *ts = new int64_t[iters];
    uint64_t sink = 0;
    for (int i = 0; i < iters; i++) {
        int64_t t0 = now_ns();
        Document *doc = new Document();
        parse(*doc, buf, len);
        int64_t t1 = now_ns();
        checksum_t c = {};
        walk(*doc, &c);
        int64_t t2 = now_ns();
        StringBuffer *sb = new StringBuffer();
        Writer<StringBuffer> w(*sb);
        doc->Accept(w);
        int64_t t3 = now_ns();
        sink += c.nodes + sb->GetSize();
        delete sb;
        delete doc;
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
