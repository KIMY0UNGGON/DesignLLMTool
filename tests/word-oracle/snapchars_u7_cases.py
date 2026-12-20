# -*- coding: utf-8 -*-
"""Word 16 snap-to-characters U7 (docs/office/word-snapchars-model.md §9): when Word centres the line before a cut Latin phrase's
last line over the phrase's whole rest. Hypothesis-driven measurements, one variable per experiment.

    python -I tests/word-oracle/snapchars_u7_cases.py measure DIR [EXP ...]   build, export to PDF with Word, cache DIR/EXP.json
    python -I tests/word-oracle/snapchars_u7_cases.py score DIR [-v]           hypothesis | hits / N

The target paragraph is snapchars_cases.py `ctx`'s: a full line of Batang Hangul (37 cells, charSpace 0), a space, an 80-character
Latin line, a tail of `m` Latin letters, a space and 하. Its second line starts at the first cell (lead 0.02 in the PDF) or is
centred over the rest, lead (⌈T/C⌉·C − T)/2, T the TNR 12 width of the second line and the tail with a 3 pt space.
  prev    one Hangul paragraph of k characters before the target (k = 300 to 420 in steps of 10, 361 to 379 in steps of 1)
  y       one 20-character Hangul paragraph, then the target with space before 0 to 288 pt (only its y moves)
  tail    the tail length m (6 to 60) after a 20-character and after a 380-character Hangul paragraph
  split   380 Hangul characters before the target as 1, 2, 10 or 19 paragraphs; 200 characters in one 20 pt paragraph
  prev2   as `prev`, k = 401 to 409 and 440 to 800 in steps of 20
  tailk   the tail length m (TAIL_M) after a Hangul paragraph of 100, 200, 300, 500 or 600 characters
  win     tails of 4 to 31 i's after a Hangul paragraph of k = WIN_K characters (inside and around the window 375-405)
  line2   the second line of about 131 characters (i's) or about 55 (W's), tails of n i's: characters from the line start or in the tail
  lscan   (adaptive) the most i's in the tail still centred, for second lines of 57 to 133 characters 437-451 pt wide
  glyph   tails of n i's (3.33 pt) or n W's (11.33 pt) after a 20-character Hangul paragraph: characters against width
"""
import json
import math
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import docgrid_cases as D  # noqa: E402
import snapchars_cases as S  # noqa: E402

