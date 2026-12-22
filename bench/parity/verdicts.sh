#!/usr/bin/env bash
# Check that every parity workload over 1.10x is accounted for in
# docs/c-parity.md.
#
#   bench/parity/verdicts.sh [-l label] [--doc file]
#
# Reads the run files for `label` (default: `final` if a
# results/<date>-final[-HHMMSS].txt exists, else `baseline`), every file of
# the label oldest first, a later file's row replacing an earlier one's for
# the same workload (as report.sh does). Then, for every workload whose
# m31/C ratio is over 1.10x, it wants exactly one row in a table under the
# doc's "## Exceptions" or "## Remaining gaps" section (a table counts when
# its header has both a `workload` and a `status` column), with:
#   - a `workload` column naming it (backticks and ** are ignored);
#   - an `m31/C` column equal to the run's ratio, printed as %.2fx;
#   - a column whose header contains `share` (its ablation share of the
#     gap), holding at least one percentage;
#   - a `status` column starting with `permanent` or `pending`.
# A row whose output was not OK fails. A doc row for a workload that is at
# parity, or not in the runs, is reported as stale but does not fail.
# Prints one line per workload and exits 0 only if nothing is missing.
# Not heavy: reads files only. PARITY_RESULTS overrides the results
# directory.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
RES=${PARITY_RESULTS:-$ROOT/bench/parity/results}
DOC=$ROOT/docs/c-parity.md
label=""

while [ $# -gt 0 ]; do
    case $1 in
        -l) label=${2:?-l needs a label}; shift 2 ;;
        --doc) DOC=${2:?--doc needs a file}; shift 2 ;;
        -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
        *) echo "verdicts.sh: unknown argument $1" >&2; exit 2 ;;
    esac
done
[ -f "$DOC" ] || { echo "verdicts.sh: no $DOC" >&2; exit 2; }
if [ -z "$label" ]; then
    label=baseline
    ls "$RES" 2>/dev/null | grep -qE '^[0-9]{4}-[0-9]{2}-[0-9]{2}-final(-[0-9]{6})?\.txt$' && label=final
fi

exec python3 -I - "$RES" "$DOC" "$label" "$ROOT" <<'PY'
import os, re, sys

res, doc, label, root = sys.argv[1:5]
LIMIT = 1.10

def header_date(path):
    with open(path) as f:
        for line in f:
            if line.startswith('# date:'):
                return line.split(':', 1)[1].strip()
            if not line.startswith('#'):
                break
    return ''

pat = re.compile(r'^\d{4}-\d{2}-\d{2}-' + re.escape(label) + r'(-\d{6})?\.txt$')
files = sorted((os.path.join(res, f) for f in os.listdir(res) if pat.match(f)),
               key=lambda p: (header_date(p), p))
if not files:
    print('verdicts.sh: no results/<date>-%s*.txt in %s' % (label, res), file=sys.stderr)
    sys.exit(2)

rows = {}
for p in files:
    for line in open(p):
        if line.startswith('#') or not line.strip():
            continue
        a = line.split()
        ok = len(a) >= 12 and a[10] == 'OK'
        rows[a[0]] = dict(ratio=float(a[5]) if ok else None, verdict=a[11] if ok else 'FAILED')

def cells(line):
    return [c.strip() for c in line.strip().strip('|').split('|')]

def clean(c):
    return c.replace('`', '').replace('**', '').strip()

# Rows of every table in the two sections, keyed by workload.
doc_rows, section, head = {}, None, None
for n, line in enumerate(open(doc), 1):
    if line.startswith('## '):
        t = line[3:].strip()
        section = t if t in ('Exceptions', 'Remaining gaps') else None
        head = None
        continue
    if section is None:
        continue
    if not line.lstrip().startswith('|'):
        head = None
        continue
    c = cells(line)
    if head is None:
        head = [clean(x).lower() for x in c]
        continue
    if all(re.fullmatch(r':?-+:?', x) for x in c):
        continue
    if 'status' not in head:
        continue
    rec = dict(zip(head, c))
    w = clean(rec.get('workload', ''))
    if w:
        doc_rows.setdefault(w, []).append((section, n, rec))

def col(rec, want):
    for k, v in rec.items():
        if want(k):
            return v
    return None

fail = 0
print('label %s: %s' % (label, ', '.join(os.path.relpath(p, root) for p in files)))
for w in sorted(rows):
    r = rows[w]
    if r['ratio'] is None:
        print('FAIL    %-16s output not OK in the runs' % w); fail = 1; continue
    over = r['ratio'] > LIMIT
    got = doc_rows.get(w, [])
    if not over:
        print('PARITY  %-16s %.2fx%s' % (w, r['ratio'], '  (stale doc row: %s line %d)' % got[0][:2] if got else ''))
        continue
    if not got:
        print('MISSING %-16s %.2fx  no row under Exceptions or Remaining gaps' % (w, r['ratio'])); fail = 1; continue
    if len(got) > 1:
        print('FAIL    %-16s %.2fx  %d rows (lines %s); want one' % (w, r['ratio'], len(got), ', '.join(str(g[1]) for g in got))); fail = 1; continue
    sec, n, rec = got[0]
    errs = []
    want = '%.2fx' % r['ratio']
    rc = col(rec, lambda k: k == 'm31/c')
    if rc is None or clean(rc) != want:
        errs.append('m31/C is %r, the runs say %s' % (rc, want))
    sh = col(rec, lambda k: 'share' in k)
    if sh is None or not re.search(r'\d+%', sh):
        errs.append('no ablation share (a "share" column with a %)')
    st = col(rec, lambda k: k == 'status')
    if st is None or not re.match(r'(permanent|pending)\b', clean(st), re.I):
        errs.append('status %r is not permanent or pending' % st)
    if errs:
        print('FAIL    %-16s %.2fx  %s line %d: %s' % (w, r['ratio'], sec, n, '; '.join(errs))); fail = 1
    else:
        print('OK      %-16s %.2fx  %s (line %d): %s' % (w, r['ratio'], sec, n, clean(st)))
for w, got in sorted(doc_rows.items()):
    if w not in rows:
        print('STALE   %-16s doc row (%s line %d) has no run row' % (w, got[0][0], got[0][1]))
print('verdicts.sh: %s' % ('every workload over %.2fx is accounted for' % LIMIT if not fail else 'FAILED'))
sys.exit(fail)
PY
