# -*- coding: utf-8 -*-
"""Measure how Word 16 places a picture and the lines around it, for the picture rules of the DOCX layout.

    & "$env:LOCALAPPDATA\\Programs\\Python\\Python314\\python.exe" -I tests/word-oracle/picture_cases.py OUT_DIR > result.json

Each case is one DOCX of N_PARA one-line paragraphs (Times New Roman, the document default, space after 6 pt, space before 0, A4 with
72 pt margins). Paragraph PICTURE_INDEX carries a picture (144 x 72 pt, or 144 x 108 pt when anchored): inline, or anchored to its
paragraph with a wrap (topAndBottom with distT/distB) and a zero offset. Word is opened invisible and read-only (`DispatchEx`,
never the user's windows), exports the case to PDF, and quits in `finally`.

Two readings are taken for each paragraph:
- Word's `Range.Information(6)` (vertical position). Word returns it rounded to the nearest 0.5 pt (the device grid at 144 dpi).
- The PDF text origin (baseline) and the picture box, from PyMuPDF. The PDF keeps the layout's own values to about 0.06 pt (the
  consecutive differences of one-line paragraphs alternate between 18.60 and 18.72 pt, and their mean is 18.654). The first
  paragraph sits at the top margin, so its baseline offset (10.32 pt for Times New Roman 11 pt, single: line gap plus ascent)
  gives every other top of the case, to the same precision, without a least-squares fit.

The script prints OUT_DIR/picture_cases.json (all readings) and a summary table to stdout. The summary's derived values are the
ones the Rust unit tests in crates/flow/src/layout.rs (`an_inline_picture_stands_on_the_baseline_...`,
`a_multiple_spacing_adds_...`, `a_paragraph_relative_object_starts_...`) rely on, and docs/office/word-axes2.md records them.
"""
import ctypes
import datetime
import json
import os
import re
import struct
import sys
import tempfile
import zipfile
import zlib
from xml.sax.saxutils import escape

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
R_NS = 'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
WP_NS = 'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"'
A_NS = 'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"'
PIC_NS = 'xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"'
EMU_PER_PT = 12700
N_PARA = 8
PICTURE_INDEX = 4
PAGE_TOP_PT = 72.0
SPACE_AFTER_PT = 6.0
PLAIN_BASELINE_OFFSET_PT = 10.32  # Times New Roman 11 pt, single: line gap + ascent, measured on the first page
WD_VERTICAL_POSITION = 6
WD_ACTIVE_END_PAGE = 3
WD_STATISTIC_PAGES = 2
WD_EXPORT_PDF = 17

# name -> (w:line, w:lineRule): single, 1.5, double, exactly 20 pt, at least 20 pt, at least 100 pt
RULES = {
    "single": (240, "auto"),
    "1.5": (360, "auto"),
    "double": (480, "auto"),
    "exact20": (400, "exact"),
    "atleast20": (400, "atLeast"),
    "atleast100": (2000, "atLeast"),
}

CASES = [
    # name, font, size (half points), picture (None = plain), line rule name
    ("plain_single", "Times New Roman", 22, None, "single"),
    ("inline144x72_single", "Times New Roman", 22, dict(kind="inline", cw=144, ch=72), "single"),
    ("inline144x72_14pt", "Times New Roman", 28, dict(kind="inline", cw=144, ch=72), "single"),
    ("inline144x72_calibri", "Calibri", 22, dict(kind="inline", cw=144, ch=72), "single"),
    ("inline40x8_single", "Times New Roman", 22, dict(kind="inline", cw=40, ch=8), "single"),
    ("inline144x72_1.5", "Times New Roman", 22, dict(kind="inline", cw=144, ch=72), "1.5"),
    ("inline144x72_double", "Times New Roman", 22, dict(kind="inline", cw=144, ch=72), "double"),
    ("inline144x72_exact20", "Times New Roman", 22, dict(kind="inline", cw=144, ch=72), "exact20"),
    ("inline144x72_atleast20", "Times New Roman", 22, dict(kind="inline", cw=144, ch=72), "atleast20"),
    ("inline144x72_atleast100", "Times New Roman", 22, dict(kind="inline", cw=144, ch=72), "atleast100"),
    ("tb144x108_dist0", "Times New Roman", 22, dict(kind="anchor", cw=144, ch=108, wrap="topbottom"), "single"),
    ("tb144x108_distB3", "Times New Roman", 22, dict(kind="anchor", cw=144, ch=108, wrap="topbottom", dist_b=3), "single"),
    ("tb144x108_distB12", "Times New Roman", 22, dict(kind="anchor", cw=144, ch=108, wrap="topbottom", dist_b=12), "single"),
    ("tb144x108_distT12", "Times New Roman", 22, dict(kind="anchor", cw=144, ch=108, wrap="topbottom", dist_t=12), "single"),
]


