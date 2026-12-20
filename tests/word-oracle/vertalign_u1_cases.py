# -*- coding: utf-8 -*-
"""Word 16 superscript raise, U1 of docs/office/word-vertalign-model.md: hypothesis-driven measurements.

    python -I tests/word-oracle/vertalign_u1_cases.py measure DIR [EXP ...]   build, export to PDF with Word, cache DIR/EXP.json
    python -I tests/word-oracle/vertalign_u1_cases.py score DIR                print hypothesis | hits / N from the cache

Every paragraph is one line at the left margin (A4, margins 1 in, compatibility mode 15, TNR 12 / Malgun Gothic defaults). The raise is
the base character's PDF baseline minus the superscript character's. Experiments (one variable each):
  shape   Calibri, TNR: `H` + superscript `H`, b every 0.5 pt from 8 to 40
  hold    Arial, Courier New, Consolas, Segoe UI, Verdana: as `shape` (data held out from deriving hypotheses)
  line    Calibri: a 12 pt `H`, then a superscript `H` of 8-40 pt every 0.5 pt (does the raise depend on the line's base size?)
  iso     at Calibri 15, 16, TNR 12, 13, 20, Courier New 36, Arial 10: the superscript's characters, the base characters, other fonts
          on the line, line spacing, w:position on the base, the paragraph's y
"""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ealine_cases as E  # noqa: E402
import layout_model_cases as L  # noqa: E402
import vertalign_cases as V  # noqa: E402

FILES = {"tnr": "times.ttf", "cal": "calibri.ttf", "ari": "arial.ttf", "cou": "cour.ttf", "con": "consola.ttf", "seg": "segoeui.ttf",
         "ver": "verdana.ttf", "mal": "malgun.ttf"}
for k in FILES:
    E.FACES.setdefault(k, V.FIT_FACES[k])
SIZES = [8 + k / 2 for k in range(65)]
CONTROLS = [("cal", 15), ("cal", 16), ("tnr", 12), ("tnr", 13), ("tnr", 20), ("cou", 36), ("ari", 10)]


def mark(face, size):
    f = E.FACES[face]
    return f'<w:rPr><w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{f}" w:cs="{f}"/><w:sz w:val="{L.half(size)}"/></w:rPr>'


def p(runs, line=240, rule="auto", pmark=None):
    return V.para("".join(runs), line, rule) if pmark is None else E.para("".join(runs), line, rule, pmark)


def sup(t, face, size, **kw):
    return V.run(t, face, size, "superscript", **kw)


def base(t, face, size, **kw):
    return V.run(t, face, size, **kw)


def spacer(twips):
    return f'<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{twips}" w:lineRule="exact"/></w:pPr></w:p>'


# A paragraph spec: (key, face, b, xml, base index, superscript index) - indices into the line's non-space characters by x.
def exp_shape(faces=("cal", "tnr")):
    return [(f"{f}/{b}", f, b, p([base("H", f, b), sup("H", f, b)]), 0, 1) for f in faces for b in SIZES]


def exp_line():
    return [(f"cal/{b}", "cal", b, p([base("H", "cal", 12), sup("H", "cal", b)]), 0, 1) for b in SIZES]


def exp_iso():
    out = []
    for f, b in CONTROLS:
        k = f"{f}/{b}"
        out.append((f"{k}/control", f, b, p([base("H", f, b), sup("H", f, b)]), 0, 1))
        for ch in ("x", "X", "1"):
            out.append((f"{k}/a:sup={ch}", f, b, p([base("H", f, b), sup(ch, f, b)]), 0, 1))
        out.append((f"{k}/a:sup=가", f, b, p([base("H", f, b), sup("가", f, b, east="mal")]), 0, 1))
        for ch in ("x", "1"):
            out.append((f"{k}/b:base={ch}", f, b, p([base(ch, f, b), sup("H", f, b)]), 0, 1))
        out.append((f"{k}/b:sup-first", f, b, p([sup("H", f, b), base("H", f, b)]), 1, 0))
        out.append((f"{k}/c:tnr12-after", f, b, p([base("H", f, b), sup("H", f, b), base("a", "tnr", 12)]), 0, 1))
        out.append((f"{k}/c:mark=face", f, b, p([base("H", f, b), sup("H", f, b)], pmark=mark(f, b)), 0, 1))
        out.append((f"{k}/d:exact40", f, b, p([base("H", f, b), sup("H", f, b)], 800, "exact"), 0, 1))
        out.append((f"{k}/d:multiple2", f, b, p([base("H", f, b), sup("H", f, b)], 480, "auto"), 0, 1))
        out.append((f"{k}/e:basepos+6hp", f, b, p([base("H", f, b, pos=6), sup("H", f, b)]), 0, 1))
        for tw in (62, 147, 239):
            out.append((f"{k}/g:y+{tw}tw", f, b, spacer(tw) + p([base("H", f, b), sup("H", f, b)]), 0, 1))
    return out


