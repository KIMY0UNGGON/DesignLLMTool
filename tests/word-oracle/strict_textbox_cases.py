"""Word oracle: a floating `wps` text box saved as Strict, and the relative size of a floating shape (record 391).

oxmlsdk__Strict01 page 7: an empty paragraph anchors "Text Box 2" (a white text box with `a:spAutoFit`, `wrapSquare bothSides`,
centred on the column, 14.4 pt below the paragraph, `wp14:sizeRelH` 40% of the margins). The next paragraph holds an Excel
object, an inline picture of 361.9 x 145.9 pt. Word draws the box at y 152.4-182.8 and the object below it. The product draws
no box: Word's Strict file writes the shape as `wp:wsp` (Strict wordprocessingDrawing) with `wne:txbxContent`, which
`drawing::shape_content` does not read, and a box with `a:spAutoFit` that is not drawn is left out of the wrap. The object
then stands 26.8 pt higher than in Word. These synthetic cases change one thing at a time and read Word's PDF: the text lines'
baselines, the filled shapes drawn and the images.

Base: Letter, 1 in margins (column x 72-540, y 72-720), Calibri 11, single lines with no spacing (docDefaults), compatibility
mode 15. B01, an empty paragraph anchoring the box (when the case has one), the case's paragraph, B03, B04. The box is the
Strict01 one: extent 185.9 x 110.6 pt, effectExtent r 1.8 b 0.9, distT/distB 3.6, distL/distR 9, yellow fill, a 0.75 pt black
line, insets 7.2/3.6, one line "Here is a text box.", `a:spAutoFit`, centred on the column, 14.4 pt below its paragraph.

Hypotheses (written before measuring):
  R1  a line holding an inline picture wider than both sides of the box starts below the box's wrap rectangle: its top is the
      box's bottom + distB + effectExtent b (Strict01: 182.76 + 3.6 + 0.9 = 187.26; picture top 187.26).
  R2  without the box the picture's line follows the empty paragraph (picture top = 72 + 2 x 13.43 = 98.86).
  R3  a picture that fits one side of the box (100 x 50) stays on its line at the left of the box.
  R4  Word saves the `wide` case as Strict (`SaveAs2` FileFormat 24) with `wp:wsp` and `wne:txbxContent`, and lays the Strict
      file out as the transitional one (same lines, shapes and images to 0.05 pt).
  R5  `wp14:pctWidth` of `relativeFrom="margin"` (40000 = 40%) sets the width to that share of the page width less the left and
      right margins (187.2 pt), not `wp:extent` cx; the box is centred with that width.
  R6  effectExtent l + r are taken from that width: the drawn box is 40% x 468 - 1.8 = 185.4 pt (Strict01: 257.4 = 259.2 - 1.8).
  R7  `relativeFrom="page"`: the share of the page width (40% x 612 = 244.8 pt).
  R8  `wp14:pctHeight` with `a:spAutoFit`: the box takes the height of its text, not the share.
  R9  `wp14:pctHeight` of the margins without `a:spAutoFit` (`a:noAutofit`): 20% x 648 = 129.6 pt; of the page: 158.4 pt.
  R10 a share of 0 keeps `wp:extent`.
  R11 Strict writes the share as "40%" and Word reads it as 40000 (the `strict_pct` case lays out as `pct_margin`).

Second round (written after the first, before measuring it):
  R12 a text line whose first word (one word of about 220 pt) is wider than both sides moves below the box as the picture does.
  R13 "AA " and the wide picture in one paragraph: "AA" stays beside the box on the left, the picture's line goes below the box.
  R14 `pctHeight` 20% of the margins with effectExtent b 0.9 and no `a:spAutoFit`: 129.6 - 0.9 = 128.7 pt, as R6 for the width.
  R15 an offset (`posOffset` 100 pt from the column) places the extent, not the effectExtent box: with effectExtent l 18 the
      box's left is 172.
  R16 `align right` aligns the effectExtent box: with effectExtent r 18 the box's right is 540 - 18 = 522 (first round: `wide`
      is centred with effectExtent r 1.8, 0.9 pt left of `noeffect`).

Third round (after the corpus: oxmlsdk__complex0 page 9 keeps a 427.5 pt picture on its line beside a header's text frame,
running past the margin):
  R17 a text frame of the body (`w:framePr`, `wrap="around"`, 3720 twips wide, centred on the margins) does not move the wide
      picture's line below it either: the picture stays on its line in the wider side and runs past the margin.

Usage (Windows, Word installed; python -I):
  strict_textbox_cases.py run DIR [CASE...]
  strict_textbox_cases.py show DIR
"""
import json
import os
import struct
import sys
import zipfile
import zlib

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
      'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
      'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
      'xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" '
      'xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" '
      'xmlns:wp14="http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing" '
      'xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" '
      'xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" mc:Ignorable="w14 wp14"')
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
PG = ('<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" '
      'w:footer="720" w:gutter="0"/><w:cols w:space="720"/>')
