# -*- coding: utf-8 -*-
"""Word 16 equation (OMML) boxes, docs/office/word-math-model.md: hypothesis-driven measurements.

    python -I tests/word-oracle/omml_cases.py measure DIR [EXP ...]   build, export to PDF with Word, cache DIR/EXP.json
    python -I tests/word-oracle/omml_cases.py score DIR [-v]           print hypothesis | hits / N from the cache
    python -I tests/word-oracle/omml_cases.py dump DIR EXP [KEY]       print the measured rows

A4, margins 1 in, TNR 12 text, spacing 0, single lines. Each case is three paragraphs: "MM" (TNR 12), the equation paragraph, "NN"
(TNR 12); a page break comes before every 8th case. The equation's line is (NN baseline - MM baseline) - 13.8 pt (two TNR 12 halves);
its main baseline is the baseline of the leading Cambria Math `x` of every case. Experiments (one variable each):
  disp12  display (m:oMathPara), 12 pt math runs            struct  all structures
  disp11  as disp12 at 11 pt                                  size
  disp20  as disp12 at 20 pt                                  size (scaling)
  inl12   inline: TNR "aa " + m:oMath + " bb" in one paragraph, 12 pt  display vs inline
  lone12  the paragraph holds only m:oMath (no m:oMathPara), 12 pt   is a lone equation display?
"""
import json
import math
import os
import sys
import time
import zipfile

XML_HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"')


# ---- OMML builders ---------------------------------------------------------------------------------------------------------------
class M:
    size = 12

    @classmethod
    def r(cls, t):
        hp = int(round(cls.size * 2))
        return (f'<m:r><w:rPr><w:rFonts w:ascii="Cambria Math" w:hAnsi="Cambria Math"/><w:sz w:val="{hp}"/><w:szCs w:val="{hp}"/>'
                f'</w:rPr><m:t xml:space="preserve">{t}</m:t></m:r>')


def e(x, tag="e"):
    return f"<m:{tag}>{x}</m:{tag}>"


def r(t):
    return M.r(t)


def frac(n, d, kind=None):
    pr = f'<m:fPr><m:type m:val="{kind}"/></m:fPr>' if kind else ""
    return f"<m:f>{pr}{e(n, 'num')}{e(d, 'den')}</m:f>"


def ssup(b, s):
    return f"<m:sSup>{e(b)}{e(s, 'sup')}</m:sSup>"


def ssub(b, s):
    return f"<m:sSub>{e(b)}{e(s, 'sub')}</m:sSub>"


def ssubsup(b, lo, hi):
    return f"<m:sSubSup>{e(b)}{e(lo, 'sub')}{e(hi, 'sup')}</m:sSubSup>"


def nary(ch, lo, hi, body, loc=None):
    pr = f'<m:chr m:val="{ch}"/>' if ch else ""
    if loc:
        pr += f'<m:limLoc m:val="{loc}"/>'
    return f"<m:nary><m:naryPr>{pr}</m:naryPr>{e(lo, 'sub')}{e(hi, 'sup')}{e(body)}</m:nary>"


def rad(x, deg=None):
    pr = "" if deg else '<m:radPr><m:degHide m:val="1"/></m:radPr>'
    return f"<m:rad>{pr}{e(deg or '', 'deg')}{e(x)}</m:rad>"


def delim(x, beg=None, end=None):
    pr = (f'<m:begChr m:val="{beg}"/>' if beg is not None else "") + (f'<m:endChr m:val="{end}"/>' if end is not None else "")
    return f"<m:d><m:dPr>{pr}</m:dPr>{e(x)}</m:d>"


def matrix(rows):
    n = len(rows[0])
    pr = f'<m:mPr><m:mcs><m:mc><m:mcPr><m:count m:val="{n}"/><m:mcJc m:val="center"/></m:mcPr></m:mc></m:mcs></m:mPr>'
    return "<m:m>" + pr + "".join("<m:mr>" + "".join(e(r(c)) for c in row) + "</m:mr>" for row in rows) + "</m:m>"


def eqarr(rows):
    return "<m:eqArr>" + "".join(e(x) for x in rows) + "</m:eqArr>"


