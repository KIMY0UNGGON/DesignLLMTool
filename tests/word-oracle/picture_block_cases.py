"""Word oracle: a paragraph that holds one DrawingML picture and nothing else (record 378).

The product reads such a paragraph as a picture block (`FlowBlock::Image`) and lays it out as a box the picture's height: the
paragraph's space before and after, the extra of a line multiple, its indents and its keep with next are lost, and a picture the
product writes (`<w:p><w:r><w:drawing>` with no `w:pPr`, so the Normal style's spacing) is laid out the same way. These synthetic
cases put one 74.1 x 48.9 pt solid red picture alone in paragraph B02 of a Calibri 11 document (Word 2013's Normal: 8 pt after,
1.08 lines), change one thing at a time, and read from Word's PDF the picture's rectangle and every text line.

Hypotheses (written before measuring):
  B1  the paragraph is laid out as any paragraph whose line holds only the picture (record 376): space before, the picture and
      below it the multiple's extra, space after; no descent.
  B2  an exact line spacing keeps the line at its height, the picture standing on its baseline and overflowing above it (the line
      rule of a text line with a picture, word-axes2.md); an at-least spacing gives the larger of it and the picture.
  B3  the indents and the alignment place the picture as they place a text line: left indent, first line indent, centred in or
      right against the indented width.
  B4  keep with next carries the picture paragraph to the next page with the paragraph after it.
  B5  in a table cell the paragraph keeps its spacing (the cell is the picture's line plus the paragraph spacing).
  B6  a picture wider than the column starts at the left indent and runs past the right margin, as a text line's picture.
  B7  `wp:effectExtent` adds its sides around the picture as in a line with text (record 357 `p_ext`, `p_extt`).

Usage (Windows, Word installed; python -I):
  picture_block_cases.py run DIR [CASE...]   write the cases, open each in a new Word, export a PDF and read it
  picture_block_cases.py show DIR            print what was read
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
      'w:footer="720" w:gutter="0"/><w:cols w:space="720"/>')


def drawing(width_pt=74.1, height_pt=48.9, effect=(0, 0, 0, 0)):
    cx, cy = int(round(width_pt * 12700)), int(round(height_pt * 12700))
    l, t, r, b = effect
    return (f'<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
            f'<wp:effectExtent l="{l}" t="{t}" r="{r}" b="{b}"/><wp:docPr id="1" name="Picture 1"/><a:graphic>'
            '<a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr>'
            '<pic:cNvPr id="0" name="image1.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/>'
            f'<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/>'
            '</a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline>'
            '</w:drawing></w:r>')


# case id -> (B02's w:pPr content, the picture run, where: "body" (B02 is the picture), "cell" (B02 is a one-cell table holding
# it), or ("keep", n, keep): the picture is paragraph n, 90 pt tall, keepNext on or off)
CASES = {
    "base": ("", drawing(), "body"),
    "before12": ('<w:spacing w:before="240"/>', drawing(), "body"),
    "single0": ('<w:spacing w:after="0" w:line="240" w:lineRule="auto"/>', drawing(), "body"),
    "m150": ('<w:spacing w:line="360" w:lineRule="auto"/>', drawing(), "body"),
    "exact20": ('<w:spacing w:line="400" w:lineRule="exact"/>', drawing(), "body"),
    "atleast20": ('<w:spacing w:line="400" w:lineRule="atLeast"/>', drawing(), "body"),
    "atleast72": ('<w:spacing w:line="1440" w:lineRule="atLeast"/>', drawing(), "body"),
    "ind_left": ('<w:ind w:left="720"/>', drawing(), "body"),
    "ind_first": ('<w:ind w:firstLine="720"/>', drawing(), "body"),
    "center": ('<w:jc w:val="center"/>', drawing(), "body"),
    "right": ('<w:ind w:right="720"/><w:jc w:val="right"/>', drawing(), "body"),
    "effect": ("", drawing(effect=(19050, 19050, 19050, 19050)), "body"),
    "wide": ("", drawing(width_pt=500, height_pt=50), "body"),
    "cell": ("", drawing(), "cell"),
    "keep_off": ("", drawing(height_pt=90), ("keep", 25, False)),
    "keep_on": ("", drawing(height_pt=90), ("keep", 25, True)),
}


def png(width, height, rgb):
    raw = b"".join(b"\x00" + bytes(rgb) * width for _ in range(height))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def run(t):
    return f'<w:r><w:t xml:space="preserve">{t}</w:t></w:r>'


def text(k):
    return f"B{k:02d} " + " ".join(WORDS[(k + j) % len(WORDS)] for j in range(9))


def write(path, cid):
    ppr, picture, where = CASES[cid]
    ppr_xml = f"<w:pPr>{ppr}</w:pPr>" if ppr else ""
    paras = []
    at = where[1] if isinstance(where, tuple) else 2
    for k in range(1, 61):
        if k != at:
            paras.append(f"<w:p>{run(text(k))}</w:p>")
        elif where == "cell":
            paras.append('<w:tbl><w:tblPr><w:tblW w:w="3000" w:type="dxa"/><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" '
                         'w:color="000000"/><w:left w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:bottom w:val="single" '
                         'w:sz="4" w:space="0" w:color="000000"/><w:right w:val="single" w:sz="4" w:space="0" w:color="000000"/>'
                         '</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" '
                         'w:type="dxa"/></w:tblCellMar><w:tblLook w:val="0000"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid>'
                         f'<w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr><w:p>{ppr_xml}{picture}</w:p></w:tc></w:tr></w:tbl>')
        elif isinstance(where, tuple):
            keep = "<w:keepNext/>" if where[2] else ""
            paras.append(f"<w:p><w:pPr>{keep}{ppr}</w:pPr>{picture}</w:p>")
        else:
            paras.append(f"<w:p>{ppr_xml}{picture}</w:p>")
    document = HEAD + f'<w:document {NS}><w:body>{"".join(paras)}<w:sectPr>{PG}</w:sectPr></w:body></w:document>'
    styles = (HEAD + f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" '
              'w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault>'
              '<w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    settings = HEAD + f'<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    ct = "application/vnd.openxmlformats-officedocument.wordprocessingml"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    rels = lambda body: HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Default Extension="png" ContentType="image/png"/>'
        f'<Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/>'
        f'<Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/></Types>',
        "_rels/.rels": rels(f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/>'),
        "word/_rels/document.xml.rels": rels(
            f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/>'
            f'<Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/>'
            f'<Relationship Id="rIdImg" Type="{rel}/image" Target="media/image1.png"/>'),
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))
        z.writestr("word/media/image1.png", png(96, 48, (255, 0, 0)))


def read_pdf(pdf):
    import pymupdf
    doc = pymupdf.open(pdf)
    pictures, lines = [], []
    for number, page in enumerate(doc, 1):
        for info in page.get_image_info():
            x0, top, x1, bottom = info["bbox"]
            pictures.append([number, round(x0, 2), round(top, 2), round(x1, 2), round(bottom, 2)])
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                spans = [s for s in line["spans"] if s["text"].strip()]
                if spans:
                    lines.append([number, round(line["bbox"][0], 2), round(spans[0]["origin"][1], 2), "".join(s["text"] for s in line["spans"])[:30]])
    return {"pages": doc.page_count, "pictures": pictures, "lines": sorted(lines, key=lambda r: (r[0], r[2], r[1]))}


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
            path = os.path.abspath(os.path.join(directory, f"pb_{cid}.docx"))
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
        where = CASES[cid][2]
        at = where[1] if isinstance(where, tuple) else 2
        near = {f"B{k:02d}" for k in range(at - 1, at + 3)}
        lines = [f"{p}:{t[:3]} {x:.2f},{y:.2f}" for p, x, y, t in result["lines"] if t[:3] in near]
        print(cid, "pages", result["pages"], "pictures", result["pictures"], "|", " ".join(lines))


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
