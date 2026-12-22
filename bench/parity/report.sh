#!/usr/bin/env bash
# Tables for docs/c-parity.md, generated from bench/parity/results/ only.
#
#   bench/parity/report.sh             the Scoreboard and Breakdown sections
#   bench/parity/report.sh --resopt    the Result and Option table
#   bench/parity/report.sh --fixes     the fix ranking table
#   bench/parity/report.sh --shares    each knob's share of every gap (the
#                                      Exceptions section's numbers)
#   bench/parity/report.sh --check     exit 1 unless docs/c-parity.md holds
#                                      all four outputs verbatim
#
# Which run is "the" run: `final` once a results/<date>-final[-HHMMSS].txt
# exists (M9: ablate.sh sweep -l final on the branch tip), else `baseline`
# (M2); PARITY_LABEL overrides. With `final`, the knob, cvariants and
# census inputs are the files dated at or after the first final file (the
# tip sweep), the Scoreboard gains before/after columns (before: the M2
# baseline, or for a workload M2 did not have, its *-s1-before or
# *-s2-before run), and --fixes stays the M2 decision table, read from the
# files dated before the first final file. PARITY_LABEL=baseline prints
# the M2 tables exactly as M2 did.
#
# Inputs, ordered by their "# date:" header (PARITY_RESULTS overrides the
# directory):
#   <date>-final[-HHMMSS].txt             run.sh -n 11 -l final --all
#   <date>-baseline[-HHMMSS].txt          run.sh -n 11 -l baseline --all
#                                         (run files: every file of a label is
#                                         read, oldest first, and a later
#                                         row replaces an earlier one for the
#                                         same workload, so a rerun of one
#                                         NOISY row is its own small file)
#   <date>-ablate-<knob>[-HHMMSS].txt     ablate.sh <knob> --all, one per knob
#   <date>-cvariants[-HHMMSS].txt         ablate.sh cvariants
#   <date>-census-counters.txt            ablate.sh census (counters.sh)
#   <date>-census-emitstat.tsv            ablate.sh census (emitstat.sh --tsv)
# A missing input leaves its columns as "n/a".
#
# Ablation win for knob k on workload w: 1 - ratio_k / ratio_base, where each
# ratio is m31_med / c_med from its own run (the C twin, never ablated, is
# the in-run control, so drift between runs cancels). It is an upper bound
# on what the matching fix can win. "Explained" adds up the positive
# per-knob reductions of the ratio (in units of C time) over the gap
# (ratio_base - 1); the knobs overlap, so the sum can pass 100%.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
RES=${PARITY_RESULTS:-$ROOT/bench/parity/results}
WL=${PARITY_WORKLOADS:-$ROOT/bench/parity/workloads}
DOC=$ROOT/docs/c-parity.md

mode=main
case ${1:-} in
    "") ;;
    --resopt) mode=resopt ;;
    --fixes) mode=fixes ;;
    --shares) mode=shares ;;
    --check) mode=check ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "report.sh: unknown argument $1" >&2; exit 2 ;;
esac

if [ $mode = check ]; then
    [ -f "$DOC" ] || { echo "report.sh: no $DOC" >&2; exit 1; }
    fail=0
    for m in "" --resopt --fixes --shares; do
        if ! python3 -I -c 'import sys; sys.exit(0 if open(sys.argv[1]).read() in open(sys.argv[2]).read() else 1)' \
                <("$0" $m) "$DOC"; then
            echo "report.sh: docs/c-parity.md does not contain report.sh ${m:-(default)} verbatim" >&2
            fail=1
        fi
    done
    [ $fail = 0 ] && echo "report.sh: docs/c-parity.md matches"
    exit $fail
fi

exec python3 -I - "$mode" "$RES" "$WL" "$ROOT" <<'PY'
import math, os, re, sys

mode, res, wl, root = sys.argv[1:5]

