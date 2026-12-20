# -*- coding: utf-8 -*-
"""Word 16 justified line breaks (docs/office/word-justify-model.md U3): when Word shrinks a justified line to take one more word.
Hypotheses are fixed here before measuring; `run` builds the cases, exports them with Word, and prints hypothesis | hits/N.

    python -I tests/word-oracle/justify_break_cases.py run DIR      build, export with Word (DIR/*.pdf), score
    python -I tests/word-oracle/justify_break_cases.py score DIR    score the PDFs already in DIR
    python -I tests/word-oracle/justify_break_cases.py predict      the predicted boundary of every case
    python -I tests/word-oracle/justify_break_cases.py append DIR JSONL   add the records to word-justify-model.jsonl

The line to judge is the first line of a w:jc both paragraph: `m` space groups, then the pulled word, then three more words; the
right indent makes the first m + 1 words `d` pt wider than the line (as justify_cases.py sweep), d in 0.05-0.1 pt steps.
  E1 `k3`   TNR 12, words `xx` three spaces apart, pulled word `ab`; m 4, 5, 6, 8, 12 (one variable: the spaces in the line)
  E2 `mal`  Malgun Gothic Latin 12, single spaces, words `xx`, pulled word `l`; m 3, 4, 6, 9
  E5 `hd`   TNR 12 / Malgun Gothic, `가나12` words, single spaces, n 8 (Hangul -> digit gaps)

Hypotheses (S = the line's space widths after the last tab, G = its East Asian / Latin gaps; W = pulled word + the spaces before
it; `in` the line with the pulled word, `ex` the line without it):
  J5  (product): d <= 0.25 S_in + sum(lim g) and d - g_w <= 0.34 (W - g_w) + 0.1, g_w the word's own gap share
  H2  d <= C_in and d / C_in <= (W - d) / E_ex, C = 0.25 S + sum(lim g) (shrink capacity: spaces 25 %, gaps lim 51/49/41 %),
      E = 0.5 S + sum(g) (stretch capacity: spaces 50 %, gaps 100 %): the line shrinks by no larger a share of what it can
      shrink than the shorter line would stretch by a share of what it can stretch
  H2d as H2 with Hangul -> digit gaps stretching 0.41 / 0.49 of their width
  H2f (fitted after E5 `hd`, which Word took past 0.41: the product's rule) Hangul -> digit gaps shrink 42 %, stretch 0.84
"""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import autospace_cases as A  # noqa: E402
import justify_cases as J  # noqa: E402
import layout_model_cases as L  # noqa: E402

LIM = {"lh": 0.51, "hl": 0.49, "hd": 0.41}


def frange(a, b, step):
    n = int(round((b - a) / step))
    return tuple(round(a + step * k, 3) for k in range(n + 1))


def experiments():
    """(id, latin, east, words, n, sep, ds)."""
    out = []
    for m in (4, 5, 6, 8, 12):
        out.append((f"k3_m{m}", "tnr", "mal", ["xx"] * m + ["ab"] + ["xx"] * 3, m + 1, "   ", frange(6.6, 8.8, 0.1)))
    for m in (3, 4, 6, 9):
        out.append((f"mal_m{m}", "mal", "mal", ["xx"] * m + ["l"] + ["xx"] * 3, m + 1, " ", frange(2.3, 3.3, 0.05)))
    out.append(("hd_n8", "tnr", "mal", ["가나12"] * 12, 8, " ", frange(13.8, 15.2, 0.1)))
    return out


def gaps(word, lat, ea, size=12):
    out = []
    for a, b in zip(word, word[1:]):
        if a.isalnum() and b.isalnum() and J._is_ea(a) != J._is_ea(b):
            _, _, upem, avg, pea = J._font(ea if J._is_ea(a) else lat)
            out.append(("lh" if not J._is_ea(a) else ("hd" if b.isdigit() else "hl"), 12 * (0.25 if pea else avg / upem / 2)))
    return out


def quantities(lat, ea, words, n, sep):
    sp = J.natural(" ", lat, ea, 12)
    k = len(sep)
    S_in, S_ex = sp * k * (n - 1), sp * k * (n - 2)
    g_in = [g for w in words[:n] for g in gaps(w, lat, ea)]
    g_ex = [g for w in words[:n - 1] for g in gaps(w, lat, ea)]
    g_w = gaps(words[n - 1], lat, ea)
    W = J.natural(words[n - 1], lat, ea, 12) + sp * k
    return dict(S_in=S_in, S_ex=S_ex, g_in=g_in, g_ex=g_ex, g_w=g_w, W=W)


def j5(q, d):
    C = 0.25 * q["S_in"] + sum(LIM[k] * w for k, w in q["g_in"])
    if d > C:
        return False
    gin = sum(LIM[k] * w for k, w in q["g_in"])
    r = max(0.0, d - 0.25 * q["S_in"])
    g = r * sum(LIM[k] * w for k, w in q["g_w"]) / gin if gin else 0.0
    return d - g <= 0.34 * (q["W"] - g) + 0.1


def h2(q, d, hd=1.0, hd_lim=None):
    lim = dict(LIM, hd=hd_lim or LIM["hd"])
    C = 0.25 * q["S_in"] + sum(lim[k] * w for k, w in q["g_in"])
    E = 0.5 * q["S_ex"] + sum(w * (hd if k == "hd" else 1.0) for k, w in q["g_ex"])
    return d <= C and d * E <= (q["W"] - d) * C


