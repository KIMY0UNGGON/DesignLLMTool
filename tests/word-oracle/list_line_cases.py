"""Word 16 line heights of list markers and inline pictures (record 357, bugs/docx-list-marker-line-height.md).

`oxmlsdk__May_12_04` page 1 ends 24.5 pt higher in the product than in Word. Three places add up to it: the bulleted list
(Word 12.18 pt a line, the product 11.5), the heading whose "TOP" picture link Word wraps and the product does not (13.4 pt),
and the masthead picture line (9.4 pt). Each case below changes one variable against its control.

Hypotheses, written before the run:
  H1  A list paragraph's first line is as tall as the marker's font when that is taller than the text's: a 10 pt Symbol bullet
      (win ascent + descent 1.2251 em) makes 10 pt Arial lines 12.2 pt apart in mode 11 (`l_sym` vs `l_num`).
  H1b Only the first line: the other lines of a list paragraph keep the text's pitch (`l_sym3`).
  H1c The marker's own size counts: a 20 pt Symbol bullet makes the first line about twice as tall (`l_sym20`).
  H1d Mode 15 the same (`l_sym15`).
  H2  An inline picture's `wp:effectExtent` widens its box: the picture is drawn `l` right of its start and the line holds
      `l + cx + r` (`p_ext` wraps "TOP", `p_noext` keeps it).
  H2b `t` and `b` heighten the line (`p_extt`).
      The heading is May_12_04's: "CALL FOR ABSTRACTS", two spaces, two tabs, 80 spaces, the 15.75 pt picture, "TOP" in
      superscript; without the extents "TOP" ends 0.4 pt inside the margin, with them 1.9 pt past it.
  H3  An inline picture wider than the line stands alone on its line, and a `w:br` after it makes a line of its own
      (`o_wide` vs `o_narrow`): the text after the break starts one empty line (11.5 pt for Arial 10 bold) lower.
  H4  A line that holds pictures and no text has no descent below them unless it is the paragraph's last line, which has its
      mark's (`o_narrow`, `o_widenobr` vs `o_alone`, `o_alonebr`).

Results (Word 16, 2026-12-19): H1, H1b, H1d, H2, H2b, H3, H4 (first half) hold. H1c holds above the baseline only: the bullet's
descent takes no part (20 pt Symbol: 22.2 pt lines, not 24.5). H4's last line has no mark descent either (`o_alone`). Found on the
way: Word draws a picture alone in its paragraph at its size even when wider than the line (`o_widealone`).

Usage (Windows, Word 16):  python -I list_line_cases.py run DIR   |   python -I list_line_cases.py report DIR
"""
import json
import os
import struct
import sys
import time
import zipfile
import zlib

W_NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
        'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"')
XML_HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
ARIAL = '<w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/>'
EMU = 12700


def png():
    raw = b"".join(b"\x00" + b"\x00\x80\xff" * 16 for _ in range(16))
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 16, 16, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def picture(pid, cx, cy, ext=(0, 0, 0, 0)):
    l, t, r, b = ext
    return (f'<w:r><w:rPr><w:noProof/></w:rPr><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">'
            f'<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="{l}" t="{t}" r="{r}" b="{b}"/>'
            f'<wp:docPr id="{pid}" name="Picture {pid}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">'
            f'<pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="p{pid}.png"/><pic:cNvPicPr/></pic:nvPicPr>'
            f'<pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>'
            f'<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>'
            f'</pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>')


def text_run(text, extra=""):
    return f'<w:r><w:rPr>{ARIAL}{extra}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>'


def para(runs, ppr=""):
    return f'<w:p><w:pPr>{ppr}<w:rPr>{ARIAL}</w:rPr></w:pPr>{runs}</w:p>'


LONG = ("Alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo "
        "sierra tango uniform victor whiskey xray yankee zulu alpha bravo charlie delta echo foxtrot golf hotel india juliet "
        "kilo lima mike november oscar papa quebec romeo sierra tango uniform")