LATIN = " ".join(["abcdefghij klmnopqrst uvwxyz"] * 9)
KO = S.KO14 * 40
CELLS = int(451.3 // 12)
C = 451.3 / CELLS


def tail_of(params):
    return params.get("tail") or LATIN[80:80 + params["m"]].rstrip()


def target(m=20, before=0, tail=None, line2=None):
    return S.p(KO[:CELLS] + " " + (line2 or LATIN[:80]) + (tail or LATIN[80:80 + m].rstrip()) + " 하", before=before)


def filler(word):
    """A second line of `word`s after abcdefghij, with a last word of i's so that it is 437 to 451 pt wide: every tail of four i's
    or more goes to the next line. Ends with a space."""
    words = ["abcdefghij"]
    while width(" ".join(words + [word])) <= 437:
        words.append(word)
    if width(" ".join(words)) <= 437:
        words.append("i" * math.ceil((437 - width(" ".join(words)) - 3) / width("i") + 0.01))
    return " ".join(words) + " "


def ko(k, size=12):
    return S.p(KO[:k], size=size)


def exp_prev():
    ks = list(range(300, 421, 10)) + [k for k in range(361, 380) if k % 10]
    return [(f"prev/k{k}", {"m": 20, "prev": [k], "lines": [math.ceil(k / CELLS)]}, ko(k) + target()) for k in sorted(ks)]


def exp_y():
    return [(f"y/b{b}", {"m": 20, "prev": [20], "lines": [1], "before": b}, ko(20) + target(before=b * 20))
            for b in (0, 18, 36, 72, 108, 144, 180, 216, 252, 288)]


def exp_tail():
    out = []
    for k in (20, 380):
        for m in range(6, 61):
            if LATIN[80 + m - 1] == " " or lead(m) < 0.4:
                continue
            out.append((f"tail/k{k}/m{m}", {"m": m, "prev": [k], "lines": [math.ceil(k / CELLS)]}, ko(k) + target(m)))
    return out


def exp_split():
    out = []
    for parts in (1, 2, 10, 19):
        n = 380 // parts
        out.append((f"split/{parts}x{n}", {"m": 20, "prev": [n] * parts, "lines": [math.ceil(n / CELLS)] * parts},
                    "".join(ko(n) for _ in range(parts)) + target()))
    # 200 characters in 20 pt: two cells a character, 18 a line, 12 lines.
    out.append(("split/20pt200", {"m": 20, "prev": [200], "lines": [math.ceil(200 / 18)]}, ko(200, 20) + target()))
    return out


def exp_prev2():
    ks = list(range(401, 410)) + list(range(440, 801, 20))
    return [(f"prev2/k{k}", {"m": 20, "prev": [k], "lines": [math.ceil(k / CELLS)]}, ko(k) + target()) for k in ks]


TAIL_M = (6, 9, 11, 13, 16, 19, 21, 23, 25, 28, 31, 33, 34, 38, 41, 44, 51, 56)


def exp_tailk():
    return [(f"tailk/k{k}/m{m}", {"m": m, "prev": [k], "lines": [math.ceil(k / CELLS)]}, ko(k) + target(m))
            for k in (100, 200, 300, 500, 600) for m in TAIL_M]


def exp_glyph():
    out = []
    for ch, ns in (("i", range(4, 60)), ("W", range(6, 39))):
        for n in ns:
            if lead_of(ch * n) >= 0.4:
                out.append((f"glyph/{ch}{n}", {"m": 0, "tail": ch * n, "prev": [20], "lines": [1]}, ko(20) + target(tail=ch * n)))
    return out


def exp_line2():
    out = []
    for word in ("iiii", "WWW"):
        line2 = filler(word)
        for n in range(4, 61, 2) if word == "WWW" else range(4, 41):
            tail = "i" * n
            if lead_of(tail, line2) >= 0.4:
                out.append((f"line2/{word}/i{n}", {"m": 0, "tail": tail, "line2": line2, "prev": [20], "lines": [1]},
                            ko(20) + target(tail=tail, line2=line2)))
    return out


def filler_chars(chars):
    """A second line of `chars` characters (with its last space), 437 to 451 pt wide: abcdefghij, WWW and iiii words and a last
    word of i's."""
    for a in range(13):
        for b in range(27):
            t = " ".join(["abcdefghij"] + ["WWW"] * a + ["iiii"] * b)
            for extra in range(12):
                tt = t + (" " + "i" * extra if extra else "")
                if 437 < width(tt) <= 451 and len(tt) + 1 == chars:
                    return tt + " "
    return None


def threshold(run, prefix, params, body_of, lo=1, hi=90):
    """The most i's in the tail that Word still centres the line over, by bisection (centred at `lo`, not at `hi` assumed and
    checked). Tails whose two leads cannot be told apart are moved by one. Returns the rows measured."""
    rows = []

    def probe(n):
        for m in (n, n + 1, n - 1, n + 2, n - 2):
            if m >= 1 and lead_of("i" * m, params.get("line2")) >= 0.4:
                row = run(f"{prefix}/i{m}", dict(params, tail="i" * m), body_of("i" * m))
                rows.append(row)
                return m, centred(row)
        raise ValueError(n)

    m, c = probe(lo)
    if not c:
        return rows
    while hi - lo > 1:
        mid = (lo + hi) // 2
        m, c = probe(mid)
        if c is None or m <= lo or m >= hi:
            break  # the neighbours cannot be told apart: the threshold is known to the probe's step
        if c:
            lo = m
        else:
            hi = m
    return rows


def adapt_lscan(run):
    rows = []
    for chars in (57, 60, 64, 67, 71, 75, 78, 82, 86, 89, 93, 96, 100, 104, 108, 111, 115, 118, 122, 126, 130, 133):
        line2 = filler_chars(chars)
        params = {"m": 0, "line2": line2, "prev": [20], "lines": [1]}
        rows += threshold(run, f"lscan/L{chars}", params, lambda tail: ko(20) + target(tail=tail, line2=line2))
    return rows


ADAPTIVE = {"lscan": adapt_lscan}

WIN_K = (374, 375, 377, 380, 383, 386, 390, 395, 400, 405, 406)


def exp_win():
    return [(f"win/k{k}/i{n}", {"m": 0, "tail": "i" * n, "prev": [k], "lines": [math.ceil(k / CELLS)]}, ko(k) + target(tail="i" * n))
            for k in WIN_K for n in range(4, 32) if lead_of("i" * n) >= 0.4]


EXPERIMENTS = {"prev": exp_prev, "y": exp_y, "tail": exp_tail, "split": exp_split, "prev2": exp_prev2, "tailk": exp_tailk, "glyph": exp_glyph, "win": exp_win, "line2": exp_line2}

_W = {}


def width(text):
    if not _W:
        from fontTools.ttLib import TTFont
        t = TTFont("C:/Windows/Fonts/times.ttf")
        _W.update(cmap=t.getBestCmap(), hmtx=t["hmtx"])
    return sum(_W["hmtx"][_W["cmap"][ord(c)]][0] for c in text) * 12 / 2048


def rest(m):
    """The rest of the phrase on the next line, up to the space before 하 (3 pt)."""
    return width(LATIN[80:80 + m].rstrip()) + 3


def lead_of(tail, line2=None):
    t = width(line2 or LATIN[:80]) + width(tail) + 3
    return (math.ceil(t / C) * C - t) / 2


def lead(m):
    return lead_of(LATIN[80:80 + m].rstrip())


def retry(fn, *a, **kw):
    for _ in range(60):
        try:
            return fn(*a, **kw)
        except Exception as e:  # RPC_E_CALL_REJECTED, server busy
            if "-2147418111" in str(e) or "-2147417846" in str(e):
                time.sleep(0.5)
                continue
            raise
    return fn(*a, **kw)


def second_line(pdf):
    """The target's second line: the first page-1 line of 60 or more characters starting with `a`: (lead, y)."""
    import pymupdf
    with pymupdf.open(pdf) as d:
        for pg, page in enumerate(d):
            for block in page.get_text("rawdict")["blocks"]:
                for line in block.get("lines", []):
                    chars = [c for s in line.get("spans", []) for c in s.get("chars", [])]
                    text = "".join(c["c"] for c in chars)
                    if text.startswith("abcdefghij") and len(text) >= 40:
                        return round(chars[0]["origin"][0] - 72, 3), round(chars[0]["origin"][1], 2), pg + 1
    return None


def parts(path):
    import zipfile
    with zipfile.ZipFile(path) as z:
        return {n: z.read(n) for n in z.namelist()}


def measure(directory, names):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance; other Word windows are not touched
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        def run(cid, params, body):
            c = S.case(f"u7/{cid}", params, body, S.stc(0))
            path = os.path.abspath(os.path.join(directory, cid.replace("/", "_") + ".docx"))
            pdf = path[:-5] + ".pdf"
            old = parts(path) if os.path.exists(path) and os.path.exists(pdf) else None
            D.write(path, c)
            if old is not None and old == parts(path):  # measured before
                found = second_line(pdf)
                return {"id": cid, "params": params, "lead": found and found[0], "y": found and found[1], "page": found and found[2]}
            if os.path.exists(pdf):
                os.remove(pdf)
            doc = retry(word.Documents.Open, FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                        Visible=False)
            try:
                retry(doc.Repaginate)
                retry(doc.ExportAsFixedFormat, OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                      Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False,
                      BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                retry(doc.Close, SaveChanges=0)
            found = second_line(pdf)
            return {"id": cid, "params": params, "lead": found and found[0], "y": found and found[1], "page": found and found[2]}

        for name in names:
            if name in ADAPTIVE:
                rows = ADAPTIVE[name](run)
            else:
                rows = [run(*case) for case in EXPERIMENTS[name]()]
            with open(os.path.join(directory, f"{name}.json"), "w", encoding="utf-8", newline="\n") as f:
                json.dump({"word": word.Build, "rows": rows}, f, ensure_ascii=False, indent=0)
            print(name, len(rows), "rows", flush=True)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


def centred(row):
    """True if centred over the rest, False if at the first cell, None if the two cannot be told apart or the line is missing."""
    if row["lead"] is None:
        return None
    lc = lead_of(tail_of(row["params"]), row["params"].get("line2")) + 0.02
    if abs(lc - 0.02) < 0.3:
        return None
    if abs(row["lead"] - lc) < 0.2:
        return True
    if abs(row["lead"] - 0.02) < 0.2:
        return False
    return None


# Each hypothesis: experiments it predicts, and predict(row) -> bool. Written before measuring (Y0 between ctx/long360's 309.4 and
# ctx/long380's 327.4; the character and line limits from the same pair).
HYPOTHESES = {
    "H165 centred iff rest ≤ 165 pt (product)": lambda r: width(tail_of(r["params"])) + 3 <= 165,
    "Hchar centred iff 하 is ≤ 112 characters after line 2's start": lambda r: len(r["params"].get("line2") or LATIN[:80]) + 1 + len(tail_of(r["params"])) <= 112,
    "Htail centred iff the tail has ≤ 31 characters": lambda r: len(tail_of(r["params"])) <= 31,
    "Hw170 centred iff rest ≤ 170 pt": lambda r: width(tail_of(r["params"])) + 3 <= 170,
    "Hy centred iff the line's y ≤ 318 pt": lambda r: r["y"] <= 318,
    "Hcp centred iff Hangul characters before ≤ 370": lambda r: sum(r["params"]["prev"]) <= 370,
    "Hlines centred iff the paragraph before has ≤ 10 lines": lambda r: r["params"]["lines"][-1] <= 10,
    "Hlinesum centred iff lines before (all paragraphs) ≤ 10": lambda r: sum(r["params"]["lines"]) <= 10,
}


def score(directory, verbose=False):
    data = {}
    for name in list(EXPERIMENTS) + list(ADAPTIVE):
        path = os.path.join(directory, f"{name}.json")
        if os.path.exists(path):
            with open(path, encoding="utf-8") as f:
                data[name] = json.load(f)["rows"]
    print("measured (id: lead y → centred):")
    for name, rows in data.items():
        print(" ", name, " ".join(f"{r['id'].split('/', 1)[1]}:{r['lead']}@{r['y']}{'C' if centred(r) else ('0' if centred(r) is False else '?')}"
                                 for r in rows))
    print(f"{'hypothesis':58} " + " ".join(f"{n:>9}" for n in data) + "      all")
    for hname, fn in HYPOTHESES.items():
        cells, tot, n_all, miss = [], 0, 0, []
        for name, rows in data.items():
            rows = [r for r in rows if centred(r) is not None]
            hit = [r for r in rows if fn(r) == centred(r)]
            miss += [r["id"] for r in rows if fn(r) != centred(r)]
            cells.append(f"{len(hit):>4}/{len(rows):<4}")
            tot += len(hit)
            n_all += len(rows)
        print(f"{hname:58} " + " ".join(cells) + f" {tot:>4}/{n_all}" + ("  " + " ".join(miss) if verbose else ""))


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3:] or list(EXPERIMENTS) + list(ADAPTIVE))
    elif len(sys.argv) >= 3 and sys.argv[1] == "score":
        score(sys.argv[2], "-v" in sys.argv)
    else:
        print(__doc__)
