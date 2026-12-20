"""Word oracle: a DrawingML shape (`wps`) in a text line (record 381).

A `wp:inline` whose graphic is a `wps:wsp` (a shape or a text box in the line) takes the room of its `wp:extent` in Word, as an
inline picture does. The product reads only pictures and charts from `wp:inline`: the shape's run is an object character of
the font's height, so the line is a text line (oxmlsdk__Strict01: a 401.9 x 167.1 pt rectangle in the first paragraph, the
page's later lines 151-160 pt too high). These synthetic cases change one thing at a time and read Word's PDF: the text lines'
baselines and the filled or stroked shapes drawn.

Base: Letter, 1 in margins, Calibri 11, single lines with no spacing (docDefaults), compatibility mode 15. B01, the case's
blocks, B03, B04.

Hypotheses (written before measuring):
  S1  an inline rectangle alone in its paragraph takes the line an inline picture of the same extent takes (B03 at the same y).
  S2  its outline (`a:ln w`) adds nothing to the line; its `wp:effectExtent` adds its top and bottom, as a picture's (record 357).
  S3  with text in the same line, the shape's bottom stands on the baseline, as a picture's.
  S4  a text box's text does not change the line: a box of 30 pt with four lines of text takes 30 pt (`a:noAutofit`).
  S5  the text of a text box is drawn inside the box at its insets (7.2 pt left, 3.6 pt top), top anchored.
  S6  geometry does not matter for the room (an ellipse takes its extent).
  S7  in `mc:AlternateContent` Word reads the `wps` Choice: the same line as S1.
  S8  with an exact line spacing of 12 pt, the line is 12 pt as for a picture (the shape is cut).
  S9  in a table cell the row takes the shape as it takes a picture.
  S10 a box with `a:spAutoFit` takes its saved extent (Word does not lay out the text again on open).

Usage (Windows, Word installed; python -I):
  inline_shape_cases.py run DIR [CASE...]
  inline_shape_cases.py show DIR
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
      'xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" '
      'xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" '
      'xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" mc:Ignorable="w14"')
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


def shape(w, h, fill="FF0000", line=None, text=None, geom="rect", effect=(0, 0), fit="noAutofit"):
    """A `w:r` with an inline `wps` shape of w x h pt."""
    cx, cy = int(w * EMU), int(h * EMU)
    fill_xml = f'<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill>' if fill else "<a:noFill/>"
    line_xml = (f'<a:ln w="{int(line[0] * EMU)}"><a:solidFill><a:srgbClr val="{line[1]}"/></a:solidFill></a:ln>' if line
                else '<a:ln><a:noFill/></a:ln>')
    txbx = ""
    if text:
        paras = "".join(f'<w:p><w:r><w:t xml:space="preserve">{t}</w:t></w:r></w:p>' for t in text)
        txbx = f"<wps:txbx><w:txbxContent>{paras}</w:txbxContent></wps:txbx>"
    n = nid()
    return (f'<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
            f'<wp:effectExtent l="0" t="{int(effect[0] * EMU)}" r="0" b="{int(effect[1] * EMU)}"/><wp:docPr id="{n}" name="Shape {n}"/>'
            '<wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">'
            f'<wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>'
            f'<a:prstGeom prst="{geom}"><a:avLst/></a:prstGeom>{fill_xml}{line_xml}</wps:spPr>{txbx}'
            f'<wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t"><a:{fit}/></wps:bodyPr>'
            '</wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>')


def picture(w, h):
    cx, cy = int(w * EMU), int(h * EMU)
    n = nid()
    return (f'<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
            f'<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{n}" name="Picture {n}"/><wp:cNvGraphicFramePr/>'
            '<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr>'
            f'<pic:cNvPr id="{n}" name="p.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/>'
            f'</a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect">'
            '<a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>')


def alternate(w, h):
    inner = shape(w, h)[len("<w:r>"):-len("</w:r>")]
    return (f'<w:r><mc:AlternateContent><mc:Choice Requires="wps">{inner}</mc:Choice><mc:Fallback><w:pict>'
            f'<v:rect style="width:{w}pt;height:{h}pt" fillcolor="red" stroked="f"/></w:pict></mc:Fallback></mc:AlternateContent></w:r>')


def para(*runs, ppr=""):
    ppr = f"<w:pPr>{ppr}</w:pPr>" if ppr else ""
    return f"<w:p>{ppr}{''.join(runs)}</w:p>"


def text(t):
    return f'<w:r><w:t xml:space="preserve">{t}</w:t></w:r>'


def cell_table(*runs):
    tc = lambda content: f'<w:tc><w:tcPr><w:tcW w:w="4500" w:type="dxa"/></w:tcPr>{content}</w:tc>'
    borders = "".join(f'<w:{s} w:val="single" w:sz="4" w:space="0" w:color="000000"/>' for s in ("top", "left", "bottom", "right", "insideH", "insideV"))
    return (f'<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/><w:tblBorders>{borders}</w:tblBorders></w:tblPr>'
            '<w:tblGrid><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/></w:tblGrid>'
            f'<w:tr>{tc(para(*runs))}{tc(p("C2"))}</w:tr></w:tbl>')


FOUR = ["Line one", "Line two", "Line three", "Line four"]
CASES = {
    "base": [p("B02")],
    "pic": [para(picture(200, 100))],
    "rect": [para(shape(200, 100))],
    "rect_line": [para(shape(200, 100, line=(6, "000000")))],
    "rect_effect": [para(shape(200, 100, effect=(6, 9)))],
    "pic_text": [para(text("AA "), picture(200, 100), text(" BB"))],
    "rect_text": [para(text("AA "), shape(200, 100), text(" BB"))],
    "rect_small": [para(text("AA "), shape(40, 6), text(" BB"))],
    "textbox": [para(shape(200, 100, fill="FFFF00", text=["Boxed one", "Boxed two"]))],
    "textbox_over": [para(shape(200, 30, fill="FFFF00", text=FOUR))],
    "autofit": [para(shape(200, 30, fill="FFFF00", text=FOUR, fit="spAutoFit"))],
    "nofill": [para(shape(200, 100, fill=None))],
    "ellipse": [para(shape(200, 100, geom="ellipse"))],
    "alternate": [para(alternate(200, 100))],
    "pic_exact": [para(picture(200, 100), ppr='<w:spacing w:line="240" w:lineRule="exact"/>')],
    "rect_exact": [para(shape(200, 100), ppr='<w:spacing w:line="240" w:lineRule="exact"/>')],
    "pic_cell": [cell_table(picture(200, 100))],
    "rect_cell": [cell_table(shape(200, 100))],
    "rect_center": [para(shape(200, 100), ppr='<w:jc w:val="center"/>')],
    "rect_spacing": [para(shape(200, 100), ppr='<w:spacing w:before="240" w:after="480"/>')],
}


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
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
              '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" '
              'w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/>'
              '<w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style></w:styles>')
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
            b = info["bbox"]
            images.append([number, [round(v, 2) for v in b]])
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                spans = [s for s in line["spans"] if s["text"].strip()]
                if spans:
                    lines.append([number, round(spans[0]["origin"][0], 2), round(spans[0]["origin"][1], 2), "".join(s["text"] for s in line["spans"])[:30]])
    return {"pages": doc.page_count, "shapes": shapes, "images": images, "lines": sorted(lines, key=lambda r: (r[0], r[2], r[1]))}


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

    pythoncom.CoInitialize()
    try:
        for cid in CASES:
            if only and cid not in only:
                continue
            path = os.path.abspath(os.path.join(directory, f"is_{cid}.docx"))
            write(path, cid)
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                doc = retry(lambda: word.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False))
                try:
                    retry(lambda: doc.Repaginate())
                    pdf = path[:-5] + ".pdf"
                    retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
                    result = read_pdf(pdf)
                    result["inline_shapes"] = retry(lambda: doc.InlineShapes.Count)
                    result["heights"] = [round(retry(lambda: doc.InlineShapes(i + 1).Height), 2) for i in range(result["inline_shapes"])]
                finally:
                    retry(lambda: doc.Close(SaveChanges=0))
            finally:
                word.Quit(0)
            results[cid] = result
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=0)
    finally:
        pythoncom.CoUninitialize()


def show(directory):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for cid, r in results.items():
        lines = " ".join(f"{t[:10]}@{x:.1f},{y:.2f}" for pg, x, y, t in r["lines"] if pg == 1)
        shapes = " ".join(f"{s[2] or '-'}/{s[3]}{s[1]}" for s in r["shapes"] if s[0] == 1)
        images = " ".join(str(i[1]) for i in r["images"] if i[0] == 1)
        print(f"{cid}: {lines} | shapes {shapes} | img {images} | h {r['heights']}")


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