HYPS = {"J5 (product)": j5, "H2 capacity ratio": h2, "H2d (hd stretch .41/.49)": lambda q, d: h2(q, d, 0.41 / 0.49),
        "H2f (hd .42, stretch .84)": lambda q, d: h2(q, d, 0.84, 0.42)}


def boundary(h, q):
    lo, hi = 0.0, 60.0
    for _ in range(60):
        mid = (lo + hi) / 2
        lo, hi = (mid, hi) if h(q, mid) else (lo, mid)
    return lo


def cases():
    out = []
    for cid, lat, ea, words, n, sep, ds in experiments():
        first = J.natural(sep.join(words[:n]), lat, ea, 12)
        for k in range(0, len(ds), 12):
            chunk = ds[k:k + 12]
            body = "".join(J.para(A.r(sep.join(words), latin=lat, east=ea, size=12), J.TEXT_WIDTH - round((first - d) * 20), "both")
                           for d in chunk)
            out.append(J.case(f"brk/{cid}_{k // 12}", {"exp": cid, "latin": lat, "east": ea, "words": words, "sep": sep, "n": n,
                                                     "first": round(first, 3), "d": chunk}, body))
    return out


def retry(fn, *a, **kw):
    for _ in range(80):
        try:
            return fn(*a, **kw)
        except Exception as e:  # RPC_E_CALL_REJECTED, server busy
            if "-2147418111" in str(e) or "-2147417846" in str(e):
                time.sleep(0.5)
                continue
            raise
    return fn(*a, **kw)


def export(directory):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance; a running Word is not touched
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for c in cases():
            path = os.path.abspath(os.path.join(directory, c["id"].replace("/", "_") + ".docx"))
            J.write(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            doc = retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                retry(doc.Repaginate)
                retry(doc.ExportAsFixedFormat, OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                      Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False,
                      BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                retry(doc.Close, SaveChanges=0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


def first_counts(lines, words):
    total = sum(len(w) for w in words)
    out, acc = [], 0
    for ln in lines[1:]:
        if ln["w"][0][0] == "AFTER":
            continue
        k = sum(len(w[0].replace(" ", "")) for w in ln["w"])
        if acc == 0:
            out.append(k)
        acc += k
        if acc >= total:
            acc = 0
    return out


def score(directory, verbose=False):
    exps = {e[0]: e for e in experiments()}
    hits = {h: [0, 0] for h in HYPS}
    per = {}
    for c in cases():
        pdf = os.path.join(directory, c["id"].replace("/", "_") + ".pdf")
        cid, lat, ea, words, n, sep, _ = exps[c["params"]["exp"]]
        rec = L.read_pdf8(pdf, c)
        counts = first_counts(rec["lines"], words)
        need = sum(len(w) for w in words[:n])
        q = quantities(lat, ea, words, n, sep)
        first = J.natural(sep.join(words[:n]), lat, ea, 12)
        for d, cnt in zip(c["params"]["d"], counts):
            d_eff = first - round((first - d) * 20) / 20
            took = cnt >= need
            per.setdefault(cid, []).append((d_eff, took))
            for name, h in HYPS.items():
                hits[name][0] += h(q, d_eff) == took
                hits[name][1] += 1
    print(f"{'hypothesis':28} hits/N")
    for name, (a, b) in hits.items():
        print(f"{name:28} {a}/{b}")
    if verbose:
        for cid, v in per.items():
            q = quantities(*exps[cid][1:6])
            acc = [d for d, t in v if t]
            rej = [d for d, t in v if not t]
            print(f"{cid:10} Word took <= {max(acc) if acc else None}, left >= {min(rej) if rej else None} | "
                  + " ".join(f"{name.split()[0]} {boundary(h, q):.2f}" for name, h in HYPS.items()))


def append(directory, jsonl):
    """Adds the cases' records (as justify_cases.py measure writes them) to `jsonl`, replacing earlier `jus/brk/` ones."""
    with open(jsonl, encoding="utf-8") as f:
        lines = [l for l in f.read().split("\n") if l and '"id": "jus/brk/' not in l]
    meta = json.loads(lines[0])
    for c in cases():
        pdf = os.path.join(directory, c["id"].replace("/", "_") + ".pdf")
        rec = {"id": c["id"], "family": c["family"], "params": c["params"]}
        rec.update(L.read_pdf8(pdf, c))
        rec["chars"] = L.chars9(pdf)
        lines.append(json.dumps(rec, ensure_ascii=False))
    meta["meta"]["cases"] = len(lines) - 1
    meta["meta"]["merged"] += "; 2026-12-19 brk (tests/word-oracle/justify_break_cases.py)"
    lines[0] = json.dumps(meta, ensure_ascii=False)
    with open(jsonl, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")


def predict():
    for cid, lat, ea, words, n, sep, ds in experiments():
        q = quantities(lat, ea, words, n, sep)
        print(f"{cid:10} d {ds[0]}-{ds[-1]} | " + " ".join(f"{name.split()[0]} {boundary(h, q):.2f}" for name, h in HYPS.items()))


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "run":
        export(sys.argv[2])
        score(sys.argv[2], "-v" in sys.argv)
    elif len(sys.argv) >= 3 and sys.argv[1] == "score":
        score(sys.argv[2], "-v" in sys.argv)
    elif len(sys.argv) == 4 and sys.argv[1] == "append":
        append(sys.argv[2], sys.argv[3])
    elif len(sys.argv) == 2 and sys.argv[1] == "predict":
        predict()
    else:
        print(__doc__)