EMU = 12700
ID = [10]


def nid():
    ID[0] += 1
    return ID[0]


def p(text, ppr=""):
    ppr = f"<w:pPr>{ppr}</w:pPr>" if ppr else ""
    return f'<w:p>{ppr}<w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>'


def box(fit="spAutoFit", rel_w=None, rel_h=None, effect=(0, 0, 22860, 11430), pos_h="<wp:align>center</wp:align>"):
    """An empty paragraph anchoring the Strict01 text box. `rel_w`/`rel_h` are (relativeFrom, share in 1000ths of a percent)."""
    n = nid()
    l, t, r, b = effect
    rel = ""
    if rel_w:
        rel += f'<wp14:sizeRelH relativeFrom="{rel_w[0]}"><wp14:pctWidth>{rel_w[1]}</wp14:pctWidth></wp14:sizeRelH>'
    if rel_h:
        rel += f'<wp14:sizeRelV relativeFrom="{rel_h[0]}"><wp14:pctHeight>{rel_h[1]}</wp14:pctHeight></wp14:sizeRelV>'
    return ('<w:p><w:r><w:drawing><wp:anchor distT="45720" distB="45720" distL="114300" distR="114300" simplePos="0" '
            'relativeHeight="251659264" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
            f'<wp:positionH relativeFrom="column">{pos_h}</wp:positionH><wp:positionV relativeFrom="paragraph">'
            '<wp:posOffset>182880</wp:posOffset></wp:positionV><wp:extent cx="2360930" cy="1404620"/>'
            f'<wp:effectExtent l="{l}" t="{t}" r="{r}" b="{b}"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="{n}" name="Text Box {n}"/>'
            '<wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">'
            '<wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr bwMode="auto"><a:xfrm><a:off x="0" y="0"/><a:ext cx="2360930" cy="1404620"/></a:xfrm>'
            '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="FFFF00"/></a:solidFill><a:ln w="9525">'
            '<a:solidFill><a:srgbClr val="000000"/></a:solidFill><a:miter lim="800000"/></a:ln></wps:spPr><wps:txbx><w:txbxContent>'
            '<w:p><w:r><w:t>Here is a text box.</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr rot="0" vert="horz" wrap="square" '
            f'lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t" anchorCtr="0"><a:{fit}/></wps:bodyPr></wps:wsp>'
            f'</a:graphicData></a:graphic>{rel}</wp:anchor></w:drawing></w:r></w:p>')


def picture(w, h):
    cx, cy = int(w * EMU), int(h * EMU)
    n = nid()
    return (f'<w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
            f'<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{n}" name="Picture {n}"/><wp:cNvGraphicFramePr/>'
            '<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr>'
            f'<pic:cNvPr id="{n}" name="p.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/>'
            f'</a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect">'
            '<a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>')