def png(width, height):
    raw = b"".join(b"\x00" + bytes([200, 60, 40]) * width for _ in range(height))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def drawing(kind, cw, ch, wrap=None, dist_t=0, dist_b=0):
    cx, cy = int(cw * EMU_PER_PT), int(ch * EMU_PER_PT)
    graphic = ('<a:graphic %s><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic %s>'
               '<pic:nvPicPr><pic:cNvPr id="1" name="img.png"/><pic:cNvPicPr/></pic:nvPicPr>'
               '<pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>'
               '<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="%d" cy="%d"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>'
               '</pic:pic></a:graphicData></a:graphic>' % (A_NS, PIC_NS, cx, cy))
    if kind == "inline":
        return ('<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="%d" cy="%d"/>'
                '<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="1" name="Picture 1"/><wp:cNvGraphicFramePr/>%s</wp:inline>'
                '</w:drawing></w:r>' % (cx, cy, graphic))
    wraps = {"topbottom": "<wp:wrapTopAndBottom/>"}
    position = ('<wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>'
                '<wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>')
    return ('<w:r><w:drawing><wp:anchor distT="%d" distB="%d" distL="0" distR="0" simplePos="0" relativeHeight="251659264" '
            'behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>%s<wp:extent cx="%d" cy="%d"/>'
            '<wp:effectExtent l="0" t="0" r="0" b="0"/>%s<wp:docPr id="1" name="Picture 1"/><wp:cNvGraphicFramePr/>%s</wp:anchor>'
            '</w:drawing></w:r>' % (dist_t * EMU_PER_PT, dist_b * EMU_PER_PT, position, cx, cy, wraps[wrap], graphic))


def write_docx(path, font, size_half, picture, rule):
    line_twips, line_rule = RULES[rule]
    paragraphs = []
    for index in range(1, N_PARA + 1):
        text = "P%03d line text" % index
        ppr = ('<w:pPr><w:spacing w:before="0" w:after="%d" w:line="%d" w:lineRule="%s"/></w:pPr>'
               % (int(SPACE_AFTER_PT * 20), line_twips, line_rule))
        if picture and index == PICTURE_INDEX:
            runs = ('<w:r><w:t xml:space="preserve">P%03d </w:t></w:r>' % index + drawing(**picture)
                    + '<w:r><w:t xml:space="preserve">tail</w:t></w:r>')
        else:
            runs = '<w:r><w:t xml:space="preserve">%s</w:t></w:r>' % escape(text)
        paragraphs.append("<w:p>%s%s</w:p>" % (ppr, runs))
    sect = ('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="%d" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>' % round(PAGE_TOP_PT * 20))
    styles = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles %s><w:docDefaults><w:rPrDefault><w:rPr>'
              '<w:rFonts w:ascii="%s" w:hAnsi="%s" w:eastAsia="%s" w:cs="%s"/><w:sz w:val="%d"/><w:szCs w:val="%d"/></w:rPr>'
              '</w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault>'
              '</w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>'
              % (W_NS, font, font, font, font, size_half, size_half))
    document = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document %s %s %s %s %s><w:body>%s%s</w:body></w:document>'
                % (W_NS, R_NS, WP_NS, A_NS, PIC_NS, "".join(paragraphs), sect))
    content_types = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                     '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                     '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                     '<Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>'
                     '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                     '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                     '</Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
            '</Relationships>')
    document_rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                     '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
                     '<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>'
                     '</Relationships>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", content_types)
        z.writestr("_rels/.rels", rels)
        z.writestr("word/_rels/document.xml.rels", document_rels)
        z.writestr("word/document.xml", document)
        z.writestr("word/styles.xml", styles)
        z.writestr("word/media/image1.png", png(40, 30))


def start_word():
    import pythoncom
    import win32com.client as wc
    ctypes.windll.shcore.SetProcessDpiAwareness(2)  # per-monitor aware, as word_axes.py does
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    return word