EXPERIMENTS = {"shape": exp_shape, "hold": lambda: exp_shape(("ari", "cou", "con", "seg", "ver")), "line": exp_line, "iso": exp_iso}


def doc_case(name, specs):
    c = V.case(f"u1/{name}", {}, "".join(s[3] for s in specs))
    return c


def retry(fn, *a, **kw):
    for i in range(60):
        try:
            return fn(*a, **kw)
        except Exception as e:  # RPC_E_CALL_REJECTED / server busy
            if getattr(e, "hresult", None) in (-2147418111, -2147417846) or "-2147418111" in str(e):
                time.sleep(0.5)
                continue
            raise
    return fn(*a, **kw)


def pdf_paragraphs(pdf):
    """The lines at the left margin as lists of [char, x, y, size], in drawing order, every page."""
    import pymupdf
    paras, cur = [], None
    with pymupdf.open(pdf) as d:
        for pg, page in enumerate(d):
            for block in page.get_text("rawdict", sort=False)["blocks"]:
                for line in block.get("lines", []):
                    for s in line.get("spans", []):
                        for ch in s.get("chars", []):
                            if not ch["c"].strip():
                                continue
                            x, y = ch["origin"]
                            if x < 73.5 or cur is None:
                                cur = []
                                paras.append(cur)
                            cur.append([ch["c"], round(x, 3), round(y, 3), round(s["size"], 2), pg])
    return paras


