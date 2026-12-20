# -*- coding: utf-8 -*-
"""Word 16 device positions (docs/office/word-justify-model.md U2, word-distribute-model.md U1): where the ±1 device units in
Word's 600 dpi glyph advances come from, and how a justified or distributed line's slack is spread. Hypothesis-driven, one
variable per experiment; the positions are read from Word's PCL XL print file (pcl_positions.py).

    python -I tests/word-oracle/justify_u2_cases.py measure DIR [EXP ...]   build, print each case to DIR/ID.prn, cache DIR/EXP.json
    python -I tests/word-oracle/justify_u2_cases.py score DIR [-v]           hypothesis | glyphs right / glyphs

Every case is one DOCX as justify_cases.py writes it (A4, margins 1 in, compatibility mode 15, `B001 before`, the test paragraphs,
`AFTER line`), each test paragraph one line. Word prints with its default printer (a PCL6 driver at 600 dpi) to a file; the
default and active printers are not changed.
  rep     left-aligned lines of one TNR 12 letter repeated (e a i o n t W .), 10 to 70 of it: the advance of each copy
  size    the same `e` and `a` lines at 9, 10, 10.5, 11, 11.5, 12, 14 pt: the hinted width against the design width
  words   left-aligned TNR 12 lines of 2 to 12 words: spaces between hinted letters
  both    the `words` lines justified, the right indent moving the line end by 1/600 in steps: where the slack goes
"""
import json
import math
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import autospace_cases as A  # noqa: E402
import justify_cases as J  # noqa: E402
import pcl_positions as P  # noqa: E402

FACE = {"tnr": ("Times New Roman", "times.ttf")}


def line(text, size=12, jc=None, right=0, face="tnr"):
    return J.para(A.r(text, latin=face, east="mal", size=size), right, jc)


def exp_rep():
    return [(f"rep/{name}{n}", {"text": ch * n, "size": 12}, line(ch * n))
            for name, ch in (("e", "e"), ("a", "a"), ("i", "i"), ("o", "o"), ("n", "n"), ("t", "t"), ("W", "W"), ("dot", "."))
            for n in (10, 37, 70) if J.natural(ch * n, "tnr", "mal", 12) < 440]


def exp_size():
    return [(f"size/{ch}{str(s).replace('.', '_')}", {"text": ch * 30, "size": s}, line(ch * 30, size=s))
            for ch in "ea" for s in (9, 10, 10.5, 11, 11.5, 12, 14)]


WORDS = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima".split()


def exp_words():
    return [(f"words/n{n}", {"text": " ".join(WORDS[:n]), "size": 12}, line(" ".join(WORDS[:n]))) for n in (2, 4, 6, 8, 10, 12)]


def exp_both():
    """Justified: the 12 words then `india` again on the next line... the first line holds 10 words; its right end moves in
    1/600 in (2.4 twips) steps by the right indent."""
    text = " ".join(WORDS + WORDS)
    first = J.natural(" ".join(WORDS[:10]), "tnr", "mal", 12)
    out = []
    for step in range(0, 25, 1):
        right = J.TEXT_WIDTH - round(first * 20) - 2 * 20 - round(step * 2.4)
        out.append((f"both/s{step}", {"text": text, "size": 12, "jc": "both", "right": right}, line(text, jc="both", right=right)))
    return out


EXPERIMENTS = {"rep": exp_rep, "size": exp_size, "words": exp_words, "both": exp_both}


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


def measure(directory, names):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        word.Options.PrintBackground = False
        for name in names:
            rows = []
            for cid, params, body in EXPERIMENTS[name]():
                c = J.case(f"u2/{cid}", params, body)
                path = os.path.abspath(os.path.join(directory, cid.replace("/", "_") + ".docx"))
                J.write(path, c)
                prn = path[:-5] + ".prn"
                if os.path.exists(prn):
                    os.remove(prn)
                doc = retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False)
                try:
                    # Background, Append, Range, OutputFileName, From, To, Item, Copies, Pages, PageType, PrintToFile
                    retry(doc.PrintOut, False, False, 0, prn, "", "", 0, 1, "", 0, True)
                    for _ in range(120):
                        if os.path.exists(prn) and os.path.getsize(prn) > 0:
                            break
                        time.sleep(0.25)
                finally:
                    retry(doc.Close, SaveChanges=0)
                time.sleep(0.3)
                rows.append({"id": cid, "params": params, "runs": [[cur, g, adv] for cur, g, adv in P.runs(prn)]})
            with open(os.path.join(directory, f"{name}.json"), "w", encoding="utf-8", newline="\n") as f:
                json.dump({"word": word.Build, "printer": word.ActivePrinter, "rows": rows}, f, ensure_ascii=False)
            print(name, len(rows), "rows", flush=True)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


