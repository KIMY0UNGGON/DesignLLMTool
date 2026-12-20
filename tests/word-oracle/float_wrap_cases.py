# -*- coding: utf-8 -*-
"""How Word 16 wraps body lines around a floating object (bug records 336-338).

    python -I tests/word-oracle/float_wrap_cases.py run DIR
    python -I tests/word-oracle/float_wrap_cases.py score DIR

Found in the corpus (docs/office/word-corpus-roundtrip.md, "wrap around a floating object"): lo_import__tdf143475_rotated-
Word2007image (a picture turned 75 degrees, wrapSquare bothSides, wp:effectExtent t/b 61.5/60.05 pt) and lo_import__tdf143219_
ContourWrap_rotate (a wps triangle turned 135 degrees, wrapTight with a wp:wrapPolygon, behindDoc). Word puts text on both
sides of each object; the product used the wider side only, wrapped around wp:extent without wp:effectExtent, and did not wrap
around the triangle at all (a wps shape other than a rectangle).

Every case: Letter, 1 inch margins (column x 72..540), Courier New 10 pt (6 pt per character), single spacing. Paragraph 1 holds
the object's anchor and 120 words `wNNN` (4 characters + a space = 30 pt); the object is a wps rectangle 120 x 60 pt, placed
from the column (posH offset G pt) and 24 pt below the paragraph's top, wrapSquare bothSides, distances 0, unless a case says
otherwise. One variable per case:
  gG        left gap G = 12, 18, 23, 24, 30, 36, 48 pt (the right gap is 348 - G)
  rG        the object at the right: right gap G = 12, 24, 36 pt
  mid       G = 150: free spans 150 and 198 pt
  largest   mid with wrapText largest
  long      G = 48 and words of 10 characters (60 pt): no word fits the left span
  eff       G = 60, wp:effectExtent 18 pt on every side
  rot45     G = 100, a:xfrm rot 45 degrees, wp:effectExtent 0
  dist      G = 60, distL = distR = 18 pt
  tri       G = 100, 120 x 120, wrapTight, polygon (0,0) (0,21600) (21600,21600): the lower left half
  tri_d     tri with distL = distR = 12 pt
  tri_thr   tri with wrapThrough
  tri_r90   tri turned 90 degrees (a:xfrm rot 5400000)
Hypotheses:
  H1  bothSides: Word fills every free span beside the object, left to right, each span a line of its own: mid has text left
      (72..222) and right (342..540) of the object on each line it overlaps; largest only right
  H2  a span takes text when its first word fits (no minimum width): gG has text left for G >= 24 (`wNNN` 24 pt), none for G < 24
  H3  a span too narrow for the next word stays empty and the word goes to the next span (long: left spans empty)
  H4  the object takes wp:extent grown by wp:effectExtent from text, the rotation itself nothing (eff: spans 72..114 and
      270..540, rows 18 pt taller on each side; rot45: spans as an unturned object, 72..172 and 292..540)
  H5  tight and through: a line is kept from the part of the polygon (21600 units across wp:extent, turned with a:xfrm rot about
      the extent's centre) within the line's height, grown by distL and distR (tri: left span 72..172, right span from
      172 + (line bottom - object top); tri_d 12 pt further; tri_thr as tri; tri_r90 the turned triangle)
  H2' a span narrower than 18 pt takes no text, whatever the font size (round 2-4: gG 25..29, rG, s2_*, s8_*, f5_*, f20_*)
Measured 2026-12-19 (50 documents): H1 held (mid, largest), H2 refuted (s2_g13..s2_g17.9 empty though `ab` fits), H2' held
(17.9 empty, 18 filled, at 5, 10 and 20 pt), H3 held (g24, s8_g48, long), H4 held (eff, rot45), H5 held (tri, tri_d, tri_thr,
tri_r90). Details: docs/office/word-layout-model.md §4.16.
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

EMU = 12700
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
      'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
      'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
      'xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" '
      'xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"')
SECT = ('<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
        'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>')
LOWER_LEFT = [(0, 0), (0, 21600), (21600, 21600), (0, 0)]


def shape(g, w=120, h=60, wrap="wrapSquare", text="bothSides", eff=0, rot=0, dist=(0, 0), polygon=LOWER_LEFT, y=24):
    """A wps rectangle `w` x `h` pt, `g` pt right of the column's left and `y` pt below its paragraph's top."""
    poly = ""
    if wrap in ("wrapTight", "wrapThrough") and polygon:
        pts = "".join(f'<wp:{"start" if k == 0 else "lineTo"} x="{x}" y="{yy}"/>' for k, (x, yy) in enumerate(polygon))
        poly = f'<wp:wrapPolygon edited="1">{pts}</wp:wrapPolygon>'
    wrap_el = f'<wp:{wrap} wrapText="{text}">{poly}</wp:{wrap}>'
    e = eff * EMU
    r = f' rot="{rot}"' if rot else ""
    return (f'<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="{dist[0] * EMU}" distR="{dist[1] * EMU}" simplePos="0" '
            f'relativeHeight="2" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
            f'<wp:positionH relativeFrom="column"><wp:posOffset>{round(g * EMU)}</wp:posOffset></wp:positionH>'
            f'<wp:positionV relativeFrom="paragraph"><wp:posOffset>{y * EMU}</wp:posOffset></wp:positionV>'
            f'<wp:extent cx="{w * EMU}" cy="{h * EMU}"/><wp:effectExtent l="{e}" t="{e}" r="{e}" b="{e}"/>{wrap_el}'
            f'<wp:docPr id="1" name="S1"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData '
            f'uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr>'
            f'<a:xfrm{r}><a:off x="0" y="0"/><a:ext cx="{w * EMU}" cy="{h * EMU}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/>'
            f'</a:prstGeom><a:solidFill><a:srgbClr val="BBBBBB"/></a:solidFill></wps:spPr><wps:bodyPr/></wps:wsp>'
            f'</a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>')


def words(n=120, size=4):
    if size == 2:
        return " ".join(chr(97 + k // 26 % 26) + chr(97 + k % 26) for k in range(n))
    return " ".join(f"w{k:03d}".ljust(size, "x") for k in range(1, n + 1))


def body(obj, size=4, half_points=None, n=120):
    rpr = f'<w:rPr><w:sz w:val="{half_points}"/></w:rPr>' if half_points else ''
    return f'<w:p>{obj}<w:r>{rpr}<w:t xml:space="preserve">{words(n, size)}</w:t></w:r></w:p>' + SECT


CASES = {f"g{g}": body(shape(g)) for g in (12, 18, 23, 24, 30, 36, 48)}
CASES.update({f"r{g}": body(shape(468 - 120 - g)) for g in (12, 24, 36)})
CASES.update({
    "mid": body(shape(150)),
    "largest": body(shape(150, text="largest")),
    "long": body(shape(48), size=10),
    "eff": body(shape(60, eff=18)),
    "rot45": body(shape(100, rot=2700000)),
    "dist": body(shape(60, dist=(18, 18))),
    "tri": body(shape(100, h=120, wrap="wrapTight")),
    "tri_d": body(shape(100, h=120, wrap="wrapTight", dist=(12, 12))),
    "tri_thr": body(shape(100, h=120, wrap="wrapThrough")),
    "tri_r90": body(shape(100, h=120, wrap="wrapTight", rot=5400000)),
    # Round 2: the narrowest span that takes text.
    **{f"g{g}": body(shape(g)) for g in (25, 26, 27, 28, 29)},
    **{f"r{g}": body(shape(468 - 120 - g)) for g in (25, 29, 30)},
    **{f"s2_g{g}": body(shape(g), size=2) for g in (12, 13, 17, 18, 24)},
    **{f"s8_g{g}": body(shape(g), size=8) for g in (48, 50, 53, 54)},
    **{f"s2_g{g}": body(shape(g), size=2) for g in (17.5, 17.9)},
    **{f"s2_r{g}": body(shape(468 - 120 - g), size=2) for g in (13, 17, 17.9, 18)},
    # Round 3: the narrowest span against the font size (20 pt: `ab` 24 pt; 5 pt: `ab` 6 pt).
    **{f"f20_g{g}": body(shape(g), size=2, half_points=40) for g in (25, 30, 37)},
    **{f"f5_g{g}": body(shape(g), size=2, half_points=10, n=600) for g in (9, 15, 17.9, 18)},
})


def write(path, xml_body):
    styles = (HEAD + '<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault>'
              '<w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:eastAsia="Courier New" w:cs="Courier New"/><w:sz w:val="20"/>'
              '</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault>'
              '</w:docDefaults></w:styles>')
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>',
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>',
        "word/document.xml": HEAD + f'<w:document {NS}><w:body>{xml_body}</w:body></w:document>',
        "word/styles.xml": styles,
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


def export(directory, only=None):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance; a running Word is not touched
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for cid, xml_body in CASES.items():
            if only and cid not in only:
                continue
            path = os.path.abspath(os.path.join(directory, f"fw_{cid}.docx"))
            write(path, xml_body)
            doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
            finally:
                JB.retry(doc.Close, SaveChanges=0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


def segments(pdf, gap=10.0):
    """Each line of page 1 as (baseline, [(x0, x1, text)]): its characters split where the space between two exceeds `gap`."""
    import pymupdf
    chars = []
    with pymupdf.open(pdf) as d:
        for b in d[0].get_text("rawdict")["blocks"]:
            for ln in b.get("lines", []):
                for s in ln["spans"]:
                    for ch in s["chars"]:
                        chars.append((round(ch["origin"][1], 2), ch["origin"][0], ch["bbox"][2], ch["c"]))
        drawings = [tuple(round(v, 2) for v in p["rect"]) for p in d[0].get_drawings()]
    chars.sort()
    rows = []
    for c in chars:
        if rows and abs(rows[-1][0] - c[0]) <= 0.5:
            rows[-1][1].append(c)
        else:
            rows.append((c[0], [c]))
    out = []
    for y, cs in rows:
        cs.sort(key=lambda c: c[1])
        segs = [[cs[0]]]
        for a, b in zip(cs, cs[1:]):
            (segs.append([b]) if b[1] - a[2] > gap else segs[-1].append(b))
        out.append((y, [(round(s[0][1], 2), round(s[-1][2], 2), "".join(c[3] for c in s).strip()) for s in segs]))
    return out, drawings


def score(directory):
    for cid in CASES:
        pdf = os.path.join(directory, f"fw_{cid}.pdf")
        if not os.path.exists(pdf):
            continue
        lines, drawings = segments(pdf)
        print(f"== {cid} drawings {drawings[:3]}")
        for y, segs in lines[:16]:
            print(f"  {y:7.2f} " + " | ".join(f"{x0:.2f}-{x1:.2f} {t[:5]}..{t[-5:]}" for x0, x1, t in segs))


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "run":
        export(sys.argv[2], sys.argv[3].split(",") if len(sys.argv) > 3 else None)
        score(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "score":
        score(sys.argv[2])
    else:
        print(__doc__)