def measure(directory, names):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance; other Word windows are not touched
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for name in names:
            specs = EXPERIMENTS[name]()
            c = doc_case(name, specs)
            path = os.path.abspath(os.path.join(directory, f"u1_{name}.docx"))
            L.write_docx8(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            doc = retry(word.Documents.Open, FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                        Visible=False)
            try:
                retry(doc.Repaginate)
                retry(doc.ExportAsFixedFormat, OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0, Range=0,
                      Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False,
                      BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                retry(doc.Close, SaveChanges=0)
            paras = [q for q in pdf_paragraphs(pdf) if "".join(c[0] for c in q) not in ("B001before", "AFTERline")]
            rows = []
            if len(paras) != len(specs):
                print(name, "paragraph count", len(paras), "expected", len(specs))
            for spec, q in zip(specs, paras):
                q = sorted(q, key=lambda c: c[1])
                bi, si = spec[4], spec[5]
                rows.append({"key": spec[0], "face": spec[1], "b": spec[2], "base": q[bi], "sup": q[si],
                             "raise": round(q[bi][2] - q[si][2], 3)})
            with open(os.path.join(directory, f"{name}.json"), "w", encoding="utf-8", newline="\n") as f:
                json.dump({"word": word.Build, "rows": rows}, f, ensure_ascii=False, indent=0)
            print(name, len(rows), "rows", flush=True)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


# ---- hypotheses ------------------------------------------------------------------------------------------------------------------

_M = {}


def met(face):
    if face not in _M:
        from fontTools.ttLib import TTFont
        t = TTFont("C:/Windows/Fonts/" + FILES[face])
        o, h, u = t["OS/2"], t["hhea"], t["head"].unitsPerEm
        _M[face] = dict(u=u, asc=h.ascent / u, desc=-h.descent / u, gap=h.lineGap / u, wa=o.usWinAscent / u, wd=o.usWinDescent / u,
                        sps=o.ySuperscriptYSize / u, spo=o.ySuperscriptYOffset / u)
    return _M[face]


def rh(v):
    """Half points, half up."""
    import math
    return math.floor(v * 2 + 0.5) / 2


def h0(face, b):
    """Current rule: s = rh(sps b); r = rh(min(spo b, A b - wA s)), A = hhea height - usWinDescent."""
    m = met(face)
    s = rh(m["sps"] * b)
    a = m["asc"] + m["desc"] + m["gap"] - m["wd"]
    return rh(min(m["spo"] * b, a * b - m["wa"] * s))


def gdi(face, ppem):
    """Windows GDI tmAscent, tmDescent, tmExternalLeading (pixels) at `ppem`: VDMX yMax, -yMin of the first 1:1 ratio record of
    bCharSet 1 below 255 ppem, else usWinAscent, usWinDescent scaled, half up; leading the hhea height past the Windows height."""
    import math
    from fontTools.ttLib import TTFont
    key = ("t", face)
    if key not in _M:
        _M[key] = TTFont("C:/Windows/Fonts/" + FILES[face])
    t, m = _M[key], met(face)
    sc = lambda v: math.floor(v * ppem + 0.5)  # noqa: E731
    lead = sc(max(0.0, m["asc"] + m["desc"] + m["gap"] - m["wa"] - m["wd"]))
    if "VDMX" in t and ppem < 255:
        v = t["VDMX"]
        for r in v.ratRanges:
            x, y0, y1 = r["xRatio"], r["yStartRatio"], r["yEndRatio"]
            if r["bCharSet"] == 1 and ((x, y0, y1) == (0, 0, 0) or x and y0 <= x <= y1):
                e = v.groups[r["groupIndex"]].get(ppem)
                if e:
                    return e[0], -e[1], lead
                break
    return sc(m["wa"]), sc(m["wd"]), lead


def h8(face, b):
    """§8: r = min(rh(spo b), rh(0.12 (asc + lead)(pb)) - rh(0.12 asc(ps))), p(x) = x * 600/72 half up."""
    import math
    m = met(face)
    s = rh(m["sps"] * b)
    p = lambda x: math.floor(x * 25 / 3 + 0.5)  # noqa: E731
    ab, _, lb = gdi(face, p(b))
    a_s = gdi(face, p(s))[0]
    return min(rh(m["spo"] * b), rh(0.12 * (ab + lb)) - rh(0.12 * a_s))


HYPOTHESES = {
    "H8 min(rh(spo·b), rh(GDI asc+lead @b) − rh(GDI asc @s)), 600 dpi  [shape]": ("shape", lambda r, k: h8(r["face"], r["b"])),
    "H8  [hold]": ("hold", lambda r, k: h8(r["face"], r["b"])),
    "H8  [line]": ("line", lambda r, k: h8(r["face"], r["b"])),
    # name: (experiment, predict(row, rows_by_key) -> predicted raise or None)
    "H0 rh(min(spo·b, A·b − wA·s))  [shape]": ("shape", lambda r, k: h0(r["face"], r["b"])),
    "H0  [hold]": ("hold", lambda r, k: h0(r["face"], r["b"])),
    "Hline raise(run size b' in a 12 pt line) = H0(b')": ("line", lambda r, k: h0(r["face"], r["b"])),
    "Ia raise independent of superscript chars (x, X, 1)": ("iso", lambda r, k: k.get(r["key"].rsplit("/", 1)[0] + "/control")
                                                             if "/a:" in r["key"] and "가" not in r["key"] else None),
    "Ib raise independent of base chars / run order": ("iso", lambda r, k: k.get(r["key"].rsplit("/", 1)[0] + "/control")
                                                       if "/b:" in r["key"] else None),
    "Ic raise independent of other fonts / mark font": ("iso", lambda r, k: k.get(r["key"].rsplit("/", 1)[0] + "/control")
                                                         if "/c:" in r["key"] else None),
    "Id raise independent of line spacing": ("iso", lambda r, k: k.get(r["key"].rsplit("/", 1)[0] + "/control")
                                             if "/d:" in r["key"] else None),
    "Ie base w:position +3 pt only moves the base (raise = control − 3)": ("iso", lambda r, k: k[r["key"].rsplit("/", 1)[0] + "/control"] - 3
                                                   if "/e:" in r["key"] else None),
    "Ig raise independent of the paragraph's y": ("iso", lambda r, k: k.get(r["key"].rsplit("/", 1)[0] + "/control")
                                                  if "/g:" in r["key"] else None),
    "Icontrol control = H0": ("iso", lambda r, k: h0(r["face"], r["b"]) if r["key"].endswith("/control") else None),
    "Icontrol control = H8": ("iso", lambda r, k: h8(r["face"], r["b"]) if r["key"].endswith("/control") else None),
}


def score(directory, verbose=False):
    data = {}
    for name in EXPERIMENTS:
        path = os.path.join(directory, f"{name}.json")
        if os.path.exists(path):
            with open(path, encoding="utf-8") as f:
                data[name] = json.load(f)["rows"]
    print(f"{'hypothesis':62} hits/N   misses (key: predicted→measured)")
    for hname, (exp, fn) in HYPOTHESES.items():
        rows = data.get(exp)
        if not rows:
            continue
        by_key = {r["key"]: r["raise"] for r in rows}
        hits, n, miss = 0, 0, []
        for r in rows:
            pred = fn(r, by_key)
            if pred is None:
                continue
            n += 1
            if abs(pred - r["raise"]) <= 0.1:
                hits += 1
            else:
                miss.append(f"{r['key']}:{pred:g}→{r['raise']:g}")
        shown = " ".join(miss if verbose else miss[:6]) + ("" if verbose or len(miss) <= 6 else f" …+{len(miss) - 6}")
        print(f"{hname:62} {hits:3}/{n:<4} {shown}")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3:] or list(EXPERIMENTS))
    elif len(sys.argv) >= 3 and sys.argv[1] == "score":
        score(sys.argv[2], "-v" in sys.argv)
    else:
        print(__doc__)