def acc(x, ch=None):
    pr = f'<m:accPr><m:chr m:val="{ch}"/></m:accPr>' if ch else ""
    return f"<m:acc>{pr}{e(x)}</m:acc>"


def bar(x, pos="top"):
    return f'<m:bar><m:barPr><m:pos m:val="{pos}"/></m:barPr>{e(x)}</m:bar>'


def limlow(x, lim):
    return f"<m:limLow>{e(x)}{e(lim, 'lim')}</m:limLow>"


def func(name, x):
    return f"<m:func>{e(r(name), 'fName')}{e(x)}</m:func>"


def structures():
    """(key, OMML after the leading `x=`). Each is evaluated at the current M.size."""
    return [
        ("plain", r("y+1")),
        ("sup", ssup(r("y"), r("2"))),
        ("sub", ssub(r("y"), r("0"))),
        ("subsup", ssubsup(r("y"), r("i"), r("2"))),
        ("frac", frac(r("a+b"), r("2"))),
        ("frac_xy", frac(r("y"), r("x"))),
        ("frac_lin", frac(r("a"), r("b"), "lin")),
        ("frac_skw", frac(r("a"), r("b"), "skw")),
        ("frac_nobar", frac(r("n"), r("k"), "noBar")),
        ("frac2", frac(frac(r("a"), r("b")), r("c"))),
        ("sum", nary("∑", r("i=1"), r("n"), r("a"))),
        ("sum_nolim", nary("∑", "", "", r("a"))),
        ("int", nary("", r("0"), r("1"), r("t"))),
        ("sum_subsup", nary("∑", r("i"), r("n"), r("a"), "subSup")),
        ("rad", rad(r("u"))),
        ("rad_deg", rad(r("v"), r("3"))),
        ("rad_frac", rad(frac(r("a"), r("b")))),
        ("paren", delim(r("y"))),
        ("paren_frac", delim(frac(r("a"), r("b")))),
        ("brack_frac2", delim(frac(frac(r("a"), r("b")), r("c")), "[", "]")),
        ("mat2", delim(matrix([["a", "b"], ["c", "d"]]))),
        ("mat3", matrix([["a", "b", "c"], ["d", "e", "f"], ["g", "h", "i"]])),
        ("eqarr2", eqarr([r("p"), r("q")])),
        ("hat", acc(r("w"))),
        ("vec", acc(r("v"), "⃗")),
        ("bar", bar(r("w"))),
        ("lim", f"<m:func>{e(limlow(r('lim'), r('n→∞')), 'fName')}{e(r('a'))}</m:func>"),
        ("sin", func("sin", r("y"))),
    ]


def para_math(body, mode):
    omath = f"<m:oMath>{r('x=')}{body}</m:oMath>"
    if mode == "disp":
        return f"<w:p><m:oMathPara>{omath}</m:oMathPara></w:p>"
    if mode == "lone":
        return f"<w:p>{omath}</w:p>"
    return f'<w:p><w:r><w:t xml:space="preserve">aa </w:t></w:r>{omath}<w:r><w:t xml:space="preserve"> bb</w:t></w:r></w:p>'


def text_para(t, page_break=False):
    pb = "<w:pPr><w:pageBreakBefore/></w:pPr>" if page_break else ""
    return f"<w:p>{pb}<w:r><w:t>{t}</w:t></w:r></w:p>"


def exp(mode, size):
    def build():
        M.size = size
        return [(k, mode, size, x) for k, x in structures()]
    return build


EXPERIMENTS = {"disp12": exp("disp", 12), "disp11": exp("disp", 11), "disp20": exp("disp", 20), "inl12": exp("inl", 12),
               "lone12": exp("lone", 12), "inl11": exp("inl", 11)}

STYLES = (XML_HEAD + f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" '
          'w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/>'
          '<w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" '
          'w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal">'
          '<w:name w:val="Normal"/></w:style></w:styles>')
