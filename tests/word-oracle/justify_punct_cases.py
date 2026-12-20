# -*- coding: utf-8 -*-
"""Word 16 justified line breaks with a closing punctuation mark at the end of the pulled word (docs/office/word-justify-model.md
§3.9, bug record 285). Hypotheses are fixed here before measuring; `run` builds the cases, exports them with Word and prints
hypothesis | hits/N.

    python -I tests/word-oracle/justify_punct_cases.py run DIR [-v]   build, export with Word (DIR/*.pdf), score
    python -I tests/word-oracle/justify_punct_cases.py score DIR [-v] score the PDFs already in DIR
    python -I tests/word-oracle/justify_punct_cases.py predict        the predicted boundary of every case

As justify_break_cases.py: the first line of a paragraph is `m` words, then the pulled word, then three more words; the right
indent makes the first m + 1 words (the pulled word with its mark) `d` pt wider than the line, d from 0 to 15 pt in 0.25 pt steps.
Calibri 12 / Malgun Gothic 12, compatibility mode 15, one variable per experiment against `none`:
  none   pulled word `abcd` (w:jc both)                     the boundary without a mark
  comma  `abcd,`   period `abcd.`   pct `abcd%`   paren `abcd)`   one variable: the closing mark (Korean no-line-start list)
  letter `abcda`   a letter in place of the mark
  open   `abcd(`   an opening mark (no-line-end list)
  ko     Hangul words `가나다` and pulled word `가나다,` (Malgun Gothic Hangul, Calibri comma), as in the created documents
  left   `abcd,` with w:jc left                              the alignment

Hypotheses (p = the advance of the mark; product rule = word-justify-model.md §3.3, H2f of justify_break_cases.py):
  H0  (product): the word comes onto the line when the product rule holds for d
  H1  a closing mark at the end of the pulled word hangs past the line end of a justified line: the rule holds for d - p
      (the word comes without squeezing when d <= p); not for letters, opening marks or w:jc left (word-kinsoku-model.md §1.4)
  H1L as H1, and a left-aligned line also hangs it (the word comes when d <= p)
Second round, fixed after created document 15 (`0.8%` of `... from 3.1% to 0.8%`: H1 takes it, Word does not), with the
experiments `r_none`, `r_comma`, `r_pct` (16 words `xx`, pulled word `ab` + mark; the share rule binds before the space limit):
  H1b as H1 with the word measured without its mark in the share rule: (d - p) / C <= (W - p - (d - p)) / E
Third round, fixed after the second (H1 and H1b missed `r_comma`, `r_pct`; these two fit all ten boundaries but one), with
`t_m12_pct`, `t_m28_pct`, `t_m28_paren` (0.1 pt steps) where they part by 0.3-1.1 pt:
  H1c d - p <= C and d / C <= (W - d + p) / E    (the shorter line's slack grows by the mark)
  H1g d <= C + p and d / (C + p) <= (W - d) / E  (the hanging mark adds its width to what the line can give up)
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import autospace_cases as A  # noqa: E402
import justify_break_cases as JB  # noqa: E402
import justify_cases as J  # noqa: E402
import layout_model_cases as L  # noqa: E402

CLOSING = set("!%),.:;?]}")
DS = JB.frange(0.0, 15.0, 0.25)
M = 8


def experiments():
    """(id, latin, east, words, n, jc, mark)."""
    out = []
    for cid, mark in (("none", ""), ("comma", ","), ("period", "."), ("pct", "%"), ("paren", ")"), ("letter", "a"), ("open", "(")):
        out.append((cid, "cal", "mal", ["xxxx"] * M + ["abcd" + mark] + ["xx"] * 3, M + 1, "both", mark))
    out.append(("ko", "cal", "mal", ["가나다"] * M + ["가나다,"] + ["가나"] * 3, M + 1, "both", ","))
    out.append(("left", "cal", "mal", ["xxxx"] * M + ["abcd,"] + ["xx"] * 3, M + 1, "left", ","))
    # Second round (after created document 15): 16 words `xx` and a short pulled word, so that the share rule binds before the
    # space limit.
    for cid, mark in (("r_none", ""), ("r_comma", ","), ("r_pct", "%")):
        out.append((cid, "cal", "mal", ["xx"] * 16 + ["ab" + mark] + ["xx"] * 3, 17, "both", mark))
    # Third round (after the second): m words `xx` where H1c and H1g part.
    for cid, m, mark in (("t_m12_pct", 12, "%"), ("t_m28_pct", 28, "%"), ("t_m28_paren", 28, ")")):
        out.append((cid, "cal", "mal", ["xx"] * m + ["ab" + mark] + ["xx"] * 3, m + 1, "both", mark))
    return out


def mark_width(lat, ea, mark):
    return J.natural(mark, lat, ea, 12) if mark in CLOSING else 0.0


def h0(q, d, jc, p):
    return d <= 0 or (jc == "both" and JB.h2(q, d, 0.84, 0.42))


def h1(q, d, jc, p):
    if jc != "both":
        return d <= 0
    return d - p <= 0 or JB.h2(q, d - p, 0.84, 0.42)


def h1l(q, d, jc, p):
    if jc != "both":
        return d - p <= 0
    return h1(q, d, jc, p)


def h1b(q, d, jc, p):
    if jc != "both":
        return d <= 0
    return d - p <= 0 or JB.h2(dict(q, W=q["W"] - p), d - p, 0.84, 0.42)


def capacity(q):
    C = 0.25 * q["S_in"] + sum(dict(JB.LIM, hd=0.42)[k] * w for k, w in q["g_in"])
    E = 0.5 * q["S_ex"] + sum(w * (0.84 if k == "hd" else 1.0) for k, w in q["g_ex"])
    return C, E


def h1c(q, d, jc, p):
    C, E = capacity(q)
    return d <= 0 or (jc == "both" and d - p <= C and d * E <= (q["W"] - d + p) * C)


def h1g(q, d, jc, p):
    C, E = capacity(q)
    return d <= 0 or (jc == "both" and d <= C + p and d * E <= (q["W"] - d) * (C + p))


HYPS = {"H0 (product)": h0, "H1 closing mark hangs (both)": h1, "H1L hangs also left": h1l, "H1b hangs, word without it": h1b,
        "H1c slack + p": h1c, "H1g capacity + p": h1g}


def cases():
    out = []
    for cid, lat, ea, words, n, jc, mark in experiments():
        first = J.natural(" ".join(words[:n]), lat, ea, 12)
        ds = {"r_pct": JB.frange(0.0, 18.0, 0.25), "t_m12_pct": JB.frange(10.5, 13.0, 0.1), "t_m28_pct": JB.frange(9.3, 11.6, 0.1),
              "t_m28_paren": JB.frange(6.4, 8.2, 0.1)}.get(cid, DS)
        for k in range(0, len(ds), 14):
            chunk = ds[k:k + 14]
            body = "".join(J.para(A.r(" ".join(words), latin=lat, east=ea, size=12), J.TEXT_WIDTH - round((first - d) * 20), jc) for d in chunk)
            out.append(J.case(f"punct/{cid}_{k // 14}", {"exp": cid, "latin": lat, "east": ea, "words": words, "n": n, "jc": jc, "mark": mark,
                                                       "first": round(first, 3), "d": chunk}, body))
    return out


def boundary(h, q, jc, p):
    lo, hi = -1.0, 60.0
    for _ in range(60):
        mid = (lo + hi) / 2
        lo, hi = (mid, hi) if h(q, mid, jc, p) else (lo, mid)
    return lo


def hang(pdf, mark):
    """For lines ending in `mark`: the right end of the character before it and the mark's left, as (before x1, mark x0) pt."""
    import pymupdf
    out = []
    with pymupdf.open(pdf) as d:
        for page in d:
            for b in page.get_text("rawdict")["blocks"]:
                for ln in b.get("lines", []):
                    ch = [c for s in ln["spans"] for c in s["chars"]]
                    while ch and ch[-1]["c"] == " ":
                        ch.pop()
                    if len(ch) > 2 and ch[-1]["c"] == mark and mark:
                        out.append((round(ch[-2]["bbox"][2], 2), round(ch[-1]["bbox"][0], 2)))
    return out