WIDE = picture(361.9, 145.9)
CASES = {
    "nobox": ["<w:p/>", WIDE],
    "wide": [box(), WIDE],
    "narrow": [box(), picture(100, 50)],
    "noeffect": [box(effect=(0, 0, 0, 0)), WIDE],
    "pct_margin": [box(rel_w=("margin", 40000), effect=(0, 0, 0, 0)), WIDE],
    "pct_margin_eff": [box(rel_w=("margin", 40000)), WIDE],
    "pct_page": [box(rel_w=("page", 40000), effect=(0, 0, 0, 0)), WIDE],
    "pct_zero": [box(rel_w=("margin", 0), rel_h=("margin", 0), effect=(0, 0, 0, 0)), WIDE],
    "pct_h_fit": [box(rel_h=("margin", 20000), effect=(0, 0, 0, 0)), WIDE],
    "pct_h_margin": [box(fit="noAutofit", rel_h=("margin", 20000), effect=(0, 0, 0, 0)), WIDE],
    "pct_h_page": [box(fit="noAutofit", rel_h=("page", 20000), effect=(0, 0, 0, 0)), WIDE],
    "strict01": [box(rel_w=("margin", 40000), rel_h=("margin", 20000)), WIDE],
    "longword": [box(), p("x" * 45)],
    "text_pic": [box(), WIDE.replace("<w:p><w:r>", '<w:p><w:r><w:t xml:space="preserve">AA </w:t></w:r><w:r>', 1)],
    "pct_h_eff": [box(fit="noAutofit", rel_h=("margin", 20000), effect=(0, 0, 0, 11430)), WIDE],
    "offset_eff": [box(effect=(228600, 0, 0, 0), pos_h="<wp:posOffset>1270000</wp:posOffset>"), WIDE],
    "right_eff": [box(effect=(0, 0, 228600, 0), pos_h="<wp:align>right</wp:align>"), WIDE],
    "frame_wide": ['<w:p><w:pPr><w:framePr w:w="3720" w:hSpace="180" w:wrap="around" w:vAnchor="text" w:hAnchor="margin" '
                   'w:xAlign="center" w:y="289"/><w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/></w:pPr><w:r><w:t>Frame text</w:t>'
                   '</w:r></w:p>', WIDE],
    "frame_text": ['<w:p><w:pPr><w:framePr w:w="3720" w:hSpace="180" w:wrap="around" w:vAnchor="text" w:hAnchor="margin" '
                   'w:xAlign="center" w:y="289"/><w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/></w:pPr><w:r><w:t>Frame text</w:t>'
                   '</w:r></w:p>', p("x" * 45)],
}
# Cases Word also saves as Strict and lays out again (R4, R11).
STRICT = ["wide", "pct_margin", "strict01"]


def png():
    raw = b"\x00\xff\x00\x00\xff\x00\x00"  # 2 x 1 RGB, red
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 1, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def write(path, cid):
    body = p("B01") + "".join(CASES[cid]) + p("B03") + p("B04")
    document = HEAD + f'<w:document {NS}><w:body>{body}<w:sectPr>{PG}</w:sectPr></w:body></w:document>'
    styles = HEAD + (f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" '
              'w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>'
              '<w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    settings = HEAD + (f'<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
                       'w:val="15"/></w:compat></w:settings>')
    ct = "application/vnd.openxmlformats-officedocument.wordprocessingml"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    rels = lambda b: HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{b}</Relationships>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Default Extension="png" ContentType="image/png"/>'
        f'<Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/>'
        f'<Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/></Types>',
        "_rels/.rels": rels(f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/>'),
        "word/_rels/document.xml.rels": rels(f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/>'
                                             f'<Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/>'
                                             f'<Relationship Id="rIdImg" Type="{rel}/image" Target="media/p.png"/>'),
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))
        z.writestr("word/media/p.png", png())


