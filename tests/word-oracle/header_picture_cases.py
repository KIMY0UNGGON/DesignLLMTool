"""Word oracle: pictures in a header or footer, inline and anchored (record 375).

The product lays a header picture out for its line's height only and does not draw it; an anchored picture in a header is a
grey placeholder box one font size wide. These synthetic cases put one 72 x 36 pt picture (a solid red PNG) in the header or
footer, change one thing at a time, and read the picture's rectangle and every text line from Word's PDF. Where the picture
lies over body text, the page is rasterized to see which is on top.

Hypotheses (written before measuring):
  P1  an inline picture stands on its line's baseline at the pen position (as in the body); its line is as tall as the picture.
  P2  an anchor relativeFrom="page" stands at its offsets from the page's top left corner, whatever the header distance.
  P3  relativeFrom="margin" across is the left margin + offset; down it is the section's top margin + offset (the body's
      margin, not the header distance), as for a body anchor.
  P4  relativeFrom="column" across is the left margin; relativeFrom="paragraph" down is the top of the anchor paragraph in the
      header + offset.
  P5  wp:align (right of the margin, center of the page) places it as in the body (flow::float_frame).
  P6  the header story is drawn under the body: a header picture lies under body text whether behindDoc is 0 or 1.
  P7  a header picture with wrapSquare pushes body text aside where they overlap, as a body float does.
  P8  an anchor with wrapNone takes no width in its line and does not change the header's height.
  P9  a footer anchor relativeFrom="paragraph" stands at the top of its paragraph in the footer + offset.

Usage (Windows, Word installed; python -I):
  header_picture_cases.py run DIR [CASE...]   write the cases, open each in a new Word, export a PDF and read it
  header_picture_cases.py show DIR            print the picture rectangles, z-order and the lines near them
  header_picture_cases.py write DIR [CASE...] only write the .docx files (for the product)
"""
import json
import os
import struct
import sys
import zipfile
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
      'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
      'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
      'xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"')
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
WORDS = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon".split()
PG = ('<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" '
      'w:footer="720" w:gutter="0"/>')
EMU = 12700
CX, CY = 72 * EMU, 36 * EMU

# case id -> (part "header"/"footer", kind "inline"/"anchor", anchor settings)
# anchor settings: (h from, h offset pt or align, v from, v offset pt or align, behindDoc, wrap)
CASES = {
    "inl": ("header", "inline", None),
    "inl_c": ("header", "inline_center", None),
    "ftr_inl": ("footer", "inline", None),
    "a_page": ("header", "anchor", ("page", 72, "page", 18, 0, "none")),
    "a_margin": ("header", "anchor", ("margin", 36, "margin", 12, 0, "none")),
    "a_para": ("header", "anchor", ("column", 0, "paragraph", 6, 0, "none")),
    "a_align": ("header", "anchor", ("margin", "right", "page", "top", 0, "none")),
    "a_center": ("header", "anchor", ("page", "center", "topMargin", "center", 0, "none")),
    "a_line": ("header", "anchor", ("character", 0, "line", 0, 0, "none")),
    "a_behind": ("header", "anchor", ("margin", 0, "page", 80, 1, "none")),
    "a_front": ("header", "anchor", ("margin", 0, "page", 80, 0, "none")),
    "a_square": ("header", "anchor", ("margin", 0, "page", 100, 0, "square")),
    "a_tb": ("header", "anchor", ("margin", 0, "page", 100, 0, "topAndBottom")),
    "a_square_para": ("header", "anchor", ("margin", 0, "paragraph", 40, 0, "square")),
    "ftr_a_para": ("footer", "anchor", ("column", 0, "paragraph", 3, 0, "none")),
    "ftr_a_page": ("footer", "anchor", ("page", 400, "page", 740, 1, "none")),
    "ftr_a_bottom": ("footer", "anchor", ("margin", "center", "bottomMargin", 6, 0, "none")),
}


def png(width, height, rgb):
    """A solid PNG of `width` x `height` pixels."""
    raw = b"".join(b"\x00" + bytes(rgb) * width for _ in range(height))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def run(t, rpr=""):
    return f'<w:r>{f"<w:rPr>{rpr}</w:rPr>" if rpr else ""}<w:t xml:space="preserve">{t}</w:t></w:r>'


def para(content, ppr=""):
    return f'<w:p>{f"<w:pPr>{ppr}</w:pPr>" if ppr else ""}{content}</w:p>'


def graphic():
    return ('<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr>'
            '<pic:cNvPr id="0" name="logo.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch>'
            f'<a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{CX}" cy="{CY}"/></a:xfrm>'
            '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>')


def inline():
    return (f'<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{CX}" cy="{CY}"/>'
            '<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="1" name="Picture 1"/><wp:cNvGraphicFramePr/>'
            f'{graphic()}</wp:inline></w:drawing></w:r>')


def axis(name, origin, value):
    inner = f"<wp:align>{value}</wp:align>" if isinstance(value, str) else f"<wp:posOffset>{int(value * EMU)}</wp:posOffset>"
    return f'<wp:position{name} relativeFrom="{origin}">{inner}</wp:position{name}>'


def anchor(settings):
    hfrom, hval, vfrom, vval, behind, wrap = settings
    wrap_xml = {"none": "<wp:wrapNone/>", "square": '<wp:wrapSquare wrapText="bothSides"/>',
                "topAndBottom": "<wp:wrapTopAndBottom/>"}[wrap]
    return (f'<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="251659264" '
            f'behindDoc="{behind}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
            f'{axis("H", hfrom, hval)}{axis("V", vfrom, vval)}<wp:extent cx="{CX}" cy="{CY}"/>'
            f'<wp:effectExtent l="0" t="0" r="0" b="0"/>{wrap_xml}<wp:docPr id="2" name="Picture 2"/><wp:cNvGraphicFramePr/>'
            f'{graphic()}</wp:anchor></w:drawing></w:r>')