def score(directory, verbose=False):
    exps = {e[0]: e for e in experiments()}
    hits = {h: [0, 0] for h in HYPS}
    per = {}
    for c in cases():
        pdf = os.path.join(directory, c["id"].replace("/", "_") + ".pdf")
        cid, lat, ea, words, n, jc, mark = exps[c["params"]["exp"]]
        rec = L.read_pdf8(pdf, c)
        counts = JB.first_counts(rec["lines"], words)
        need = sum(len(w) for w in words[:n])
        q = JB.quantities(lat, ea, words, n, " ")
        p = mark_width(lat, ea, mark)
        first = J.natural(" ".join(words[:n]), lat, ea, 12)
        ends = hang(pdf, mark)
        for i, (d, cnt) in enumerate(zip(c["params"]["d"], counts)):
            d_eff = first - round((first - d) * 20) / 20
            took = cnt >= need
            right = 72 + (first - d_eff)
            per.setdefault(cid, []).append((d_eff, took))
            for name, h in HYPS.items():
                hits[name][0] += h(q, d_eff, jc, p) == took
                hits[name][1] += 1
            if verbose and took and d_eff > 0 and mark:
                end = [e for e in ends]
                per.setdefault(cid + "_ends", []).append((d_eff, right))
        if verbose and mark:
            per.setdefault(cid + "_hang", []).extend(ends)
    print(f"{'hypothesis':30} hits/N")
    for name, (a, b) in hits.items():
        print(f"{name:30} {a}/{b}")
    if verbose:
        for cid, lat, ea, words, n, jc, mark in experiments():
            v = per.get(cid, [])
            q = JB.quantities(lat, ea, words, n, " ")
            p = mark_width(lat, ea, mark)
            acc = [d for d, t in v if t]
            rej = [d for d, t in v if not t]
            print(f"{cid:7} p {p:.2f} Word took <= {max(acc) if acc else None}, left >= {min(rej) if rej else None} | "
                  + " ".join(f"{name.split()[0]} {boundary(h, q, jc, p):.2f}" for name, h in HYPS.items()))
            hs = per.get(cid + "_hang", [])
            if hs:
                print(f"        lines ending in {mark!r}: before-mark x1 / mark x0 (first 4 of {len(hs)}): {hs[:4]}")


def predict():
    for cid, lat, ea, words, n, jc, mark in experiments():
        q = JB.quantities(lat, ea, words, n, " ")
        p = mark_width(lat, ea, mark)
        print(f"{cid:7} p {p:.2f} | " + " ".join(f"{name.split()[0]} {boundary(h, q, jc, p):.2f}" for name, h in HYPS.items()))


if __name__ == "__main__":
    JB.cases = cases
    if len(sys.argv) >= 3 and sys.argv[1] == "run":
        JB.export(sys.argv[2])
        score(sys.argv[2], "-v" in sys.argv)
    elif len(sys.argv) >= 3 and sys.argv[1] == "score":
        score(sys.argv[2], "-v" in sys.argv)
    elif len(sys.argv) == 2 and sys.argv[1] == "predict":
        predict()
    else:
        print(__doc__)