EXPLAIN = ['nostackcheck', 'static-fns', 'inline-rc', 'inline-strbyte', 'nooverflow', 'nobounds', 'nofrozen', 'static-link']
KNOBS = EXPLAIN + ['slowcall']

def header_date(path):
    with open(path) as f:
        for line in f:
            if line.startswith('# date:'):
                return line.split(':', 1)[1].strip()
            if not line.startswith('#'):
                break
    return ''

def matching(label, ext='txt'):
    """Every results file for `label`, oldest first by its "# date:" header."""
    pat = re.compile(r'^\d{4}-\d{2}-\d{2}-' + re.escape(label) + r'(-\d{6})?\.' + ext + '$')
    cands = [os.path.join(res, f) for f in os.listdir(res) if pat.match(f)] if os.path.isdir(res) else []
    return sorted(cands, key=lambda p: (header_date(p), p))

def window(paths, since='', until=''):
    """The paths whose "# date:" is >= since and (if until) < until."""
    return [p for p in paths if header_date(p) >= since and (not until or header_date(p) < until)]

def newest(label, ext='txt', since='', until=''):
    c = window(matching(label, ext), since, until)
    return c[-1] if c else None

def runfile(label, keep='', since='', until=''):
    """Rows of every run file for `label`, a later file's row replacing an
    earlier one's for the same workload (a rerun of a NOISY row, say). Only
    rows whose name starts with `keep` are read.
    Returns (the files that supplied a row, {workload: row or None})."""
    rows, src = {}, {}
    for p in window(matching(label), since, until):
        for line in open(p):
            if line.startswith('#') or not line.strip():
                continue
            a = line.split()
            if not a[0].startswith(keep):
                continue
            src[a[0]] = p
            if len(a) < 12 or a[10] != 'OK':
                rows[a[0]] = None
                continue
            rows[a[0]] = dict(m=float(a[1]), mmin=float(a[2]), c=float(a[3]), cmin=float(a[4]),
                              ratio=float(a[5]), spread=float(a[6]), mrss=a[7], crss=a[8],
                              load=a[9], verdict=a[11])
    files = sorted(set(src.values()), key=lambda p: (header_date(p), p))
    return files, rows

label = os.environ.get('PARITY_LABEL') or ('final' if matching('final') else 'baseline')
final_p = matching('final')
cut = header_date(final_p[0]) if final_p else ''
# The tip sweep's inputs (final), or the M2 ones (baseline): split at the
# first final file's date.
since, until = (cut, '') if label != 'baseline' else ('', cut)
base_p, base = runfile(label)
knob = {k: runfile('ablate-' + k, since=since, until=until) for k in KNOBS}
# The Result and Option table is about the resopt_* twins; other workloads'
# variants (sha256's word representations) are cited by their own docs.
cv_p, cv = runfile('cvariants', keep='resopt_', since=since, until=until)
# --fixes is the M2 decision table whatever the label.
m2_p, m2 = runfile('baseline')
m2knob = {k: runfile('ablate-' + k, until=cut) for k in KNOBS}
m2cv = runfile('cvariants', keep='resopt_', until=cut)[1]
# Before columns: M2's baseline, else the run before the S1/S2 fix that
# added the workload.
BEFORE = [('M2', m2_p, m2)] + [(tag, *runfile(l)) for tag, l in (('S1', 's1-before'), ('S2', 's2-before'))]

cnt_p = newest('census-counters', since=since, until=until)
cnt = {}
if cnt_p:
    for line in open(cnt_p):
        if line.startswith('#') or not line.strip():
            continue
        a = line.split()
        cnt[a[0]] = dict(zip(['rc_inc', 'rc_dec', 'alloc', 'free', 'stack', 'live'], a[1:7]))

es_p = newest('census-emitstat', 'tsv', since=since, until=until)
es = {}
if es_p:
    for line in open(es_p):
        if line.startswith('#') or not line.strip():
            continue
        w, fn, sym, n = line.rstrip('\n').split('\t')
        es.setdefault(w, {})[(fn, sym)] = int(n)