SETTINGS = (XML_HEAD + f'<w:settings {NS}><m:mathPr><m:mathFont m:val="Cambria Math"/><m:brkBin m:val="before"/>'
            '<m:brkBinSub m:val="--"/><m:smallFrac m:val="0"/><m:dispDef/><m:lMargin m:val="0"/><m:rMargin m:val="0"/>'
            '<m:defJc m:val="centerGroup"/><m:wrapIndent m:val="1440"/><m:intLim m:val="subSup"/><m:naryLim m:val="undOvr"/>'
            '</m:mathPr><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
            'w:val="15"/></w:compat></w:settings>')


def write_docx(path, specs):
    body = []
    for i, s in enumerate(specs):
        body.append(text_para("MM", i > 0 and i % 8 == 0))
        body.append(para_math(s[3], s[1]))
        body.append(text_para("NN"))
    sect = ('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>')
    doc = XML_HEAD + f"<w:document {NS}><w:body>{''.join(body)}{sect}</w:body></w:document>"
    rels = ('<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
            '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>')
    ct = ('<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
          '<Default Extension="xml" ContentType="application/xml"/>'
          '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
          '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
          '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", XML_HEAD + f'<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{ct}</Types>')
        z.writestr("_rels/.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", XML_HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>')
        z.writestr("word/document.xml", doc)
        z.writestr("word/styles.xml", STYLES)
        z.writestr("word/settings.xml", SETTINGS)


def retry(fn, *a, **kw):
    for _ in range(60):
        try:
            return fn(*a, **kw)
        except Exception as ex:  # RPC_E_CALL_REJECTED / server busy
            if getattr(ex, "hresult", None) in (-2147418111, -2147417846) or "-2147418111" in str(ex):
                time.sleep(0.5)
                continue
            raise
    return fn(*a, **kw)


def pdf_items(pdf):
    """Per page: characters [c, x, y(baseline), size, font, bbox] and filled/stroked rectangles and lines [x0, y0, x1, y1]."""
    import pymupdf
    pages = []
    with pymupdf.open(pdf) as d:
        for page in d:
            chars = []
            for block in page.get_text("rawdict", sort=False)["blocks"]:
                for line in block.get("lines", []):
                    for s in line.get("spans", []):
                        for ch in s.get("chars", []):
                            if not ch["c"].strip():
                                continue
                            x, y = ch["origin"]
                            chars.append([ch["c"], round(x, 3), round(y, 3), round(s["size"], 3), s["font"],
                                          [round(v, 3) for v in ch["bbox"]]])
            draws = []
            for dr in page.get_drawings():
                for it in dr["items"]:
                    if it[0] == "re":
                        rc = it[1]
                        draws.append(["re", round(rc.x0, 3), round(rc.y0, 3), round(rc.x1, 3), round(rc.y1, 3), dr.get("width")])
                    elif it[0] == "l":
                        draws.append(["l", round(it[1].x, 3), round(it[1].y, 3), round(it[2].x, 3), round(it[2].y, 3), dr.get("width")])
                    elif it[0] in ("c", "qu"):
                        pts = it[1:]
                        xs = [p.x for p in pts if hasattr(p, "x")] or [0]
                        ys = [p.y for p in pts if hasattr(p, "y")] or [0]
                        draws.append([it[0], round(min(xs), 3), round(min(ys), 3), round(max(xs), 3), round(max(ys), 3), dr.get("width")])
            pages.append({"chars": chars, "draws": draws})
    return pages


def split_cases(pages, specs):
    """Rows: each case's MM / NN baselines and the items between them."""
    rows, i = [], 0
    for pg, page in enumerate(pages):
        chars = sorted(page["chars"], key=lambda c: (c[2], c[1]))
        marks = [c for c in chars if c[0] in "MN" and "Times" in c[4] and abs(c[1] - 72) < 1.5]
        mm = [c for c in marks if c[0] == "M"]
        nn = [c for c in marks if c[0] == "N"]
        for a in mm:
            b = next((n for n in nn if n[2] > a[2]), None)
            if b is None or i >= len(specs):
                continue
            inside = [c for c in chars if c not in marks and a[2] < c[2] < b[2]]
            draws = [d for d in page["draws"] if a[2] - 2 < d[2] and d[4] < b[2]]
            s = specs[i]
            rows.append({"key": s[0], "mode": s[1], "size": s[2], "page": pg, "mm": a[2], "nn": b[2], "chars": inside, "draws": draws})
            i += 1
    return rows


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
            path = os.path.abspath(os.path.join(directory, f"omml_{name}.docx"))
            write_docx(path, specs)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            doc = retry(word.Documents.Open, FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                retry(doc.Repaginate)
                retry(doc.ExportAsFixedFormat, OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0, Range=0,
                      Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False,
                      BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                retry(doc.Close, SaveChanges=0)
            rows = split_cases(pdf_items(pdf), specs)
            if len(rows) != len(specs):
                print(name, "cases found", len(rows), "expected", len(specs))
            for row in rows:
                derive(row)
            with open(os.path.join(directory, f"{name}.json"), "w", encoding="utf-8", newline="\n") as f:
                json.dump({"word": word.Build, "rows": rows}, f, ensure_ascii=False, indent=0)
            print(name, len(rows), "rows", flush=True)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


TNR_LINE = 13.8  # TNR 12: (1825 + 443 + 87) / 2048 * 12, Word's single line
TNR_BELOW = 443 / 2048 * 12  # usWinDescent


def derive(row):
    """line: the equation paragraph's line height; above / below: its parts about the main baseline (the leading x)."""
    row["line"] = round(row["nn"] - row["mm"] - TNR_LINE, 3)
    xs = [c for c in row["chars"] if c[0] in ("x", "\U0001d465") and "Cambria" in c[4]]
    if xs:
        base = xs[0][2]
        row["base"] = base
        row["above"] = round(base - row["mm"] - TNR_BELOW, 3)
        row["below"] = round(row["line"] - row["above"], 3)
        row["x0"] = xs[0][1]


# ---- font -----------------------------------------------------------------------------------------------------------------------
_F = {}


def font():
    if not _F:
        from fontTools.ttLib import TTCollection
        t = next(f for f in TTCollection("C:/Windows/Fonts/cambria.ttc").fonts if "MATH" in f)
        mc = t["MATH"].table.MathConstants
        _F["u"] = t["head"].unitsPerEm
        _F["c"] = {k: getattr(getattr(mc, k), "Value", getattr(mc, k)) for k in vars(mc)}
        h = t["hhea"]
        _F["asc"], _F["desc"], _F["gap"] = h.ascent, -h.descent, h.lineGap
        gs = t.getGlyphSet()
        from fontTools.pens.boundsPen import BoundsPen
        cmap = t.getBestCmap()
        _F["box"] = {}
        for ch in "xyab2n0123icdefghuvpqwkt+=()[]∑∫√lmsn→∞":
            g = cmap.get(ord(chr(0x1D44E + ord(ch) - 97) if "a" <= ch <= "z" and ch != "h" else ch))
            if g is None:
                continue
            p = BoundsPen(gs)
            gs[g].draw(p)
            b = p.bounds or (0, 0, 0, 0)
            _F["box"][ch] = (b[3], -b[1], gs[g].width)
    return _F


def k(name, size):
    f = font()
    return f["c"][name] / f["u"] * size


def ink(text, size):
    f = font()
    hs = [f["box"].get(ch, (0, 0, 0)) for ch in text]
    return max(h[0] for h in hs) / f["u"] * size, max(h[1] for h in hs) / f["u"] * size


def text_line(size):
    """Cambria Math line of a plain run: hhea ascender + descender + line gap (Word: the gap lies above the baseline)."""
    f = font()
    return (f["asc"] + f["desc"] + f["gap"]) / f["u"] * size


# ---- hypotheses ------------------------------------------------------------------------------------------------------------------
# Each predicts (predicted, measured) for a row, or None when it does not apply. Tolerance 0.5 pt (sizes 0.15 pt).
ITALIC = {chr(0x1D44E + i): chr(97 + i) for i in range(26)}
ITALIC["\u210e"] = "h"


def chars(row, size=None):
    """Cambria Math characters of the row other than the leading `x=`: [plain char, dx, rise, size]."""
    out = []
    for c in row["chars"]:
        if "Cambria" not in c[4] or (abs(c[1] - row["x0"]) < 0.01 and abs(c[2] - row["base"]) < 0.01):
            continue
        if c[0] == "=" and abs(c[2] - row["base"]) < 0.01 and c[1] - row["x0"] < 12:
            continue
        out.append([ITALIC.get(c[0], c[0]), c[1] - row["x0"], round(row["base"] - c[2], 3), c[3]])
    return [c for c in out if size is None or abs(c[3] - size) < 0.5]


def floor_half(v):
    return math.floor(v * 2) / 2


def h_lone(row, data):
    """A paragraph holding only m:oMath is laid out as display math (m:oMathPara): same line."""
    other = {r_["key"]: r_ for r_ in data["disp12"]}.get(row["key"])
    return (other["line"], row["line"]) if other else None


def h_plain(row, data):
    return (text_line(row["size"]), row["line"]) if row["key"] in ("plain", "hat", "bar", "sup", "sub", "subsup") else None


def h_script_size(row, data):
    """Scripts (sub/sup, n-ary limits, degree, lower limit) are floor-half(ScriptScriptPercentScaleDown 60% of s), 600 dpi."""
    if row["key"] not in ("sup", "sub", "subsup", "sum", "int", "rad_deg", "lim"):
        return None
    small = [c[3] for c in chars(row) if c[3] < row["size"] - 1]
    return (floor_half(row["size"] * 0.6), min(small)) if small else None


def h_inline_frac_size(row, data):
    """An inline fraction's parts are floor-half(ScriptPercentScaleDown 73% of s); a display fraction's keep s (also nested)."""
    if row["key"] not in ("frac", "frac_xy"):
        return None
    sizes = [c[3] for c in chars(row)]
    want = row["size"] if row["mode"] == "disp" else floor_half(row["size"] * 0.73)
    return (want, max(sizes))


def h_num_shift(row, data):
    """Fraction numerator rise = FractionNumerator(DisplayStyle)ShiftUp; denominator drop = FractionDenominator(DisplayStyle)ShiftDown."""
    if row["key"] != "frac":
        return None
    up = k("FractionNumeratorDisplayStyleShiftUp" if row["mode"] == "disp" else "FractionNumeratorShiftUp", row["size"])
    return (up, max(c[2] for c in chars(row)))


def h_den_shift(row, data):
    if row["key"] != "frac":
        return None
    down = k("FractionDenominatorDisplayStyleShiftDown" if row["mode"] == "disp" else "FractionDenominatorShiftDown", row["size"])
    return (down, -min(c[2] for c in chars(row)))


def h_bar(row, data):
    """The fraction bar is centred on AxisHeight."""
    if row["key"] != "frac" or not row["draws"]:
        return None
    d = row["draws"][0]
    return (k("AxisHeight", row["size"]), row["base"] - (d[2] + d[4]) / 2)


def h_sup(row, data):
    """Superscript rise = SuperscriptShiftUp; subscript drop = SubscriptShiftDown (no baseline drop for a character base)."""
    if row["key"] not in ("sup", "sub"):
        return None
    c = [c for c in chars(row) if c[3] < row["size"] - 1][0]
    return (k("SuperscriptShiftUp", row["size"]), c[2]) if row["key"] == "sup" else (k("SubscriptShiftDown", row["size"]), -c[2])


def h_above_frac(row, data):
    """Line above the baseline = the box's ink top + MathLeading (fraction: shift + numerator ink)."""
    if row["key"] not in ("frac", "frac_xy") or row["mode"] != "disp":
        return None
    s = row["size"]
    num = "a+b" if row["key"] == "frac" else "y"
    up = k("FractionNumeratorDisplayStyleShiftUp", s)
    return (up + ink(num, s)[0] + k("MathLeading", s), row["above"])


def h_matrix_pitch(row, data):
    """Matrix rows (cells centred) are the plain math line apart."""
    if row["key"] != "mat3":
        return None
    rises = sorted({round(c[2] + 0.0, 2) for c in chars(row) if c[0] in "ac"})
    a = [c[2] for c in chars(row) if c[0] == "a"][0]
    d = [c[2] for c in chars(row) if c[0] == "d"][0]
    return (text_line(row["size"]), a - d - (ink("d", row["size"])[0] - ink("a", row["size"])[0]) / 2)


HYPOTHESES = {
    "Hlone lone m:oMath line = display line": ("lone12", h_lone, 0.01),
    "H1 plain line = Cambria Math hhea asc+desc+gap  [disp11]": ("disp11", h_plain, 0.5),
    "H1  [disp12]": ("disp12", h_plain, 0.5),
    "H1  [disp20]": ("disp20", h_plain, 0.5),
    "H2 script size = floor½(0.6 s)  [disp11]": ("disp11", h_script_size, 0.15),
    "H2  [disp12]": ("disp12", h_script_size, 0.15),
    "H2  [disp20]": ("disp20", h_script_size, 0.15),
    "H2  [inl12]": ("inl12", h_script_size, 0.15),
    "H3 fraction part size: display s, inline floor½(0.73 s)  [disp12]": ("disp12", h_inline_frac_size, 0.15),
    "H3  [inl12]": ("inl12", h_inline_frac_size, 0.15),
    "H3  [inl11]": ("inl11", h_inline_frac_size, 0.15),
    "H4 numerator rise = MATH shift up  [disp11]": ("disp11", h_num_shift, 0.2),
    "H4  [disp20]": ("disp20", h_num_shift, 0.2),
    "H4  [inl12]": ("inl12", h_num_shift, 0.2),
    "H5 denominator drop = MATH shift down  [disp20]": ("disp20", h_den_shift, 0.2),
    "H5  [inl12]": ("inl12", h_den_shift, 0.2),
    "H6 bar centre = AxisHeight  [disp12]": ("disp12", h_bar, 0.2),
    "H6  [disp20]": ("disp20", h_bar, 0.2),
    "H7 sup/sub shift = SuperscriptShiftUp / SubscriptShiftDown  [disp12]": ("disp12", h_sup, 0.2),
    "H7  [disp20]": ("disp20", h_sup, 0.2),
    "H8 above = ink top + MathLeading (display fraction)  [disp11]": ("disp11", h_above_frac, 0.5),
    "H8  [disp12]": ("disp12", h_above_frac, 0.5),
    "H8  [disp20]": ("disp20", h_above_frac, 0.5),
    "H9 matrix row pitch = plain line  [disp12]": ("disp12", h_matrix_pitch, 0.5),
    "H9  [disp20]": ("disp20", h_matrix_pitch, 0.5),
}


def load(directory):
    data = {}
    for name in EXPERIMENTS:
        path = os.path.join(directory, f"{name}.json")
        if os.path.exists(path):
            with open(path, encoding="utf-8") as f:
                data[name] = json.load(f)["rows"]
                for r_ in data[name]:
                    derive(r_)
    return data


def score(directory, verbose=False):
    data = load(directory)
    print(f"{'hypothesis':66} hits/N   misses (key: predicted→measured)")
    for hname, (expn, fn, tol) in HYPOTHESES.items():
        rows = data.get(expn)
        if not rows:
            continue
        hits, n, miss = 0, 0, []
        for r_ in rows:
            got = fn(r_, data)
            if got is None:
                continue
            pred, meas = got
            n += 1
            if abs(pred - meas) <= tol:
                hits += 1
            else:
                miss.append(f"{r_['key']}:{pred:.2f}→{meas:.2f}")
        shown = " ".join(miss if verbose else miss[:6]) + ("" if verbose or len(miss) <= 6 else f" …+{len(miss) - 6}")
        print(f"{hname:66} {hits:3}/{n:<4} {shown}")


def dump(directory, name, key=None):
    for r_ in load(directory).get(name, []):
        if key and r_["key"] != key:
            continue
        print(f"{r_['key']:12} line {r_['line']:7.2f} above {r_.get('above', 0):6.2f} below {r_.get('below', 0):6.2f}")
        if key:
            for c in r_["chars"]:
                print("   ", c)
            for d in r_["draws"]:
                print("   ", d)


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3:] or list(EXPERIMENTS))
    elif len(sys.argv) >= 3 and sys.argv[1] == "score":
        score(sys.argv[2], "-v" in sys.argv)
    elif len(sys.argv) >= 4 and sys.argv[1] == "dump":
        dump(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) > 4 else None)
    else:
        print(__doc__)