def read_pdf(pdf):
    import pymupdf
    doc = pymupdf.open(pdf)
    shapes, lines, images = [], [], []
    for number, page in enumerate(doc, 1):
        for d in page.get_drawings():
            r = d["rect"]
            fill = d.get("fill")
            shapes.append([number, [round(r.x0, 2), round(r.y0, 2), round(r.x1, 2), round(r.y1, 2)],
                           "#%02X%02X%02X" % tuple(int(c * 255 + 0.5) for c in fill) if fill else None,
                           round(d.get("width") or 0, 2) if d.get("color") else None])
        for info in page.get_image_info():
            images.append([number, [round(v, 2) for v in info["bbox"]]])
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                spans = [s for s in line["spans"] if s["text"].strip()]
                if spans:
                    lines.append([number, round(spans[0]["origin"][0], 2), round(spans[0]["origin"][1], 2), "".join(s["text"] for s in line["spans"])[:30]])
    return {"pages": doc.page_count, "shapes": shapes, "images": images, "lines": sorted(lines, key=lambda r: (r[0], r[2], r[1]))}


def strict_markup(path):
    """What Word wrote for the box in a Strict file: the element names of the shape and of its text."""
    xml = zipfile.ZipFile(path).read("word/document.xml").decode("utf-8")
    names = sorted({tag for tag in ("wp:wsp", "wps:wsp", "wne:txbxContent", "w:txbxContent", "wp:bodyPr", "wps:bodyPr") if f"<{tag}" in xml})
    import re
    shares = re.findall(r"<wp14:pct(?:Width|Height)>([^<]*)<", xml)
    return {"names": names, "shares": shares, "conformance": 'w:conformance="strict"' in xml}


def run_cases(directory, only=None):
    import pythoncom
    import time
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    out_path = os.path.join(directory, "result.json")
    results = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}

    def retry(fn, tries=60):
        for _ in range(tries):
            try:
                return fn()
            except Exception as e:  # RPC_E_CALL_REJECTED, server busy
                if "-2147418111" not in str(e) and "-2147417846" not in str(e):
                    raise
                time.sleep(0.5)
        return fn()

    def lay_out(word, path, strict_copy=None):
        doc = retry(lambda: word.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False))
        try:
            retry(lambda: doc.Repaginate())
            pdf = path[:-5] + ".pdf"
            retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
            if strict_copy:
                retry(lambda: doc.SaveAs2(FileName=strict_copy, FileFormat=24, AddToRecentFiles=False))  # wdFormatStrictOpenXMLDocument
            return read_pdf(pdf)
        finally:
            retry(lambda: doc.Close(SaveChanges=0))

    pythoncom.CoInitialize()
    try:
        for cid in CASES:
            if only and cid not in only:
                continue
            path = os.path.abspath(os.path.join(directory, f"st_{cid}.docx"))
            write(path, cid)
            strict = os.path.abspath(os.path.join(directory, f"st_{cid}_strict.docx")) if cid in STRICT else None
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                results[cid] = lay_out(word, path, strict)
            finally:
                word.Quit(0)
            if strict:
                word = wc.DispatchEx("Word.Application")
                try:
                    word.Visible = False
                    word.DisplayAlerts = 0
                    result = lay_out(word, strict)
                finally:
                    word.Quit(0)
                result["markup"] = strict_markup(strict)
                results[cid + "_strict"] = result
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=0)
    finally:
        pythoncom.CoUninitialize()


def show(directory):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for cid, r in results.items():
        lines = " ".join(f"{t[:8]}@{x:.1f},{y:.2f}" for pg, x, y, t in r["lines"] if pg == 1)
        shapes = " ".join(f"{s[2] or '-'}{s[1]}" for s in r["shapes"] if s[0] == 1 and s[2])
        images = " ".join(str(i[1]) for i in r["images"] if i[0] == 1)
        print(f"{cid}: {lines} | box {shapes} | img {images} {r.get('markup', '')}")


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