names = sorted(base) if base else []

def rel(p):
    if isinstance(p, list):
        return ' + '.join(rel(x) for x in p) if p else 'missing'
    return os.path.relpath(p, root) if p else 'missing'

def ratio(r):
    return '%.2fx' % r

def win(w, k, base=base, knob=knob):
    b = base.get(w)
    r = knob[k][1].get(w)
    if not b or not r:
        return None
    return (1 - r['ratio'] / b['ratio']) * 100

def pct(v):
    return 'n/a' if v is None else '%+.0f%%' % v if abs(v) >= 0.5 else '0%'

def big(v):
    if v in (None, '', 'n/a'):
        return 'n/a'
    v = int(v)
    if v >= 10**9: return '%.2fG' % (v / 1e9)
    if v >= 10**6: return '%.1fM' % (v / 1e6)
    if v >= 10**4: return '%.0fk' % (v / 1e3)
    return str(v)

def geomean(xs):
    xs = [x for x in xs if x and x > 0]
    return math.exp(sum(math.log(x) for x in xs) / len(xs)) if xs else None

def ops(w):
    w = w.split('.')[0]
    try:
        m = re.search(r'^const int CALLS = (\d+);', open(os.path.join(wl, w, 'main.m31')).read(), re.M)
        return int(m.group(1)) if m else None
    except OSError:
        return None