def experiments():
    out = []
    def lst(cid, fmt, text, font=None, size=None, compat=11, items=4, body=None):
        out.append({"id": cid, "kind": "list", "fmt": fmt, "text": text, "font": font, "size": size, "compat": compat,
                    "items": items, "body": body})
    lst("l_num", "decimal", "%1.")
    lst("l_sym", "bullet", "", "Symbol")
    lst("l_sym20", "bullet", "", "Symbol", 40)
    lst("l_sym15", "bullet", "", "Symbol", compat=15)
    lst("l_wing", "bullet", "", "Wingdings")
    lst("l_sym3", "bullet", "", "Symbol", items=2, body=LONG)
    lst("l_num3", "decimal", "%1.", items=2, body=LONG)
    def pic(cid, ext, compat=11):
        out.append({"id": cid, "kind": "pic", "ext": ext, "compat": compat})
    pic("p_ext", (19050, 0, 9525, 0))
    pic("p_noext", (0, 0, 0, 0))
    pic("p_extt", (0, 19050, 0, 19050))
    def wide(cid, cx, br=True, ext=(19050, 0, 0, 0), text=True):
        out.append({"id": cid, "kind": "wide", "cx": cx, "br": br, "ext": ext, "compat": 11, "text": text})
    wide("o_wide", 5715000)
    wide("o_wide0", 5715000, ext=(0, 0, 0, 0))
    wide("o_narrow", 5080000)
    wide("o_widenobr", 5715000, br=False)
    wide("o_alone", 5080000, br=False, text=False)
    wide("o_alonebr", 5080000, text=False)
    wide("o_widealone", 5715000, br=False, text=False)
    return out


def body_of(c):
    if c["kind"] == "list":
        ppr = '<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>'
        items = "".join(para(text_run(c["body"] or f"Item number {k + 1}"), ppr) for k in range(c["items"]))
        return para(text_run("Before the list")) + items + para(text_run("After the list"))
    if c["kind"] == "pic":
        ppr = '<w:rPr>' + ARIAL + '<w:b/><w:u w:val="single"/></w:rPr>'
        head = (f'<w:r><w:rPr>{ARIAL}<w:b/><w:u w:val="single"/></w:rPr><w:t>CALL FOR ABSTRACTS</w:t></w:r>'
                f'<w:r><w:rPr>{ARIAL}<w:b/><w:u w:val="single"/></w:rPr><w:t xml:space="preserve">  </w:t></w:r>'
                f'<w:r><w:rPr>{ARIAL}<w:b/><w:u w:val="single"/></w:rPr><w:tab/></w:r>'
                f'<w:r><w:rPr>{ARIAL}<w:b/><w:u w:val="single"/></w:rPr><w:tab/><w:t xml:space="preserve">{" " * 80}</w:t></w:r>'
                + picture(5, 200025, 200025, c["ext"])
                + f'<w:r><w:rPr>{ARIAL}<w:b/><w:vertAlign w:val="superscript"/></w:rPr><w:t>TOP</w:t></w:r>')
        return (para(text_run("Before the heading")) + f'<w:p><w:pPr><w:keepNext/>{ppr}</w:pPr>{head}</w:p>'
                + para(text_run("After the heading")))
    runs = picture(1, c["cx"], 800100, c["ext"]) + ('<w:r><w:br/></w:r>' if c["br"] else "")
    if c.get("text", True):
        runs += f'<w:r><w:rPr><w:rFonts w:ascii="Verdana" w:hAnsi="Verdana"/><w:sz w:val="22"/></w:rPr><w:t>Listserv Announcements</w:t></w:r>'
    ppr = f'<w:jc w:val="center"/><w:rPr>{ARIAL}<w:b/></w:rPr>'
    return f'<w:p><w:pPr>{ppr}</w:pPr>{runs}</w:p>' + para(text_run("After the masthead"))


def numbering(c):
    if c["kind"] != "list":
        return None
    font = f'<w:rFonts w:ascii="{c["font"]}" w:hAnsi="{c["font"]}" w:hint="default"/>' if c["font"] else ""
    size = f'<w:sz w:val="{c["size"]}"/>' if c["size"] else ""
    rpr = f"<w:rPr>{font}{size}</w:rPr>" if font or size else ""
    return (XML_HEAD + f'<w:numbering {W_NS}><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/>'
            f'<w:numFmt w:val="{c["fmt"]}"/><w:lvlText w:val="{c["text"]}"/><w:lvlJc w:val="left"/>'
            f'<w:pPr><w:tabs><w:tab w:val="num" w:pos="720"/></w:tabs><w:ind w:left="720" w:hanging="360"/></w:pPr>{rpr}</w:lvl>'
            '</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>')