def part_xml(cid, which):
    where, kind, settings = CASES[cid]
    tag = "hdr" if which == "header" else "ftr"
    letter = "H" if which == "header" else "F"
    if which != where:
        body = para(run(f"{letter}T plain {which} text"))
    elif kind == "inline":
        body = para(run(f"{letter}T before ") + inline() + run(" after")) + para(run(f"{letter}E end of the {which}"))
    elif kind == "inline_center":
        body = para(inline(), '<w:jc w:val="center"/>') + para(run(f"{letter}E end of the {which}"))
    else:
        body = para(run(f"{letter}T anchor here ") + anchor(settings) + run(" after")) + para(run(f"{letter}E end of the {which}"))
    return HEAD + f"<w:{tag} {NS}>{body}</w:{tag}>"


def document_xml():
    paras = [para(run(f"B{k:02d} " + " ".join(WORDS[(k + j) % len(WORDS)] for j in range(9)))) for k in range(1, 61)]
    refs = '<w:headerReference w:type="default" r:id="rIdH"/><w:footerReference w:type="default" r:id="rIdF"/>'
    return HEAD + f'<w:document {NS}><w:body>{"".join(paras)}<w:sectPr>{refs}{PG}<w:cols w:space="720"/></w:sectPr></w:body></w:document>'


def write(path, cid):
    styles = (HEAD + f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:eastAsia="Arial" '
              'w:cs="Arial"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>'
              '<w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    settings = HEAD + f'<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    ct = "application/vnd.openxmlformats-officedocument.wordprocessingml"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    rels = lambda body: HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>'
    image_rel = rels(f'<Relationship Id="rIdImg" Type="{rel}/image" Target="media/image1.png"/>')
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Default Extension="png" ContentType="image/png"/>'
        f'<Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/>'
        f'<Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/>'
        f'<Override PartName="/word/header1.xml" ContentType="{ct}.header+xml"/>'
        f'<Override PartName="/word/footer1.xml" ContentType="{ct}.footer+xml"/></Types>',
        "_rels/.rels": rels(f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/>'),
        "word/_rels/document.xml.rels": rels(
            f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/>'
            f'<Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/>'
            f'<Relationship Id="rIdH" Type="{rel}/header" Target="header1.xml"/>'
            f'<Relationship Id="rIdF" Type="{rel}/footer" Target="footer1.xml"/>'),
        "word/_rels/header1.xml.rels": image_rel,
        "word/_rels/footer1.xml.rels": image_rel,
        "word/document.xml": document_xml(),
        "word/styles.xml": styles,
        "word/settings.xml": settings,
        "word/header1.xml": part_xml(cid, "header"),
        "word/footer1.xml": part_xml(cid, "footer"),
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))
        z.writestr("word/media/image1.png", png(96, 48, (255, 0, 0)))


def read_pdf(pdf):
    """The first page's pictures [x0, top, x1, bottom], whether text is drawn over each (dark pixels inside), and its lines."""
    import pymupdf
    page = pymupdf.open(pdf)[0]
    pictures = []
    for info in page.get_image_info():
        x0, top, x1, bottom = info["bbox"]
        clip = pymupdf.Rect(x0 + 1, top + 1, x1 - 1, bottom - 1)
        pix = page.get_pixmap(matrix=pymupdf.Matrix(3, 3), clip=clip)
        samples = pix.samples
        n = pix.n
        dark = sum(1 for k in range(0, len(samples), n) if samples[k] < 110 and samples[k + 1] < 110 and samples[k + 2] < 110)
        pictures.append([round(x0, 2), round(top, 2), round(x1, 2), round(bottom, 2), dark])
    lines = []
    for block in page.get_text("dict")["blocks"]:
        for line in block.get("lines", []):
            spans = [s for s in line["spans"] if s["text"].strip()]
            if not spans:
                continue
            x0, top, x1, bottom = line["bbox"]
            lines.append([round(x0, 2), round(x1, 2), round(top, 2), round(bottom, 2), round(spans[0]["origin"][1], 2),
                          "".join(s["text"] for s in line["spans"])[:40]])
    return {"pictures": pictures, "lines": sorted(lines, key=lambda r: (r[4], r[0]))}


def write_cases(directory, only=None):
    os.makedirs(directory, exist_ok=True)
    for cid in CASES:
        if not only or cid in only:
            write(os.path.abspath(os.path.join(directory, f"hp_{cid}.docx")), cid)


def run_cases(directory, only=None):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    out_path = os.path.join(directory, "result.json")
    results = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}
    pythoncom.CoInitialize()
    try:
        for cid in CASES:
            if only and cid not in only:
                continue
            path = os.path.abspath(os.path.join(directory, f"hp_{cid}.docx"))
            write(path, cid)
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
                try:
                    JB.retry(doc.Repaginate)
                    JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
                finally:
                    JB.retry(doc.Close, SaveChanges=0)
            finally:
                word.Quit(0)
            results[cid] = read_pdf(path[:-5] + ".pdf")
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=0)
    finally:
        pythoncom.CoUninitialize()


def show(directory):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for cid, result in results.items():
        print("==", cid, "pictures", result["pictures"])
        for x0, x1, top, bottom, base, t in result["lines"]:
            if t[:1] in "HF" or t.startswith(("B01", "B02", "B03", "B04", "B05")) or base > 700:
                print(f"  x{x0:6.2f}-{x1:6.2f} top {top:6.2f} base {base:6.2f} {t[:30]}")


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "write":
        write_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
