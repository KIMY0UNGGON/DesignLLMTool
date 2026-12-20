# -*- coding: utf-8 -*-
"""Summary of the split-row study (record 186): Word PDF lines vs product line origins.

python -I table_split_cases.py            -> offset, per-residual statistics
python -I table_split_cases.py list       -> one line per case
Data: docs/office/word-table-split.jsonl, records {"src": "word"|"product", "id", "lines": [{"t","page","y"|"base"}]}.
Product records come from `cargo test -p designllm-docx --lib -- --ignored product_split_lines` with
DLT_SPLIT_MANIFEST=<dir of the generated cases> and DLT_SPLIT_OUT=<file>. Word records come from
`table_split_gen.py word DIR OUT`. Cases come from `table_split_gen.py gen DIR`.
"""
import json
import os
import statistics as st
import sys

DATA = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "docs", "office", "word-table-split.jsonl")

word, prod = {}, {}
for line in open(DATA, encoding="utf-8"):
    r = json.loads(line)
    (word if r["src"] == "word" else prod)[r["id"]] = r["lines"]

# Font offset: Word baseline minus product origin on the plain "B" lines above the table (same font, same page).
offs = []
for cid in word:
    pw = {l["t"]: l for l in word[cid]}
    pp = {l["t"]: l for l in prod[cid]}
    for t, l in pw.items():
        if t.startswith("B") and t in pp:
            offs.append(l["base"] - pp[t]["y"])
off = st.median(offs)
print("font offset median", round(off, 3), "sd", round(st.pstdev(offs), 3), "n", len(offs))

cats, rows = {}, []
for cid in word:
    pw = {l["t"]: l for l in word[cid]}
    pp = {l["t"]: l for l in prod[cid]}
    r2 = sorted([t for t in pw if t.startswith("R02")], key=lambda t: int(t[-3:]))
    def diff(t):
        if t not in pw or t not in pp:
            return None
        return (pw[t]["base"] - off - pp[t]["y"], pw[t]["page"], pp[t]["page"])
    p1 = [t for t in r2 if pw[t]["page"] == 1]
    p2 = [t for t in r2 if pw[t]["page"] == 2]
    pages_match = all(pw[t]["page"] == pp[t]["page"] for t in pw if t in pp)
    cont_first = diff(p2[0]) if p2 else None
    last_p1 = diff(p1[-1]) if p1 else None
    r03, after = diff("R03L001"), diff("AFTER")
    hdr = any(t == "H01" and pw[t]["page"] == 2 for t in pw)
    rows.append((cid, len(p1), len(p2), pages_match, cont_first, last_p1, r03, after, hdr))
    for k, v in (("cont_first", cont_first), ("last_p1", last_p1), ("R03", r03), ("AFTER", after)):
        if v is not None:
            cats.setdefault(k, []).append(v[0])
for k, v in cats.items():
    print(f"{k:10s} n {len(v):3d} mean {st.mean(v):+.3f} sd {st.pstdev(v):.3f} min {min(v):+.2f} max {max(v):+.2f}")
print("page mismatch cases:", sum(1 for r in rows if not r[3]))

if len(sys.argv) > 1 and sys.argv[1] == "list":
    f = lambda x: "  -  " if x is None else f"{x[0]:+.2f}(p{x[1]}/{x[2]})"
    for cid, n1, n2, pm, cf, lp, r3, af, hdr in rows:
        print(f"{cid:24s} p1lines {n1:2d} p2lines {n2:2d} pm {pm!s:5s} cont_first {f(cf)} last_p1 {f(lp)} R03 {f(r3)} AFTER {f(af)} hdr2 {hdr}")
