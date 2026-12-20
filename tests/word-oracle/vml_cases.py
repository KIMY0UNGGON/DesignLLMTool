"""Word oracle: VML pictures (`v:imagedata`) and Word's text watermark (`v:textpath`) (record 376).

The product draws no VML picture: an inline `w:pict` picture is a placeholder box one font size wide without the picture's
height, a floating one is a placeholder too, and the watermark Word's Design > Watermark writes into the header (a `v:shape` of
type `_x0000_t136` with a `v:textpath`) is not drawn. These synthetic cases write the XML Word writes (its shape types, its
watermark shape) with one 72 x 36 pt solid red picture, change one thing at a time, and read from Word's PDF: the picture's
rectangle and the colour at its centre, the watermark's paths (fill colour, opacity, bounds) and every text line.

Hypotheses (written before measuring):
  V1  an inline VML picture (no `position:absolute`) is an inline picture of the style's width and height on the baseline, in the
      body and in a header, as a DrawingML one (§4.21 P1).
  V2  `position:absolute` places it by `margin-left`/`margin-top` from `mso-position-horizontal-relative` /
      `-vertical-relative` (page, margin; default for a header shape: the column and the paragraph), or by
      `mso-position-horizontal`/`-vertical` (center, right, ...) in that frame, as `wp:positionH`/`wp:positionV`.
  V3  a floating VML picture takes no width in its line; `w10:wrap type="square"` makes body text go around it, as a DrawingML
      anchor; without `w10:wrap` text does not wrap.
  V4  a negative `z-index` is behind the text; in a header it is under the body anyway (§4.21 P6).
  V5  the text watermark is its string drawn in the `v:textpath` font, stretched to fill the shape's box (`fitshape`), filled
      with `fillcolor` at the `v:fill` opacity, without an outline (`stroked="f"`), turned by `rotation` (clockwise degrees)
      about the box's centre, centred in the margins.
  V6  the picture watermark's washout (`gain="19661f" blacklevel="22938f"`) draws the picture lighter: about 30 % of its colour
      over white.

Usage (Windows, Word installed; python -I):
  vml_cases.py run DIR [CASE...]   write the cases, open each in a new Word, export a PDF and read it
  vml_cases.py show DIR            print what was read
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
      'xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" '
      'xmlns:w10="urn:schemas-microsoft-com:office:word" '
      'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
      'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
      'xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"')
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
WORDS = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon".split()
PG = ('<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" '
      'w:footer="720" w:gutter="0"/>')

T75 = ('<v:shapetype id="_x0000_t75" coordsize="21600,21600" o:spt="75" o:preferrelative="t" path="m@4@5l@4@11@9@11@9@5xe" '
       'filled="f" stroked="f"><v:stroke joinstyle="miter"/><v:formulas><v:f eqn="if lineDrawn pixelLineWidth 0"/>'
       '<v:f eqn="sum @0 1 0"/><v:f eqn="sum 0 0 @1"/><v:f eqn="prod @2 1 2"/><v:f eqn="prod @3 21600 pixelWidth"/>'
       '<v:f eqn="prod @3 21600 pixelHeight"/><v:f eqn="sum @0 0 1"/><v:f eqn="prod @6 1 2"/><v:f eqn="prod @7 21600 pixelWidth"/>'
       '<v:f eqn="sum @8 21600 0"/><v:f eqn="prod @7 21600 pixelHeight"/><v:f eqn="sum @10 21600 0"/></v:formulas>'
       '<v:path o:extrusionok="f" gradientshapeok="t" o:connecttype="rect"/><o:lock v:ext="edit" aspectratio="t"/></v:shapetype>')
T136 = ('<v:shapetype id="_x0000_t136" coordsize="21600,21600" o:spt="136" adj="10800" path="m@7,l@8,m@5,21600l@6,21600e">'
        '<v:formulas><v:f eqn="sum #0 0 10800"/><v:f eqn="prod #0 2 1"/><v:f eqn="sum 21600 0 @1"/><v:f eqn="sum 0 0 @2"/>'
        '<v:f eqn="sum 21600 0 @3"/><v:f eqn="if @0 @3 0"/><v:f eqn="if @0 21600 @1"/><v:f eqn="if @0 0 @2"/>'
        '<v:f eqn="if @0 @4 21600"/><v:f eqn="mid @5 @6"/><v:f eqn="mid @8 @5"/><v:f eqn="mid @7 @8"/><v:f eqn="mid @6 @7"/>'
        '<v:f eqn="sum @6 0 @5"/></v:formulas><v:path textpathok="t" o:connecttype="custom" o:connectlocs="@9,0;@10,10800;@11,21600;@12,10800" '
        'o:connectangles="270,180,90,0"/><v:textpath on="t" fitshape="t"/><v:handles><v:h position="#0,bottomRight" xrange="6629,14971"/>'
        '</v:handles><o:lock v:ext="edit" text="t" shapetype="t"/></v:shapetype>')

POS_MARGIN_CENTER = ("mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;"
                     "mso-position-vertical-relative:margin")

# case id -> (where the object goes: "body"/"header", the object's XML)


def picture(style, extra="", wrap=""):
    return (f'<w:r><w:pict>{T75}<v:shape id="_x0000_s1025" type="#_x0000_t75" style="{style}"{extra}>'
            f'<v:imagedata r:id="rIdImg" o:title="logo"/>{wrap}</v:shape></w:pict></w:r>')


def drawing(width_pt, height_pt):
    cx, cy = int(width_pt * 12700), int(height_pt * 12700)
    return (f'<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
            '<wp:docPr id="1" name="Picture 1"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">'
            '<pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="image1.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/>'
            f'<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>'
            '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>')


def watermark(text, style, fill='fillcolor="silver" stroked="f"', inner='<v:fill opacity=".5"/>', font='&quot;Calibri&quot;'):
    return (f'<w:sdt><w:sdtPr><w:id w:val="-1"/><w:docPartObj><w:docPartGallery w:val="Watermarks"/><w:docPartUnique/></w:docPartObj>'
            f'</w:sdtPr><w:sdtContent><w:p><w:pPr><w:pStyle w:val="Header"/></w:pPr><w:r><w:rPr><w:noProof/></w:rPr><w:pict>{T136}'
            f'<v:shape id="PowerPlusWaterMarkObject1" o:spid="_x0000_s2049" type="#_x0000_t136" style="{style}" o:allowincell="f" {fill}>'
            f'{inner}<v:textpath style="font-family:{font};font-size:1pt" string="{text}"/>'
            '<w10:wrap anchorx="margin" anchory="margin"/></v:shape></w:pict></w:r></w:p></w:sdtContent></w:sdt>')


WM_DIAG = ("position:absolute;margin-left:0;margin-top:0;width:527.85pt;height:131.95pt;rotation:315;z-index:-251657216;"
           + POS_MARGIN_CENTER)
WM_HORIZ = "position:absolute;margin-left:0;margin-top:0;width:468pt;height:117pt;z-index:-251657216;" + POS_MARGIN_CENTER
ABS = "position:absolute;margin-left:{x}pt;margin-top:{y}pt;width:72pt;height:36pt;z-index:{z};{rel}"
PAGE_REL = "mso-position-horizontal-relative:page;mso-position-vertical-relative:page"
MARGIN_REL = "mso-position-horizontal-relative:margin;mso-position-vertical-relative:margin"
SQUARE = '<w10:wrap type="square"/>'
BODY_REL = "mso-position-horizontal-relative:margin;mso-position-vertical-relative:page"

CASES = {
    "inl_body": ("body", picture("width:72pt;height:36pt")),
    "inl_hdr": ("header", picture("width:72pt;height:36pt")),
    "abs_page": ("header", picture(ABS.format(x=72, y=18, z=251659264, rel=PAGE_REL))),
    "abs_margin": ("header", picture(ABS.format(x=36, y=12, z=251659264, rel=MARGIN_REL))),
    "abs_default": ("header", picture(ABS.format(x=36, y=6, z=251659264, rel=""))),
    "abs_center": ("header", picture("position:absolute;margin-left:0;margin-top:0;width:72pt;height:36pt;z-index:251659264;"
                                     "mso-position-horizontal:center;mso-position-horizontal-relative:page;"
                                     "mso-position-vertical:top;mso-position-vertical-relative:page")),
    "abs_body_none": ("body", picture(ABS.format(x=0, y=100, z=251659264, rel=BODY_REL))),
    "abs_body_square": ("body", picture(ABS.format(x=0, y=100, z=251659264, rel=BODY_REL), wrap=SQUARE)),
    "abs_body_behind": ("body", picture(ABS.format(x=0, y=100, z=-251659264, rel=BODY_REL))),
    "pic_wm": ("header", picture("position:absolute;margin-left:0;margin-top:0;width:216pt;height:108pt;z-index:-251657216;"
                                 + POS_MARGIN_CENTER, extra=' o:allowincell="f"').replace('o:title="logo"/>', 'o:title="logo" gain="19661f" blacklevel="22938f"/>')),
    "wm_diag": ("header", watermark("CONFIDENTIAL", WM_DIAG)),
    "wm_horiz": ("header", watermark("DRAFT", WM_HORIZ)),
    "wm_red": ("header", watermark("DRAFT", WM_HORIZ, fill='fillcolor="#c00000" stroked="f"', inner="")),
    "wm_font": ("header", watermark("SAMPLE", WM_HORIZ.replace("width:468pt;height:117pt", "width:300pt;height:60pt"),
                                    font="&quot;Times New Roman&quot;")),
}
# Picture lines under a multiple line spacing (word-linebreak-model.md left them unmeasured): "alone" puts the object as the whole
# of paragraph B02; the options are the document's default line (240ths), font, size (half points) and space after (twips).
CALIBRI = {"font": "Calibri", "sz": 22, "after": 160}
for line in (240, 259, 360, 480):
    CASES[f"m_alone_{line}"] = ("alone", picture("width:74.1pt;height:48.9pt"), dict(CALIBRI, line=line))
    CASES[f"m_text_{line}"] = ("body", picture("width:74.1pt;height:48.9pt"), dict(CALIBRI, line=line))
CASES["m_dml_alone_259"] = ("alone", drawing(74.1, 48.9), dict(CALIBRI, line=259))
CASES["m_dml_text_259"] = ("body", drawing(74.1, 48.9), dict(CALIBRI, line=259))
# A floating picture in the same paragraph (its run takes no width): the line is still a picture alone.
CASES["m_anchor_259"] = ("alone", picture(ABS.format(x=300, y=600, z=251659264, rel=PAGE_REL)).replace("_x0000_s1025", "_x0000_s1026")
                         + picture("width:74.1pt;height:48.9pt"), dict(CALIBRI, line=259))
CASES["m_alone_360_arial"] = ("alone", picture("width:74.1pt;height:48.9pt"), {"font": "Arial", "sz": 24, "after": 0, "line": 360})


def png(width, height, rgb):
    raw = b"".join(b"\x00" + bytes(rgb) * width for _ in range(height))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def run(t):
    return f'<w:r><w:t xml:space="preserve">{t}</w:t></w:r>'


def write(path, cid):
    where, obj = CASES[cid][:2]
    opts = dict({"font": "Arial", "sz": 24, "after": 0, "line": 240}, **(CASES[cid][2] if len(CASES[cid]) > 2 else {}))
    if obj.startswith("<w:sdt>"):
        header = obj + f'<w:p>{run("HT plain header text")}</w:p>'
    elif where == "header":
        header = f'<w:p>{run("HT object here ")}{obj}{run(" after")}</w:p><w:p>{run("HE end of the header")}</w:p>'
    else:
        header = f'<w:p>{run("HT plain header text")}</w:p>'
    paras = []
    for k in range(1, 61):
        t = f"B{k:02d} " + " ".join(WORDS[(k + j) % len(WORDS)] for j in range(9))
        if k == 1 and where == "body":
            paras.append(f'<w:p>{run("B01 before ")}{obj}{run(" after " + t[4:])}</w:p>')
        elif k == 2 and where == "alone":
            paras.append(f"<w:p>{obj}</w:p>")
        else:
            paras.append(f"<w:p>{run(t)}</w:p>")
    refs = '<w:headerReference w:type="default" r:id="rIdH"/>'
    document = HEAD + f'<w:document {NS}><w:body>{"".join(paras)}<w:sectPr>{refs}{PG}<w:cols w:space="720"/></w:sectPr></w:body></w:document>'
    font, sz = opts["font"], opts["sz"]
    styles = (HEAD + f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" '
              f'w:cs="{font}"/><w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>'
              f'<w:spacing w:after="{opts["after"]}" w:line="{opts["line"]}" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
              '<w:style w:type="paragraph" w:styleId="Header"><w:name w:val="header"/><w:basedOn w:val="Normal"/></w:style></w:styles>')
    settings = HEAD + f'<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    ct = "application/vnd.openxmlformats-officedocument.wordprocessingml"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    rels = lambda body: HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>'
    image_rel = f'<Relationship Id="rIdImg" Type="{rel}/image" Target="media/image1.png"/>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Default Extension="png" ContentType="image/png"/>'
        f'<Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/>'
        f'<Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/>'
        f'<Override PartName="/word/header1.xml" ContentType="{ct}.header+xml"/></Types>',
        "_rels/.rels": rels(f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/>'),
        "word/_rels/document.xml.rels": rels(
            f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/>'
            f'<Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/>'
            f'<Relationship Id="rIdH" Type="{rel}/header" Target="header1.xml"/>{image_rel}'),
        "word/_rels/header1.xml.rels": rels(image_rel),
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
        "word/header1.xml": HEAD + f"<w:hdr {NS}>{header}</w:hdr>",
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))
        z.writestr("word/media/image1.png", png(96, 48, (255, 0, 0)))


def read_pdf(pdf):
    import pymupdf
    page = pymupdf.open(pdf)[0]
    pictures = []
    for info in page.get_image_info():
        x0, top, x1, bottom = info["bbox"]
        cx, cy = (x0 + x1) / 2, (top + bottom) / 2
        pix = page.get_pixmap(matrix=pymupdf.Matrix(2, 2), clip=pymupdf.Rect(cx - 1, cy - 1, cx + 1, cy + 1))
        pictures.append([round(x0, 2), round(top, 2), round(x1, 2), round(bottom, 2), list(pix.pixel(1, 1))[:3]])
    paths = []
    for d in page.get_drawings():
        r = d["rect"]
        paths.append([round(r.x0, 2), round(r.y0, 2), round(r.x1, 2), round(r.y1, 2), d.get("fill"), d.get("fill_opacity"),
                      d.get("color"), len(d["items"])])
    lines = []
    for block in page.get_text("dict")["blocks"]:
        for line in block.get("lines", []):
            spans = [s for s in line["spans"] if s["text"].strip()]
            if not spans:
                continue
            x0, top, x1, bottom = line["bbox"]
            lines.append([round(x0, 2), round(x1, 2), round(top, 2), round(bottom, 2), round(spans[0]["origin"][1], 2),
                          [round(v, 3) for v in line["dir"]], spans[0]["font"], round(spans[0]["size"], 2),
                          "".join(s["text"] for s in line["spans"])[:40]])
    return {"pictures": pictures, "paths": paths, "lines": sorted(lines, key=lambda r: (r[4], r[0]))}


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
            path = os.path.abspath(os.path.join(directory, f"vml_{cid}.docx"))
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
        for p in result["paths"][:4]:
            print("  path", p)
        if len(result["paths"]) > 4:
            print("  paths", len(result["paths"]))
        for x0, x1, top, bottom, base, direction, font, size, t in result["lines"]:
            if t[:1] in "H" or t.startswith(("B01", "B02", "B03", "B04", "B05")) or direction != [1.0, 0.0]:
                print(f"  x{x0:6.2f}-{x1:6.2f} top {top:6.2f} base {base:6.2f} {direction} {font} {size} {t[:30]}")


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