_FONT = {}


def font(face="tnr"):
    if face not in _FONT:
        from fontTools.ttLib import TTFont
        t = TTFont("C:/Windows/Fonts/" + FACE[face][1])
        _FONT[face] = (t.getBestCmap(), t["hmtx"].metrics, t["head"].unitsPerEm, t["hdmx"].hdmx if "hdmx" in t else {})
    return _FONT[face]


def ppem(size):
    return math.floor(size * 600 / 72 + 0.5)


def design(ch, size, face="tnr"):
    """The design advance in device units (float)."""
    cmap, hmtx, upem, _ = font(face)
    return hmtx[cmap[ord(ch)]][0] * ppem(size) / upem


def hinted(ch, size, face="tnr"):
    cmap, hmtx, upem, hdmx = font(face)
    p = ppem(size)
    if p in hdmx:
        return hdmx[p][cmap[ord(ch)]]
    return math.floor(design(ch, size, face) + 0.5)


def twips_of(ch, size, face="tnr"):
    cmap, hmtx, upem, _ = font(face)
    return hmtx[cmap[ord(ch)]][0] * size * 20 / upem


def rh(x):
    return math.floor(x + 0.5)


def advances(hyp, text, size):
    """Predicted advances of `text` from a line start at device x 0 (the margin, 600)."""
    if hyp == "hint":
        return [hinted(c, size) for c in text]
    xs = [0.0]
    for c in text:
        if hyp == "cum_design":
            xs.append(xs[-1] + design(c, size))
        elif hyp == "twip_hint":  # widths kept in twips from the device widths, positions back to device
            xs.append(xs[-1] + rh(hinted(c, size) * 2.4) / 2.4)
        elif hyp == "twip_design":
            xs.append(xs[-1] + rh(twips_of(c, size)) / 2.4)
        elif hyp == "cum_design_floor":
            xs.append(xs[-1] + design(c, size))
    if hyp == "cum_design_floor":
        pos = [math.floor(x) for x in xs]
    else:
        pos = [rh(x) for x in xs]
    return [b - a for a, b in zip(pos, pos[1:])]


HYPOTHESES = ("hint", "cum_design", "cum_design_floor", "twip_hint", "twip_design")


def line_advances(row):
    """The advances of the test line's glyphs, all runs on the test line's y, as one list from its first glyph; and its start x."""
    runs = row["runs"]
    n = len(row["params"]["text"].replace(" ", "")) if row["params"].get("jc") else len(row["params"]["text"])
    # The test line is the run(s) after `B001 before`: the second y.
    ys = []
    for cur, g, adv in runs:
        if cur[1] not in ys:
            ys.append(cur[1])
    y = ys[1]
    on = [(cur, g, adv) for cur, g, adv in runs if cur[1] == y]
    x0 = on[0][0][0]
    pos = []
    for cur, g, adv in on:
        x = cur[0]
        for a in adv:
            pos.append(x)
            x += a
    pos.append(x)
    return x0, [b - a for a, b in zip(pos, pos[1:])], n


def score(directory, verbose=False):
    data = {}
    for name in EXPERIMENTS:
        path = os.path.join(directory, f"{name}.json")
        if os.path.exists(path):
            with open(path, encoding="utf-8") as f:
                data[name] = [r for r in json.load(f)["rows"] if r["params"].get("jc") is None]
    print(f"{'hypothesis':20} " + " ".join(f"{n:>13}" for n in data))
    for h in HYPOTHESES:
        cells = []
        for name, rows in data.items():
            hit = tot = 0
            for r in rows:
                x0, adv, _ = line_advances(r)
                pred = advances(h, r["params"]["text"], r["params"]["size"])
                k = min(len(adv), len(pred))
                hit += sum(a == b for a, b in zip(adv[:k], pred[:k]))
                tot += k
                if verbose and h == "hint":
                    print(r["id"], x0, "".join("." if a == b else ("+" if a > b else "-") for a, b in zip(adv[:k], pred[:k])))
            cells.append(f"{hit:>6}/{tot:<6}")
        print(f"{h:20} " + " ".join(cells))


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3:] or list(EXPERIMENTS))
    elif len(sys.argv) >= 3 and sys.argv[1] == "score":
        score(sys.argv[2], "-v" in sys.argv)
    else:
        print(__doc__)