def main():
    out = []
    P = out.append
    P('## Scoreboard')
    P('')
    P('Generated by `bench/parity/report.sh` from `%s` (a later file\'s row replaces' % rel(base_p).replace(' + ', '` + `'))
    P('an earlier one\'s for the same workload). CPU time is the median user+sys')
    P('of the timed runs (m31 and C alternating, pinned to one core). PARITY means m31/C <= 1.10x;')
    P('NOISY means one side\'s interquartile range was over 10% of its median.')
    if label == 'baseline':
        P('')
        P('| workload | m31 (s) | C (s) | m31/C | spread | load | verdict |')
        P('|---|---:|---:|---:|---:|---:|---|')
        for w in names:
            b = base[w]
            if not b:
                P('| %s | - | - | - | - | - | FAILED |' % w); continue
            P('| %s | %.4f | %.4f | %s | %.1f%% | %s | %s |' % (w, b['m'], b['c'], ratio(b['ratio']), b['spread'], b['load'], b['verdict']))
        g = geomean([base[w]['ratio'] for w in names if base[w]])
        if g:
            npar = sum(1 for w in names if base[w] and base[w]['ratio'] <= 1.10)
            P('| **geometric mean** | | | **%s** | | | %d of %d at parity |' % (ratio(g), npar, len(names)))
    else:
        bef = {}
        for tag, ps, rows in BEFORE:
            for w, r in rows.items():
                if r and w not in bef:
                    bef[w] = (tag, r['ratio'])
        P('"before" is m31/C before the fixes: M2\'s baseline (`%s`), or for a' % rel(m2_p).replace(' + ', '` + `'))
        P('workload M2 did not have, the run before the S1 or S2 fix that added it (`%s`). "change" is' %
          '`, `'.join(rel(ps) for tag, ps, rows in BEFORE[1:]))
        P('after / before - 1: negative means m31 moved closer to C. The C twins also drift between')
        P('the two dates, so a change of a few percent is not a measured effect of the fixes.')
        P('')
        P('| workload | before m31/C | from | m31 (s) | C (s) | after m31/C | change | spread | load | verdict |')
        P('|---|---:|---|---:|---:|---:|---:|---:|---:|---|')
        for w in names:
            b = base[w]
            t, r0 = bef.get(w, ('-', None))
            r0s = ratio(r0) if r0 else '-'
            if not b:
                P('| %s | %s | %s | - | - | - | - | - | - | FAILED |' % (w, r0s, t)); continue
            ch = pct((b['ratio'] / r0 - 1) * 100) if r0 else '-'
            P('| %s | %s | %s | %.4f | %.4f | %s | %s | %.1f%% | %s | %s |' % (
                w, r0s, t, b['m'], b['c'], ratio(b['ratio']), ch, b['spread'], b['load'], b['verdict']))
        ok = [w for w in names if base[w]]
        g = geomean([base[w]['ratio'] for w in ok])
        if g:
            npar = sum(1 for w in ok if base[w]['ratio'] <= 1.10)
            both = [w for w in ok if w in bef]
            g0, g1 = geomean([bef[w][1] for w in both]), geomean([base[w]['ratio'] for w in both])
            P('| **geometric mean** | **%s** | | | | **%s** | %s | | | %d of %d at parity |' % (
                ratio(g0), ratio(g1), pct((g1 / g0 - 1) * 100), npar, len(names)))
    P('')
    P('## Breakdown')
    P('')
    P('### Static and dynamic census')
    P('')
    P('Static: call sites in the emitted C, whole program including the stdlib it pulls in')
    P('(`bench/parity/emitstat.sh`, `%s`). "ext calls" are calls to `fn_*` functions' % rel(es_p))
    P('with external linkage. Dynamic: calls counted at run time by the `RT_COUNT_OPS` build')
    P('(`bench/parity/counters.sh`, `%s`); `rc_live` is objects still live at exit.' % rel(cnt_p))
    P('')
    P('| workload | probe sites | rc_inc sites | rc_dec sites | alloc sites | ext calls | .text m31/C (B) | probes run | rc_inc run | rc_dec run | allocs run | rc_live |')
    P('|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|')
    for w in names:
        e = es.get(w, {})
        def s(sym):
            v = e.get(('@total', sym))
            return 'n/a' if v is None else str(v)
        tm, tc = e.get(('@text', 'm31')), e.get(('@text', 'c'))
        text = '%d / %d' % (tm, tc) if tm is not None and tc is not None else 'n/a'
        c = cnt.get(w, {})
        P('| %s | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s |' % (
            w, s('rt_stack_check'), s('rc_inc'), s('rc_dec'), s('rt_alloc'), s('fn_ext'), text,
            big(c.get('stack')), big(c.get('rc_inc')), big(c.get('rc_dec')), big(c.get('alloc')), c.get('live', 'n/a')))
    P('')
    P('### Ablation: share of the gap per knob (upper bounds)')
    P('')
    P('Each knob removes one overhead from a tmp copy of the emitted C (`bench/parity/ablate.sh`,')
    P('`bench/parity/ablate/`); the C twin is never changed. A cell is the m31/C ratio\'s change,')
    P('1 - ratio_knob / ratio_base: +20% means the knob made m31 20% faster relative to C. It is an')
    P('UPPER BOUND on the matching fix, not a promise. Changes within a few percent are noise')
    P('(the runs\' spread is in the files). "explained" adds the positive reductions of the ratio,')
    P('in units of C time, over the gap (ratio - 1); the knobs overlap, so it can pass 100%.')
    P('"unexplained" is what no knob accounts for. PARITY rows have no gap to explain.')
    P('')
    P('Files: ' + ', '.join('`%s`' % rel(knob[k][0]).replace(' + ', '` + `') for k in KNOBS) + '.')
    P('')
    P('| workload | m31/C | ' + ' | '.join(KNOBS) + ' | explained | unexplained |')
    P('|---|---:|' + '---:|' * len(KNOBS) + '---:|---:|')
    for w in names:
        b = base[w]
        if not b:
            continue
        cells = [pct(win(w, k)) for k in KNOBS]
        gap = b['ratio'] - 1
        if b['ratio'] <= 1.10:
            ex, un = '-', '-'
        else:
            red = 0.0
            for k in EXPLAIN:
                r = knob[k][1].get(w)
                if r:
                    red += max(0.0, b['ratio'] - r['ratio'])
            e = red / gap * 100
            ex = '%.0f%%' % e
            un = '%.0f%%' % (100 - e) if e < 100 else '0% (knobs overlap)'
        P('| %s | %s | %s | %s | %s |' % (w, ratio(b['ratio']), ' | '.join(cells), ex, un))
    gm = []
    for k in KNOBS:
        xs = [knob[k][1][w]['ratio'] / base[w]['ratio'] for w in names
              if base[w] and knob[k][1].get(w)]
        g = geomean(xs)
        gm.append('n/a' if g is None else pct((1 - g) * 100))
    P('| **geometric mean** | | ' + ' | '.join(gm) + ' | | |')
    P('')   # the section ends with a blank line, as it does in the doc
    return out