def read_case(word, path, pdf_path):
    import pymupdf
    document = word.Documents.Open(os.path.abspath(path), ReadOnly=True, AddToRecentFiles=False)
    try:
        document.Repaginate()
        document.ExportAsFixedFormat(pdf_path, WD_EXPORT_PDF, False, 0, 0, 0, 0, 0, False, True, 0, False, True, False)
        word_values = {}
        for index in range(1, document.Paragraphs.Count + 1):
            rng = document.Paragraphs(index).Range
            key = rng.Text[:4]
            if re.match(r"P\d{3}$", key):
                word_values[key] = {"page": rng.Information(WD_ACTIVE_END_PAGE), "y": rng.Information(WD_VERTICAL_POSITION)}
        pages = document.ComputeStatistics(WD_STATISTIC_PAGES)
    finally:
        document.Close(SaveChanges=0)
    pdf_lines = {}
    images = []
    with pymupdf.open(pdf_path) as pdf:
        for page_number, page in enumerate(pdf, start=1):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    text = "".join(span["text"] for span in line["spans"])
                    match = re.match(r"(P\d{3})", text.strip())
                    if match and match.group(1) not in pdf_lines:
                        span = line["spans"][0]
                        pdf_lines[match.group(1)] = {"page": page_number, "origin_y": span["origin"][1]}
            for info in page.get_image_info():
                images.append({"page": page_number, "bbox": [float(v) for v in info["bbox"]]})
    return {"word": word_values, "pages": pages, "pdf_lines": pdf_lines, "images": images}


def derive(result, picture):
    """Tops (pt) from the PDF. The first paragraph sits at the top margin, so its baseline offset is its origin minus 72 pt; the
    offset is the same for every paragraph of the case (the lines have one font and rule), so each top is origin minus it."""
    lines = result["pdf_lines"]
    offset = lines["P001"]["origin_y"] - PAGE_TOP_PT
    tops = {k: v["origin_y"] - offset for k, v in lines.items() if v["page"] == 1}
    out = {"tops": {k: round(v, 2) for k, v in sorted(tops.items())}}
    if picture and result["images"]:
        box = result["images"][0]["bbox"]
        out["picture"] = {"top": round(box[1], 2), "bottom": round(box[3], 2), "height": round(box[3] - box[1], 2)}
        key_next = "P%03d" % (PICTURE_INDEX + 1)
        if key_next in tops:
            out["next_top_minus_picture_bottom"] = round(tops[key_next] - box[3], 2)
        anchor_key = "P%03d" % PICTURE_INDEX
        if anchor_key in tops:
            out["anchor_top_minus_picture_top"] = round(tops[anchor_key] - box[1], 2)
            out["anchor_top_minus_picture_bottom"] = round(tops[anchor_key] - box[3], 2)
    return out


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: picture_cases.py OUT_DIR")
    out_dir = sys.argv[1]
    os.makedirs(out_dir, exist_ok=True)
    word = start_word()
    results = []
    try:
        version = word.Version
        build = word.Build
        for name, font, size_half, picture, rule in CASES:
            path = os.path.join(out_dir, name + ".docx")
            pdf_path = os.path.join(out_dir, name + ".pdf")
            for stale in (path, pdf_path):
                if os.path.exists(stale):
                    os.remove(stale)
            write_docx(path, font, size_half, picture, rule)
            read = read_case(word, path, pdf_path)
            entry = {"name": name, "font": font, "size_pt": size_half / 2, "picture": picture, "rule": rule}
            entry.update(read)
            entry.update(derive(read, picture))
            results.append(entry)
    finally:
        try:
            word.Quit()
        except Exception:
            pass
    report = {"meta": {"word": version, "build": build, "measured": datetime.date.today().isoformat(),
                       "generator": "tests/word-oracle/picture_cases.py", "n_para": N_PARA, "picture_index": PICTURE_INDEX},
              "cases": results}
    with open(os.path.join(out_dir, "picture_cases.json"), "w", encoding="utf-8") as f:
        json.dump(report, f, ensure_ascii=False, indent=1)
    print("%-24s %-7s %-9s %-10s %-12s %-12s %s" % ("case", "pic h", "pic top", "pic bottom", "anchor-bot", "P005-bottom", "P005 top"))
    for entry in results:
        pic = entry.get("picture") or {}
        print("%-24s %-7s %-9s %-10s %-12s %-12s %s" % (
            entry["name"],
            pic.get("height", "-"),
            pic.get("top", "-"),
            pic.get("bottom", "-"),
            entry.get("anchor_top_minus_picture_bottom", "-"),
            entry.get("next_top_minus_picture_bottom", "-"),
            entry["tops"].get("P%03d" % (PICTURE_INDEX + 1), "-"),
        ))
    print(json.dumps({"meta": report["meta"]}, ensure_ascii=False))


if __name__ == "__main__":
    main()