def write(path, c):
    sect = ('<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" '
            'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>')
    document = XML_HEAD + f"<w:document {W_NS}><w:body>{body_of(c)}{sect}</w:body></w:document>"
    styles = (XML_HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" '
              'w:eastAsia="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:lang w:val="en-US" '
              'w:eastAsia="en-US" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    compat = ("" if c["compat"] == 11 else
              f'<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
              f'w:val="{c["compat"]}"/></w:compat>')
    settings = XML_HEAD + f'<w:settings {W_NS}><w:defaultTabStop w:val="720"/>{compat}</w:settings>'
    num = numbering(c)
    rels = ('<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
            '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
            '<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/p.png"/>')
    if num:
        rels += '<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>'
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", XML_HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>'
                   '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                   '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                   '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
                   + ('<Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>' if num else "")
                   + "</Types>")
        z.writestr("_rels/.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   + rels + "</Relationships>")
        z.writestr("word/document.xml", document)
        z.writestr("word/styles.xml", styles)
        z.writestr("word/settings.xml", settings)
        z.writestr("word/media/p.png", png())
        if num:
            z.writestr("word/numbering.xml", num)


RPC_E_CALL_REJECTED = -2147418111


def com_retry(fn, *args, **kwargs):
    import pythoncom
    for _ in range(120):
        try:
            return fn(*args, **kwargs)
        except pythoncom.com_error as e:
            if e.args[0] != RPC_E_CALL_REJECTED:
                raise
            time.sleep(0.5)
    raise RuntimeError("Word kept rejecting the call")


def export(directory):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = experiments()
    for c in cases:
        write(os.path.join(directory, c["id"] + ".docx"), c)
    pythoncom.CoInitialize()
    word = com_retry(wc.DispatchEx, "Word.Application")
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for c in cases:
            path = os.path.abspath(os.path.join(directory, c["id"] + ".docx"))
            doc = com_retry(word.Documents.Open, FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                            Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            try:
                com_retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False,
                          OptimizeFor=0, Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                          DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                com_retry(doc.Close, SaveChanges=0)
            print(c["id"], flush=True)
    finally:
        try:
            com_retry(word.Quit, 0)
        finally:
            pythoncom.CoUninitialize()


def measure(pdf):
    """Text baselines (y, first x, text) and image boxes of page 1."""
    import pymupdf
    with pymupdf.open(pdf) as d:
        page = d[0]
        lines = {}
        for b in page.get_text("dict")["blocks"]:
            for l in b.get("lines", []):
                for s in l["spans"]:
                    if s["text"].strip():
                        lines.setdefault(round(s["origin"][1], 2), []).append((round(s["origin"][0], 2), s["text"]))
        rows = [(y, min(v)[0], "".join(t for _, t in sorted(v))[:24]) for y, v in sorted(lines.items())]
        images = [[round(v, 2) for v in im["bbox"]] for im in page.get_image_info()]
    return {"lines": rows, "images": images}


def report(directory):
    result = {}
    for c in experiments():
        pdf = os.path.join(directory, c["id"] + ".pdf")
        if os.path.exists(pdf):
            result[c["id"]] = measure(pdf)
    with open(os.path.join(directory, "result.json"), "w", encoding="utf-8") as f:
        json.dump(result, f, indent=1)
    for cid, m in result.items():
        ys = [y for y, _, _ in m["lines"]]
        print(cid, "baselines", ys, "gaps", [round(b - a, 2) for a, b in zip(ys, ys[1:])], "images", m["images"])


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in ("run", "report"):
        sys.exit(__doc__)
    if sys.argv[1] == "run":
        export(sys.argv[2])
    report(sys.argv[2])


if __name__ == "__main__":
    main()