def resopt():
    out = []
    P = out.append
    ws = ['resopt_opt_int', 'resopt_res16', 'resopt_res32', 'resopt_opt_str']
    P('m31 against the primary C twin, from `%s`; allocations and refcount calls per' % rel(base_p).replace(' + ', '` + `'))
    P('operation from `%s` (all of the program\'s calls over the loop\'s operations, so' % rel(cnt_p))
    P('setup adds a little). ns/op is the median CPU time over the operations.')
    P('')
    P('| workload | ops | m31 ns/op | C ns/op | m31/C | allocs/op | rc_inc/op | rc_dec/op |')
    P('|---|---:|---:|---:|---:|---:|---:|---:|')
    for w in ws:
        b = base.get(w); n = ops(w); c = cnt.get(w, {})
        if not b or not n:
            P('| %s | n/a | n/a | n/a | n/a | n/a | n/a | n/a |' % w); continue
        per = lambda k: ('%.2f' % (int(c[k]) / n)) if k in c else 'n/a'
        P('| %s | %d | %.2f | %.2f | %s | %s | %s | %s |' % (
            w, n, b['m'] / n * 1e9, b['c'] / n * 1e9, ratio(b['ratio']), per('alloc'), per('rc_inc'), per('rc_dec')))
    P('')
    P('C layouts and inlining, each `c_variants` line timed as its own twin against the same m31')
    P('program in one run (`%s`). For resopt_res32 the nested32 -> merged24 change is' % rel(cv_p).replace(' + ', '` + `'))
    P('the upper bound for F4 (tag merge); flat16 needs narrower ints and is a bound only.')
    P('')
    P('| variant | C ns/op | m31 ns/op (same run) | m31/C | C vs primary |')
    P('|---|---:|---:|---:|---:|')
    prim = {}
    for name in sorted(cv):
        w = name.split('.')[0]
        r = cv[name]
        if r and (name.endswith('.nested32') or name.endswith('.inline0')):
            prim[w] = r['c']
    for name in sorted(cv):
        r = cv[name]; n = ops(name); w = name.split('.')[0]
        if not r or not n:
            P('| %s | n/a | n/a | n/a | n/a |' % name); continue
        d = '%+.1f%%' % ((r['c'] / prim[w] - 1) * 100) if w in prim else 'n/a'
        P('| %s | %.2f | %.2f | %s | %s |' % (name, r['c'] / n * 1e9, r['m'] / n * 1e9, ratio(r['ratio']), d))
    return out

FIXES = [
    ('F1', 'internal linkage for fn_*', 'static-fns', 'none (plan: no approval)'),
    ('F2', 'inline RC fast path', 'inline-rc', 'owner-approved (Q3), design-law change'),
    ('F3', 'leaf stack-probe elision', 'nostackcheck', 'owner-approved (Q3)'),
    ('C1', 'inline str.byte_at (rt.h accessor)', 'inline-strbyte', 'not pre-approved: new runtime change, needs the owner; JSON plan J7 plans the same move'),
    ('L1', 'overflow-check elimination (range analysis)', 'nooverflow', 'compiler pass, JSON plan JF2; docs only'),
    ('L2', 'bounds-check elimination', 'nobounds', 'compiler pass, JSON plan JF2; docs only'),
    ('L3', 'frozen-check hoisting', 'nofrozen', 'compiler pass (hoist.rs), future run; docs only'),
    ('L4', 'static linking', 'static-link', 'build-mode; docs only'),
]

def fixes():
    out = []
    P = out.append
    P('| fix | what | knob | geomean win (13) | best win | workloads >= 10% | approval | decision |')
    P('|---|---|---|---:|---|---|---|---|')
    base, knob, cv = m2, m2knob, m2cv
    for fid, what, k, appr in FIXES:
        ws = [w for w in sorted(base) if base[w] and knob[k][1].get(w)]
        g = geomean([knob[k][1][w]['ratio'] / base[w]['ratio'] for w in ws])
        wins = sorted(((win(w, k, base, knob), w) for w in ws), reverse=True)
        best = '%s %s' % (pct(wins[0][0]), wins[0][1]) if wins else 'n/a'
        hit = [w for v, w in wins if v is not None and v >= 10]
        if fid.startswith('F'):
            dec = 'GO' if len(hit) >= 2 else 'EXCEPTION (Q3: < 2 workloads >= 10%)'
        elif fid.startswith('C'):
            dec = 'ASK OWNER (%s the Q3 bar: >= 10%% on >= 2 workloads)' % ('meets' if len(hit) >= 2 else 'below')
        else:
            dec = 'EXCEPTION (build mode)' if fid == 'L4' else 'EXCEPTION (docs/decisions/parity-bce-overflow.md)'
        P('| %s | %s | %s | %s | %s | %s | %s | %s |' % (
            fid, what, k, 'n/a' if g is None else pct((1 - g) * 100), best, ', '.join(hit) or 'none', appr, dec))
    # F4: the C-side layout delta on resopt_res32.
    a, m = cv.get('resopt_res32.nested32'), cv.get('resopt_res32.merged24')
    if a and m:
        cw = (1 - m['c'] / a['c']) * 100
        mw = (a['c'] - m['c']) / a['m'] * 100
        dec = 'GO' if cw >= 10 else 'EXCEPTION (Q3: C-side delta < 10%)'
        P('| F4 | Result/Option nested tag merge | C nested32 -> merged24 | n/a | %s C-side (%s of m31 time) resopt_res32 | %s | owner-approved (Q3) | %s |' % (
            pct(cw), pct(mw), 'resopt_res32' if cw >= 10 else 'none', dec))
    else:
        P('| F4 | Result/Option nested tag merge | C nested32 -> merged24 | n/a | n/a | n/a | owner-approved (Q3) | n/a |')
    return out

def shares():
    out = []
    P = out.append
    P('Share of the gap per knob, for every workload over 1.10x: (ratio_base - ratio_knob) /')
    P('(ratio_base - 1), in units of C time, from the same files as the ablation table. 100%')
    P('would close the gap on its own; a negative share means the knob made m31 slower. Each')
    P('is an upper bound, and the knobs overlap.')
    P('')
    P('| workload | m31/C | ' + ' | '.join(EXPLAIN) + ' | largest |')
    P('|---|---:|' + '---:|' * len(EXPLAIN) + '---|')
    for w in names:
        b = base[w]
        if not b or b['ratio'] <= 1.10:
            continue
        gap = b['ratio'] - 1
        sh = {}
        for k in EXPLAIN:
            r = knob[k][1].get(w)
            sh[k] = None if not r else (b['ratio'] - r['ratio']) / gap * 100
        best = max(((v, k) for k, v in sh.items() if v is not None), default=None)
        P('| %s | %s | %s | %s |' % (w, ratio(b['ratio']), ' | '.join(pct(sh[k]) for k in EXPLAIN),
                                     '%s %s' % (best[1], pct(best[0])) if best else 'n/a'))
    return out

print('\n'.join({'main': main, 'resopt': resopt, 'fixes': fixes, 'shares': shares}[mode]()))
PY
