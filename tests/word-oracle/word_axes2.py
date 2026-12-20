# -*- coding: utf-8 -*-
"""Measure Word's answers for the second set of crossed DOCX conditions (docs/office/word-axes2.md).

    python -I tests/word-oracle/word_axes2.py docs/office/word-axes2.jsonl              # measure every case
    python -I tests/word-oracle/word_axes2.py out.jsonl --only list/label/ganada        # measure some cases (printed, no write)
    python -I tests/word-oracle/word_axes2.py --reopen DIR docs/office/word-axes2.jsonl # add Word's reading of product outputs

Families (each case names a base document and, for edits, one operation):
- list: numbering formats x start value x lvlRestart, three levels, a w:num with startOverride and one without that shares
  the abstract list, list paragraphs separated by a normal paragraph and by a table, a list paragraph in a cell. Truth:
  Range.ListFormat.ListString of every marked paragraph, before and after insert/delete/level edits.
- style: heading 1-3 with basedOn chains, a custom style based on heading 3, a character style, direct formatting on top,
  a table style with firstRow and banded rows; two docDefaults. Truth: font size, bold, italic, colour of the first
  character and space before/after of every marked paragraph, and its page; also after named-style edits.
- field: PAGE / NUMPAGES / SECTIONPAGES in footers (complex and simple, \\* ROMAN, restarted and roman section numbering);
  TOC, SEQ, REF and PAGEREF in the body with stale cached results. Truth: the footer text of every page in Word's PDF;
  every body paragraph's text as Word shows it, and after Fields.Update (F9), before and after edits.
- review: insertions, deletions and comments, with trackRevisions on and off, x edits near and inside them. Truth: the
  revisions (type, text), comments (scope, text, orphans) and paragraph texts read from Word's saved document.
- image: inline and anchored pictures (square, tight, top-and-bottom) x position reference x anchor paragraph. Truth: the
  picture's page and box in Word's PDF, and the page and line top of every marked paragraph.
- header: three sections x even/odd headers x linked or own headers x title page. Truth: the header and footer tokens of
  every page of Word's PDF. A header text edit that the product has no operation for. (Setting LinkToPrevious through
  COM with alerts off does not take: Word answers its confirmation with No; the self-check stops on it, so it is not a case.)

Every distinct part of the base documents is stored once (`{"blobs": base64 ZIP named by SHA-256}`) and each base
lists its parts (`{"base": name, "parts": {name: sha256}}`), so the Rust replay
(crates/formats/docx/src/word_axes2.rs) opens exactly the bytes Word measured; each case stores the parts' SHA-256.
No expected value is written by hand: every expected value is what this Word reported, laid out or saved.

Self-checks: Word reads back the case's sections, list levels, styles, revisions, comments and fields; the PDF has the
page count Word reports and marked paragraphs on the pages Information reports; Word's unedited save reads back as input.

--reopen: opens each product output written by the replay (DLT_WORD_AXES2_OUT=DIR) in Word without repair and records
what Word reads (labels, body text, revisions, comments) as `{"reopen": id, ...}` lines of the same file.

Word runs in its own DispatchEx instance, invisible, alerts off, quit in `finally`. Needs pywin32 and PyMuPDF.
"""
import base64
import datetime
import hashlib
import io
import json
import os
import re
import struct
import sys
import tempfile
import zipfile
import zlib
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import word_axes as wa  # noqa: E402

W = wa.W
R = wa.R
NSW = wa.NSW
WP = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
PIC = "http://schemas.openxmlformats.org/drawingml/2006/picture"
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
MARKER = re.compile(r"^(P\d{3}|R\d{2}C\d)(?=[ \r\x07]|$)")
FOOTER_FIELDS = re.compile(r"(FTR[A-Z]+) PG-(.*?)-OF-(.*?)-SP-(.*?)-END")
CT_MAIN = "application/vnd.openxmlformats-officedocument.wordprocessingml."
WORDS = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo".split()


def filler(n, count):
    return " ".join(WORDS[(n * 5 + i) % len(WORDS)] for i in range(count))


# ---------------------------------------------------------------- XML building

def esc(text):
    return wa.esc(text).replace('"', "&quot;")


def r(text, rpr=""):
    return '<w:r>%s<w:t xml:space="preserve">%s</w:t></w:r>' % ("<w:rPr>%s</w:rPr>" % rpr if rpr else "", esc(text))


def p(content, ppr=""):
    """A paragraph: `content` is run XML or plain text (one run)."""
    if not content.startswith("<"):
        content = r(content)
    return "<w:p>%s%s</w:p>" % ("<w:pPr>%s</w:pPr>" % ppr if ppr else "", content)


def field(instr, cached, rpr=""):
    """A complex field with a cached result."""
    pr = "<w:rPr>%s</w:rPr>" % rpr if rpr else ""
    return ('<w:r>%s<w:fldChar w:fldCharType="begin"/></w:r><w:r>%s<w:instrText xml:space="preserve"> %s </w:instrText></w:r>'
            '<w:r>%s<w:fldChar w:fldCharType="separate"/></w:r>%s<w:r>%s<w:fldChar w:fldCharType="end"/></w:r>'
            % (pr, pr, esc(instr), pr, r(cached, rpr), pr))


def simple_field(instr, cached):
    return '<w:fldSimple w:instr=" %s ">%s</w:fldSimple>' % (esc(instr), r(cached))


def sect(page=(11906, 16838), margins=(1440, 1440, 1440, 1440, 708, 708), refs="", extra="", kind=None):
    out = refs
    if kind:
        out += '<w:type w:val="%s"/>' % kind
    out += '<w:pgSz w:w="%d" w:h="%d"/>' % page
    out += '<w:pgMar w:top="%d" w:right="%d" w:bottom="%d" w:left="%d" w:header="%d" w:footer="%d" w:gutter="0"/>' % margins
    out += extra + '<w:cols w:space="720"/><w:docGrid w:linePitch="360"/>'
    return "<w:sectPr>%s</w:sectPr>" % out


def styles_xml(font=("Times New Roman", "Malgun Gothic"), size=22, after=0, line=240, extra=""):
    ascii_font, ea_font = font
    borders = "".join('<w:%s w:val="single" w:sz="4" w:space="0" w:color="auto"/>' % e for e in ("top", "left", "bottom", "right", "insideH", "insideV"))
    return (HEAD + '<w:styles xmlns:w="%s"><w:docDefaults><w:rPrDefault><w:rPr>'
            '<w:rFonts w:ascii="%s" w:eastAsia="%s" w:hAnsi="%s" w:cs="%s"/><w:sz w:val="%d"/><w:szCs w:val="%d"/>'
            '<w:lang w:val="en-US" w:eastAsia="ko-KR" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>'
            '<w:spacing w:after="%d" w:line="%d" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
            '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>'
            '<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style>'
            '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/>'
            '<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
            '<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:uiPriority w:val="39"/>'
            '<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders>%s</w:tblBorders></w:tblPr></w:style>'
            '%s</w:styles>' % (W, ascii_font, ea_font, ascii_font, ascii_font, size, size, after, line, borders, extra))


def table(grid, rows, style="TableGrid", look=""):
    cols = "".join('<w:gridCol w:w="%d"/>' % w for w in grid)
    body = ""
    for row in rows:
        cells = "".join('<w:tc><w:tcPr><w:tcW w:w="%d" w:type="dxa"/></w:tcPr>%s</w:tc>' % (w, c) for w, c in zip(grid, row))
        body += "<w:tr>%s</w:tr>" % cells
    return ('<w:tbl><w:tblPr><w:tblStyle w:val="%s"/><w:tblW w:w="0" w:type="auto"/>%s</w:tblPr><w:tblGrid>%s</w:tblGrid>%s</w:tbl>'
            % (style, look, cols, body))


def png(rgb, size=16):
    """A solid-colour RGB PNG, deterministic."""
    raw = b"".join(b"\x00" + bytes(rgb) * size for _ in range(size))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def package(body, styles, numbering=None, settings="", parts=(), doc_ns=""):
    """Package parts by name. `parts`: (name, relationship type or None, content type or None, rId, bytes or text)."""
    rels = ['<Relationship Id="rId1" Type="%s/styles" Target="styles.xml"/>' % R,
            '<Relationship Id="rId2" Type="%s/settings" Target="settings.xml"/>' % R]
    overrides = ['<Override PartName="/word/document.xml" ContentType="%sdocument.main+xml"/>' % CT_MAIN,
                 '<Override PartName="/word/styles.xml" ContentType="%sstyles+xml"/>' % CT_MAIN,
                 '<Override PartName="/word/settings.xml" ContentType="%ssettings+xml"/>' % CT_MAIN]
    out = {}
    extra = list(parts)
    if numbering is not None:
        extra.append(("word/numbering.xml", "numbering", CT_MAIN + "numbering+xml", "rId3",
                      HEAD + '<w:numbering xmlns:w="%s">%s</w:numbering>' % (W, numbering)))
    defaults = []
    for name, rel, ctype, rid, content in extra:
        out[name] = content
        if rel:
            rels.append('<Relationship Id="%s" Type="%s/%s" Target="%s"/>' % (rid, R, rel, name[len("word/"):]))
        if ctype:
            overrides.append('<Override PartName="/%s" ContentType="%s"/>' % (name, ctype))
        elif name.endswith(".png") and "png" not in defaults:
            defaults.append("png")
    out["word/document.xml"] = (HEAD + '<w:document xmlns:w="%s" xmlns:r="%s"%s><w:body>%s</w:body></w:document>'
                                % (W, R, doc_ns, body))
    out["word/styles.xml"] = styles
    out["word/settings.xml"] = (HEAD + '<w:settings xmlns:w="%s">%s<w:defaultTabStop w:val="720"/><w:characterSpacingControl w:val="doNotCompress"/>'
                                '<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
                                % (W, settings))
    out["word/_rels/document.xml.rels"] = HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">%s</Relationships>' % "".join(rels)
    out["_rels/.rels"] = (HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                          '<Relationship Id="rId1" Type="%s/officeDocument" Target="word/document.xml"/></Relationships>' % R)
    out["[Content_Types].xml"] = (HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                                  '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                                  '<Default Extension="xml" ContentType="application/xml"/>%s%s</Types>'
                                  % ("".join('<Default Extension="png" ContentType="image/png"/>' for _ in defaults), "".join(overrides)))
    return {name: (v if isinstance(v, bytes) else v.encode("utf-8")) for name, v in out.items()}


def blob_line(blobs):
    """Every distinct part of the base documents, once: a deflated ZIP whose entries are named by their SHA-256, base64."""
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for sha in sorted(blobs):
            z.writestr(sha, blobs[sha])
    return {"blobs": base64.b64encode(buf.getvalue()).decode()}


def output_digest(data):
    """SHA-256 of a product output with revision dates blanked (the product stamps the time of the edit); mirrored in Rust."""
    h = hashlib.sha256()
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        for name in sorted(z.namelist()):
            h.update(name.encode("utf-8") + b"\0" + re.sub(rb'w:date="[^"]*"', b'w:date=""', z.read(name)) + b"\0")
    return h.hexdigest()


def body_digest(body):
    """SHA-256 of the paragraph texts as compact JSON with sorted keys; the replay hashes its own reading the same way (serde_json sorts keys)."""
    return hashlib.sha256(json.dumps(body, ensure_ascii=False, separators=(",", ":"), sort_keys=True).encode("utf-8")).hexdigest()


def hashes(parts):
    return {n: hashlib.sha256(b).hexdigest() for n, b in sorted(parts.items())}


# ---------------------------------------------------------------- list family

LIST_FORMATS = ["decimal", "decimalZero", "upperRoman", "lowerRoman", "upperLetter", "lowerLetter", "ganada", "chosung",
                "decimalEnclosedCircle", "koreanDigital", "koreanCounting", "bullet"]
# (marker, num id or None, ilvl) in document order; "table" puts the next two in a table row.
LIST_SEQUENCE = [("P001", 1, 0), ("P002", 1, 0), ("P003", 1, 1), ("P004", 1, 1), ("P005", 1, 2), ("P006", 1, 0),
                 ("P007", 1, 1), ("P008", None, 0), ("P009", 1, 0), ("table", None, 0), ("P010", 1, 0), ("P011", 2, 0),
                 ("P012", 2, 1), ("P013", 3, 0), ("P014", 1, 0), ("P015", 1, 2)]
CELLS = [("R01C1", 1, 0), ("R01C2", None, 0)]


def list_numbering(fmt, start, never):
    levels = ""
    for ilvl, text in ((0, "%1."), (1, "%2)"), (2, "%1.%2.%3")):
        if fmt == "bullet":
            f, text = "bullet", "•◦▪"[ilvl]
        else:
            f = fmt
        restart = '<w:lvlRestart w:val="0"/>' if never and ilvl == 1 else ""
        levels += ('<w:lvl w:ilvl="%d"><w:start w:val="%d"/><w:numFmt w:val="%s"/>%s<w:lvlText w:val="%s"/><w:lvlJc w:val="left"/>'
                   '<w:pPr><w:ind w:left="%d" w:hanging="400"/></w:pPr></w:lvl>' % (ilvl, start if ilvl < 2 else 1, f, restart, text, 400 * (ilvl + 1)))
    return ('<w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="multilevel"/>%s</w:abstractNum>'
            '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>'
            '<w:num w:numId="2"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="%d"/></w:lvlOverride></w:num>'
            '<w:num w:numId="3"><w:abstractNumId w:val="0"/></w:num>' % (levels, start))


def list_para(marker, num, ilvl, n):
    ppr = '<w:numPr><w:ilvl w:val="%d"/><w:numId w:val="%d"/></w:numPr>' % (ilvl, num) if num else ""
    return p("%s %s" % (marker, filler(n, 3)), ppr)


def list_base(fmt, start, never):
    body = ""
    for n, (marker, num, ilvl) in enumerate(LIST_SEQUENCE):
        if marker == "table":
            body += table([4500, 4500], [[list_para(m, nm, lv, n) for m, nm, lv in CELLS]])
        else:
            body += list_para(marker, num, ilvl, n)
    body += sect()
    return package(body, styles_xml(("Malgun Gothic", "Malgun Gothic")), numbering=list_numbering(fmt, start, never))


def list_markers():
    out = []
    for marker, num, ilvl in LIST_SEQUENCE:
        out.extend(CELLS if marker == "table" else [(marker, num, ilvl)])
    return out


# ---------------------------------------------------------------- style family

def style_defs(color_custom="7030A0"):
    return (
        '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>'
        '<w:pPr><w:keepNext/><w:spacing w:before="480" w:after="120"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr></w:style>'
        '<w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Heading1"/><w:next w:val="Normal"/><w:qFormat/>'
        '<w:pPr><w:spacing w:before="360"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style>'
        '<w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Heading2"/><w:next w:val="Normal"/><w:qFormat/>'
        '<w:pPr><w:spacing w:before="240"/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:i/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:style>'
        '<w:style w:type="paragraph" w:customStyle="1" w:styleId="Callout"><w:name w:val="Callout"/><w:basedOn w:val="Heading3"/><w:qFormat/>'
        '<w:pPr><w:spacing w:after="240"/></w:pPr><w:rPr><w:b w:val="0"/><w:color w:val="%s"/></w:rPr></w:style>'
        '<w:style w:type="character" w:customStyle="1" w:styleId="Strong2"><w:name w:val="Strong2"/><w:basedOn w:val="DefaultParagraphFont"/>'
        '<w:rPr><w:b/><w:color w:val="C00000"/></w:rPr></w:style>'
        '<w:style w:type="table" w:customStyle="1" w:styleId="Banded"><w:name w:val="Banded"/><w:basedOn w:val="TableGrid"/>'
        '<w:tblPr><w:tblStyleRowBandSize w:val="1"/></w:tblPr>'
        '<w:tblStylePr w:type="firstRow"><w:rPr><w:b/><w:sz w:val="28"/><w:szCs w:val="28"/><w:color w:val="1F4E79"/></w:rPr></w:tblStylePr>'
        '<w:tblStylePr w:type="band1Horz"><w:rPr><w:i/></w:rPr></w:tblStylePr>'
        '<w:tblStylePr w:type="band2Horz"><w:rPr><w:color w:val="0070C0"/></w:rPr></w:tblStylePr></w:style>' % color_custom)


def style_base(script, defaults):
    font = ("Times New Roman", "Malgun Gothic") if script == "la" else ("Malgun Gothic", "Malgun Gothic")
    after, line = (160, 259) if defaults == "word2016" else (0, 240)
    n = 0
    body = ""

    def nxt():
        nonlocal n
        n += 1
        return "P%03d" % n

    def text(m, count):
        return "%s %s" % (m, filler(n, count) if script == "la" else " ".join("가나다 라마바 사아자 차카타 파하".split()[(n + i) % 5] for i in range(count)))
    for group in range(5):
        body += p(text(nxt(), 3), '<w:pStyle w:val="Heading1"/>')
        for _ in range(3):
            body += p(text(nxt(), 40))
        body += p(text(nxt(), 3), '<w:pStyle w:val="Heading2"/>')
        for _ in range(2):
            body += p(text(nxt(), 40))
        m = nxt()
        body += p(r(text(m, 3), '<w:b w:val="0"/><w:sz w:val="20"/><w:szCs w:val="20"/>'), '<w:pStyle w:val="Heading2"/>')
        body += p(text(nxt(), 30))
        body += p(text(nxt(), 3), '<w:pStyle w:val="Heading3"/>')
        m = nxt()
        body += p(r(text(m, 2), '<w:rStyle w:val="Strong2"/>') + r(" " + filler(n, 30)))
        body += p(text(nxt(), 3), '<w:pStyle w:val="Callout"/>')
        m = nxt()
        body += p(r(text(m, 3), '<w:i w:val="0"/>'), '<w:pStyle w:val="Callout"/><w:spacing w:before="0" w:after="0"/>')
        body += p(text(nxt(), 30))
        if group == 1:
            look = '<w:tblLook w:val="0420" w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/>'
            rows = [[p("R%02dC%d %s" % (row, col, filler(row + col, 2))) for col in (1, 2)] for row in range(1, 5)]
            body += table([4500, 4500], rows, "Banded", look)
    body += sect()
    return package(body, styles_xml(font, 22, after, line, style_defs()))


# ---------------------------------------------------------------- field family

def footer_part(token, form, page_switch):
    page_instr = "PAGE" + (" \\* ROMAN" if page_switch == "roman" else "")
    if form == "complex":
        content = r("%s PG-" % token) + field(page_instr, "9") + r("-OF-") + field("NUMPAGES", "9") + r("-SP-") + field("SECTIONPAGES", "9") + r("-END")
    else:
        content = r("%s PG-" % token) + simple_field(page_instr, "9") + r("-OF-") + simple_field("NUMPAGES", "9") + r("-SP-") + simple_field("SECTIONPAGES", "9") + r("-END")
    return HEAD + '<w:ftr xmlns:w="%s" xmlns:r="%s">%s</w:ftr>' % (W, R, p(content))


def page_field_base(numbering, form, page_switch):
    body = ""
    for n in range(1, 181):
        para = p("P%03d %s" % (n, filler(n, 5)))
        if n == 90:
            para = p("P%03d %s" % (n, filler(n, 5)), sect(refs='<w:footerReference w:type="default" r:id="rIdF1"/>'))
            body += para
            continue
        body += para
    pg = {"continue": "", "restart5": '<w:pgNumType w:start="5"/>', "roman": '<w:pgNumType w:fmt="lowerRoman" w:start="1"/>'}[numbering]
    body += sect(refs='<w:footerReference w:type="default" r:id="rIdF2"/>', extra=pg, kind="nextPage")
    parts = [("word/footer1.xml", "footer", CT_MAIN + "footer+xml", "rIdF1", footer_part("FTRA", form, page_switch)),
             ("word/footer2.xml", "footer", CT_MAIN + "footer+xml", "rIdF2", footer_part("FTRB", form, page_switch))]
    return package(body, styles_xml(), parts=parts)


def body_field_base():
    h1 = '<w:pStyle w:val="Heading1"/>'
    toc_ppr = '<w:pStyle w:val="TOC1"/><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="9016"/></w:tabs>'
    toc = [p('<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \\o "1-3" </w:instrText></w:r>'
             '<w:r><w:fldChar w:fldCharType="separate"/></w:r>' + r("Alpha heading\t9"), toc_ppr),
           p(r("Bravo heading\t9") + '<w:r><w:fldChar w:fldCharType="end"/></w:r>', toc_ppr)]
    body = p("P001 Contents") + "".join(toc) + p("P002 %s" % filler(2, 8))
    caption = '<w:pStyle w:val="Caption"/>'
    body += p("Alpha heading", h1)
    body += p("P003 %s" % filler(3, 8))
    body += p(r("P004 Figure ") + field("SEQ Figure \\* ARABIC", "1") + r(" first"), caption)
    body += p("Bravo heading", h1)
    body += p(r("P005 Figure ") + '<w:bookmarkStart w:id="0" w:name="_Ref1"/>' + field("SEQ Figure \\* ARABIC", "1") + '<w:bookmarkEnd w:id="0"/>' + r(" second"), caption)
    body += p(r("P006 Table ") + field("SEQ Table \\* ROMAN", "I") + r(" first"), caption)
    body += p("Charlie heading", h1)
    body += p(r("P007 Figure ") + field("SEQ Figure \\* ARABIC", "1") + r(" third"), caption)
    body += p(r("P008 Table ") + field("SEQ Table \\* ROMAN", "I") + r(" second"), caption)
    body += p(r("P009 see Figure ") + field("REF _Ref1 \\h", "9") + r(" on page ") + field("PAGEREF _Ref1 \\h", "9") + r(" now ") + field("PAGE", "9"))
    body += sect()
    extra = ('<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>'
             '<w:pPr><w:keepNext/><w:pageBreakBefore/><w:spacing w:before="240" w:after="120"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>'
             '<w:style w:type="paragraph" w:styleId="TOC1"><w:name w:val="toc 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:pPr><w:spacing w:after="100"/></w:pPr></w:style>'
             '<w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:rPr><w:i/></w:rPr></w:style>')
    return package(body, styles_xml(extra=extra))


# ---------------------------------------------------------------- review family

def review_base(track):
    ins = '<w:ins w:id="11" w:author="Rev" w:date="2026-01-01T00:00:00Z">%s</w:ins>' % r("INSERTED one")
    dele = '<w:del w:id="12" w:author="Rev" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">DELETED two</w:delText></w:r></w:del>'
    ref = '<w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="%d"/></w:r>'
    body = p("P001 alpha bravo charlie delta")
    body += p(r("P002 echo ") + ins + r(" foxtrot golf"))
    body += p(r("P003 hotel ") + '<w:commentRangeStart w:id="1"/>' + r("india juliet") + '<w:commentRangeEnd w:id="1"/>' + ref % 1 + r(" kilo lima"))
    body += p(r("P004 mike ") + dele + r(" november"))
    body += p(r("P005 oscar ") + '<w:commentRangeStart w:id="2"/>' + r("papa") + '<w:commentRangeEnd w:id="2"/>' + ref % 2 + r(" quebec"))
    body += p("P006 romeo sierra tango")
    body += sect()
    comments = HEAD + '<w:comments xmlns:w="%s">%s</w:comments>' % (W, "".join(
        '<w:comment w:id="%d" w:author="Rev" w:date="2026-01-01T00:00:00Z" w:initials="R"><w:p><w:pPr><w:pStyle w:val="CommentText"/></w:pPr>'
        '<w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:annotationRef/></w:r>%s</w:p></w:comment>' % (i, r("C%d note" % i)) for i in (1, 2)))
    extra = ('<w:style w:type="paragraph" w:styleId="CommentText"><w:name w:val="annotation text"/><w:basedOn w:val="Normal"/><w:rPr><w:sz w:val="20"/></w:rPr></w:style>'
             '<w:style w:type="character" w:styleId="CommentReference"><w:name w:val="annotation reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:sz w:val="16"/></w:rPr></w:style>')
    parts = [("word/comments.xml", "comments", CT_MAIN + "comments+xml", "rId4", comments)]
    return package(body, styles_xml(extra=extra), settings="<w:trackRevisions/>" if track else "", parts=parts)


def text_of(el, deleted=False):
    out = ""
    for c in el.iter():
        if c.tag == NSW + "t" or (deleted and c.tag == NSW + "delText"):
            out += c.text or ""
    return out


def review_struct(document_xml, comments_xml):
    """Revisions, comments and paragraph texts of a saved document (mirrored in word_axes2.rs)."""
    root = ET.fromstring(document_xml)
    body = root.find(NSW + "body")
    parent = {c: p for p in root.iter() for c in p}
    # Each revision in document order: [kind, text, index of its top-level block in body, where]. where is "mark" for a
    # paragraph-mark revision (w:pPr/w:rPr/w:ins|del, text "¶") and "run" for one around runs. The block index counts every
    # body child, sectPr included, as the Rust mirror does.
    revisions = []
    for index, block in enumerate(body):
        for el in block.iter():
            if el.tag in (NSW + "ins", NSW + "del"):
                kind = el.tag[len(NSW):]
                runs = [c for c in el if c.tag == NSW + "r"]
                mark = parent.get(el) is not None and parent[el].tag == NSW + "rPr" and parent[parent[el]].tag == NSW + "pPr"
                revisions.append([kind, "".join(text_of(c, True) for c in runs) if runs else "¶", index, "mark" if mark else "run"])
    notes = {}
    if comments_xml is not None:
        for c in ET.fromstring(comments_xml).findall(NSW + "comment"):
            notes[c.get(NSW + "id")] = text_of(c)
    order, scopes, open_ids, refs = [], {}, [], set()
    for el in body.iter():
        if el.tag == NSW + "commentRangeStart":
            cid = el.get(NSW + "id")
            if cid not in order:
                order.append(cid)
            scopes.setdefault(cid, "")
            open_ids.append(cid)
        elif el.tag == NSW + "commentRangeEnd":
            cid = el.get(NSW + "id")
            if cid in open_ids:
                open_ids.remove(cid)
        elif el.tag == NSW + "commentReference":
            cid = el.get(NSW + "id")
            refs.add(cid)
            if cid not in order:
                order.append(cid)
        elif el.tag == NSW + "t":
            for cid in open_ids:
                scopes[cid] += el.text or ""
    comments = [{"text": notes.get(cid), "scope": scopes.get(cid), "ref": cid in refs} for cid in order]
    orphans = sorted(t for cid, t in notes.items() if cid not in order)
    paras = [b["text"] if b["t"] == "p" else "<table>" for b in wa.text_only(wa.body_struct(document_xml, None))]
    return {"paras": paras, "revisions": revisions, "comments": comments, "orphans": orphans}


def package_review(path):
    with zipfile.ZipFile(path) as z:
        names = z.namelist()
        return review_struct(z.read("word/document.xml"), z.read("word/comments.xml") if "word/comments.xml" in names else None)


# ---------------------------------------------------------------- image family

def drawing(kind, wrap, rel, cx, cy):
    graphic = ('<a:graphic xmlns:a="%s"><a:graphicData uri="%s"><pic:pic xmlns:pic="%s"><pic:nvPicPr><pic:cNvPr id="1" name="img.png"/><pic:cNvPicPr/></pic:nvPicPr>'
               '<pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>'
               '<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="%d" cy="%d"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>'
               % (A, PIC, PIC, cx, cy))
    if kind == "inline":
        return ('<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="%d" cy="%d"/><wp:effectExtent l="0" t="0" r="0" b="0"/>'
                '<wp:docPr id="1" name="Picture 1"/><wp:cNvGraphicFramePr/>%s</wp:inline></w:drawing></w:r>' % (cx, cy, graphic))
    if rel == "para":
        pos = ('<wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>'
               '<wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>')
    else:
        pos = ('<wp:positionH relativeFrom="margin"><wp:align>right</wp:align></wp:positionH>'
               '<wp:positionV relativeFrom="page"><wp:posOffset>2743200</wp:posOffset></wp:positionV>')
    wraps = {"square": '<wp:wrapSquare wrapText="bothSides"/>',
             "tight": '<wp:wrapTight wrapText="bothSides"><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/><wp:lineTo x="0" y="21600"/>'
                      '<wp:lineTo x="21600" y="21600"/><wp:lineTo x="21600" y="0"/><wp:lineTo x="0" y="0"/></wp:wrapPolygon></wp:wrapTight>',
             "topbottom": "<wp:wrapTopAndBottom/>"}
    return ('<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="251659264" behindDoc="0" locked="0" '
            'layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>%s<wp:extent cx="%d" cy="%d"/><wp:effectExtent l="0" t="0" r="0" b="0"/>%s'
            '<wp:docPr id="1" name="Picture 1"/><wp:cNvGraphicFramePr/>%s</wp:anchor></w:drawing></w:r>' % (pos, cx, cy, wraps[wrap], graphic))


def image_base(kind, wrap, rel, at):
    cx, cy = (1828800, 914400) if kind == "inline" else (1828800, 1371600)
    body = ""
    for n in range(1, 71):
        text = "P%03d %s" % (n, filler(n, 14))
        if n == at:
            body += p(r(text[:5]) + drawing(kind, wrap, rel, cx, cy) + r(text[5:]))
        else:
            body += p(text)
    body += sect()
    parts = [("word/media/image1.png", "image", None, "rIdImg", png((200, 60, 40)))]
    ns = ' xmlns:wp="%s"' % WP
    return package(body, styles_xml(after=120), parts=parts, doc_ns=ns)


# ---------------------------------------------------------------- header family

def hdr(tag, token, lines=1):
    paras = "".join(p("%s %d" % (token, k)) for k in range(1, lines + 1))
    return HEAD + '<w:%s xmlns:w="%s" xmlns:r="%s">%s</w:%s>' % (tag, W, R, paras, tag)


def header_base(even_odd, sec2, sec2_title, sec3):
    parts = []
    counter = [0]

    def ref(tag, kind, token):
        counter[0] += 1
        rid = "rIdH%d" % counter[0]
        name = "word/%s%d.xml" % (tag, counter[0])
        parts.append((name, tag, CT_MAIN + tag + "+xml", rid, hdr("hdr" if tag == "header" else "ftr", token)))
        return '<w:%sReference w:type="%s" r:id="%s"/>' % (tag, kind, rid)
    refs1 = ref("header", "default", "HDRADEF") + ref("header", "first", "HDRAFIRST")
    if even_odd:
        refs1 += ref("header", "even", "HDRAEVEN")
    refs1 += ref("footer", "default", "FTRADEF") + ref("footer", "first", "FTRAFIRST")
    refs2 = ref("header", "default", "HDRBDEF") if sec2 == "own" else ""
    refs3 = ref("header", "first", "HDRCFIRST") if sec3 == "own_first" else ""
    body = ""
    n = 0
    for s, (refs, title, last) in enumerate(((refs1, True, False), (refs2, sec2_title, False), (refs3, sec3 == "own_first", True))):
        for k in range(100):
            n += 1
            text = "P%03d %s" % (n, filler(n, 5))
            if k == 99 and not last:
                body += p(text, sect(refs=refs, extra="<w:titlePg/>" if title else "", kind="nextPage" if s else None))
            else:
                body += p(text)
        if last:
            body += sect(refs=refs, extra="<w:titlePg/>" if title else "", kind="nextPage")
    return package(body, styles_xml(), settings="<w:evenAndOddHeaders/>" if even_odd else "", parts=parts)


# ---------------------------------------------------------------- cases

def all_cases():
    bases, cases = {}, []

    def base(name, parts):
        bases[name] = parts
        return name

    def add(case_id, family, b, axes, op=None, bugs=()):
        case = {"id": case_id, "family": family, "base": b, "bugs": list(bugs), "axes": axes}
        if op:
            case["op"] = op
        cases.append(case)

    # list labels
    for fmt in LIST_FORMATS:
        for start in (1, 13):
            b = base("list/%s/%d" % (fmt, start), list_base(fmt, start, False))
            add("list/label/%s/start%d" % (fmt, start), "list", b, {"format": fmt, "start": start, "restart": "default"})
    for fmt in ("decimal", "ganada", "upperLetter", "decimalEnclosedCircle"):
        b = base("list/%s/1/never" % fmt, list_base(fmt, 1, True))
        add("list/label/%s/start1/never" % fmt, "list", b, {"format": fmt, "start": 1, "restart": "never"})
    for fmt in ("decimal", "ganada"):
        b = "list/%s/1" % fmt
        edits = {"insert_item_after_P002": {"op": "insert_para", "after": "P002", "text": "P016 new item", "list": "same"},
                 "insert_plain_after_P001": {"op": "insert_para", "after": "P001", "text": "P016 plain", "list": "none"},
                 "delete_P002": {"op": "remove", "target": "P002"},
                 "delete_P008": {"op": "remove", "target": "P008"},
                 "level_P003_to_0": {"op": "level", "target": "P003", "level": 0},
                 "level_P001_to_1": {"op": "level", "target": "P001", "level": 1}}
        for name, op in edits.items():
            add("list/edit/%s/%s" % (fmt, name), "list", b, {"format": fmt, "edit": name}, op)

    # styles
    for script in ("la", "ko"):
        for defaults in ("zero", "word2016"):
            b = base("style/%s/%s" % (script, defaults), style_base(script, defaults))
            add("style/%s/%s" % (script, defaults), "style", b, {"script": script, "defaults": defaults})
        b = "style/%s/zero" % script
        add("style/%s/zero/named_h2_size_bold" % script, "style", b, {"script": script, "edit": "named_h2_size_bold"},
            {"op": "named", "style": "heading 2", "size": 10, "bold": False})
        add("style/%s/zero/named_h1_italic" % script, "style", b, {"script": script, "edit": "named_h1_italic"},
            {"op": "named", "style": "heading 1", "italic": True})
        add("style/%s/zero/named_callout_size" % script, "style", b, {"script": script, "edit": "named_callout_size"},
            {"op": "named", "style": "Callout", "size": 16})
        add("style/%s/zero/insert_h1_after_P003" % script, "style", b, {"script": script, "edit": "insert_h1"},
            {"op": "insert_para", "after": "P003", "text": "P099 inserted heading", "style": "heading 1", "like": "P001"})

    # fields
    for numbering in ("continue", "restart5", "roman"):
        for form in ("complex", "simple"):
            for switch in ("arabic", "roman"):
                b = base("field/page/%s/%s/%s" % (numbering, form, switch), page_field_base(numbering, form, switch))
                add("field/page/%s/%s/%s" % (numbering, form, switch), "field_page", b, {"section2": numbering, "form": form, "page_switch": switch})
    b = base("field/body", body_field_base())
    for name, op in {"none": None,
                     "set_text_heading": {"op": "set_text", "find": "Bravo heading", "text": "Zulu heading"},
                     "remove_P004": {"op": "remove", "target": "P004"},
                     "insert_break_after_P002": {"op": "insert_para", "after": "P002", "text": "P010 pushed", "page_break_before": True}}.items():
        add("field/body/%s" % name, "field_body", b, {"edit": name}, op)

    # review
    for track in (False, True):
        b = base("review/%s" % ("track" if track else "notrack"), review_base(track))
        for name, op in {"replace_P001": {"op": "replace", "target": "P001", "find": "bravo", "text": "XY"},
                         "replace_P002_next_to_ins": {"op": "replace", "target": "P002", "find": "echo", "text": "XY"},
                         "replace_P002_inside_ins": {"op": "replace", "target": "P002", "find": "one", "text": "XY"},
                         "replace_P003_inside_comment": {"op": "replace", "target": "P003", "find": "juliet", "text": "XY"},
                         "replace_P003_outside_comment": {"op": "replace", "target": "P003", "find": "lima", "text": "XY"},
                         "replace_P004_next_to_del": {"op": "replace", "target": "P004", "find": "november", "text": "XY"},
                         "insert_after_P004": {"op": "insert_para", "after": "P004", "text": "P007 inserted"},
                         "remove_P005": {"op": "remove", "target": "P005"},
                         "set_text_P003": {"op": "set_text", "target": "P003", "text": "P003 replaced"}}.items():
            add("review/%s/%s" % ("track" if track else "notrack", name), "review", b, {"track": track, "edit": name}, op, ["W08"])

    # images
    for at in (10, 33):
        b = base("image/inline/%d" % at, image_base("inline", None, None, at))
        add("image/inline/P%03d" % at, "image", b, {"kind": "inline", "at": at}, bugs=["W08"])
        for wrap in ("square", "tight", "topbottom"):
            for rel in ("para", "page"):
                b = base("image/%s/%s/%d" % (wrap, rel, at), image_base("anchor", wrap, rel, at))
                add("image/%s/%s/P%03d" % (wrap, rel, at), "image", b, {"kind": "anchor", "wrap": wrap, "relative": rel, "at": at}, bugs=["W08"])

    # headers
    for even_odd in (False, True):
        for sec2 in ("linked", "own"):
            for sec2_title in (False, True):
                for sec3 in ("linked", "own_first"):
                    name = "header/%s/sec2_%s%s/sec3_%s" % ("evenodd" if even_odd else "oddonly", sec2, "_title" if sec2_title else "", sec3)
                    b = base(name, header_base(even_odd, sec2, sec2_title, sec3))
                    add(name, "header", b, {"even_odd": even_odd, "sec2": sec2, "sec2_title": sec2_title, "sec3": sec3}, bugs=["W01", "W04"])
    b = "header/oddonly/sec2_own/sec3_linked"
    add("header/edit/sec2_default_text", "header", b, {"edit": "sec2_default_text"},
        {"op": "header_text", "section": 2, "kind": 1, "text": "HDRBNEW 1"}, ["W04"])
    return bases, cases


# ---------------------------------------------------------------- Word side

def word_text(text):
    return text.replace("\r", "").replace("\x07", "").replace("\x0c", "")


def marked(doc):
    """Marked paragraphs: marker -> Paragraph, in document order."""
    out = {}
    for para in doc.Paragraphs:
        m = MARKER.match(para.Range.Text.lstrip("\x0c"))
        if m and m.group(1) not in out:
            out[m.group(1)] = para
    return out


def find_text(doc, para, needle):
    rng = para.Range.Duplicate
    ok = rng.Find.Execute(needle, True, False, False, False, False, True, 0)
    wa.require(ok and rng.Text == needle, "find %r in %r" % (needle, para.Range.Text))
    return rng


def labels(doc):
    return {m: para.Range.ListFormat.ListString for m, para in marked(doc).items()}


def layout_of(doc):
    """The page and top (pt, Information(6)) of each marked paragraph's first character, in document order.

    Same measure as word_axes.py `measure_layout`: the marker's start position after Repaginate. The Rust replay compares
    `y` with the half-pixel tolerance (word_axes.rs `Y_TOLERANCE_PT`).
    """
    doc.Repaginate()
    markers, pages, tops = [], [], []
    for m, para in marked(doc).items():
        start = para.Range.Start + para.Range.Text.index(m)
        rng = doc.Range(start, start)
        markers.append(m)
        pages.append(rng.Information(3))
        tops.append(round(rng.Information(6), 2))
    return {"markers": markers, "page": pages, "y": tops}


def color_hex(value):
    if value in (-16777216, 9999999) or value is None:
        return "000000" if value == -16777216 else None
    value = int(value)
    return "%02X%02X%02X" % (value & 0xFF, (value >> 8) & 0xFF, (value >> 16) & 0xFF)


def tri(value):
    return None if value == 9999999 else bool(value)


PROP_FIELDS = ["size", "bold", "italic", "color", "before", "after", "page"]


def style_props(doc):
    """By marker: the values of PROP_FIELDS."""
    out = {}
    for m, para in marked(doc).items():
        start = para.Range.Start + para.Range.Text.index(m)
        first = doc.Range(start, start + 1)
        f = first.Font
        out[m] = [round(float(f.Size), 2), tri(f.Bold), tri(f.Italic), color_hex(f.Color),
                  round(float(para.Format.SpaceBefore), 2), round(float(para.Format.SpaceAfter), 2), first.Information(3)]
    return out


def pdf_pages(doc, scratch):
    import pymupdf
    doc.Repaginate()
    pages = doc.ComputeStatistics(2)
    pdf = os.path.join(scratch, "case.pdf")
    doc.ExportAsFixedFormat(pdf, 17, False, 0, 0, 0, 0, 0, False, True, 0, False, True, False)
    out = []
    with pymupdf.open(pdf) as d:
        wa.require(d.page_count == pages, "PDF pages %d != %d" % (d.page_count, pages))
        for page in d:
            images = [[round(v, 1) for v in info["bbox"]] for info in page.get_image_info()]
            out.append({"text": page.get_text(), "images": images})
    return out


def marker_layout(doc, pdf):
    found = {}
    for m, para in marked(doc).items():
        start = para.Range.Start + para.Range.Text.index(m)
        rng = doc.Range(start, start)
        # The top of the marker's line: ComputeStatistics(1) counts one line for a paragraph that wraps beside a floating picture.
        found[m] = {"page": rng.Information(3), "y": round(rng.Information(6), 2)}
    pdf_marker = {}
    for i, page in enumerate(pdf, start=1):
        for m in re.findall(r"\b(P\d{3}|R\d{2}C\d)\b", page["text"]):
            pdf_marker.setdefault(m, i)
    for m, info in found.items():
        wa.require(pdf_marker.get(m) == info["page"], "%s: PDF page %s, Information %s" % (m, pdf_marker.get(m), info["page"]))
    return found


def check_lists(doc, case):
    if not case["id"].startswith("list/label"):
        return
    seq = {m: (num, ilvl) for m, num, ilvl in list_markers()}
    for m, para in marked(doc).items():
        num, ilvl = seq[m]
        lf = para.Range.ListFormat
        if num:
            wa.require(lf.ListType != 0 and lf.ListLevelNumber == ilvl + 1, "%s level %s" % (m, lf.ListLevelNumber))
        else:
            wa.require(lf.ListType == 0, "%s is a list paragraph" % m)
    wa.require(list(marked(doc)) == [m for m, _, _ in list_markers()], "list markers differ")


def apply_edit(doc, op):
    kind = op["op"]
    paras = marked(doc)
    if kind == "remove":
        paras[op["target"]].Range.Delete()
    elif kind == "replace":
        find_text(doc, paras[op["target"]], op["find"]).Text = op["text"]
    elif kind == "set_text":
        if "find" in op:
            para = next(p_ for p_ in doc.Paragraphs if word_text(p_.Range.Text) == op["find"])
        else:
            para = paras[op["target"]]
        wa.text_range(doc, para, 0, -1).Text = op["text"]
    elif kind == "insert_para":
        new = wa.new_paragraph_after(doc, paras[op["after"]])
        if op.get("list") == "none":
            new.Range.ListFormat.RemoveNumbers()
        if op.get("style"):
            new.Style = doc.Styles(STYLE_ENUM[op["style"]])
        wa.text_range(doc, new, 0, -1).Text = op["text"]
        if op.get("page_break_before"):
            new.Format.PageBreakBefore = True
    elif kind == "level":
        paras[op["target"]].Range.ListFormat.ListLevelNumber = op["level"] + 1
    elif kind == "named":
        style = doc.Styles(STYLE_ENUM.get(op["style"], op["style"]))
        if "size" in op:
            style.Font.Size = op["size"]
        if "bold" in op:
            style.Font.Bold = op["bold"]
        if "italic" in op:
            style.Font.Italic = op["italic"]
    elif kind == "header_text":
        hf = doc.Sections(op["section"]).Headers(op["kind"])
        rng = hf.Range
        rng.MoveEnd(1, -1)
        rng.Text = op["text"]
        wa.require(word_text(hf.Range.Text) == op["text"], "header text %r" % hf.Range.Text)
    else:
        raise ValueError(kind)


STYLE_ENUM = {"heading 1": -2, "heading 2": -3, "heading 3": -4}


def save_copy(doc, scratch, name):
    path = os.path.join(scratch, name)
    if os.path.exists(path):
        os.remove(path)
    doc.SaveAs2(path, 16)
    return path


def body_texts(doc):
    return [word_text(para.Range.Text) for para in doc.Paragraphs]


def check_style_setup(doc, case):
    names = {"Heading1": -2, "Heading2": -3, "Heading3": -4}
    for sid, enum in names.items():
        base = doc.Styles(enum).BaseStyle
        wa.require(base is not None, "style %s" % sid)
    wa.require(doc.Styles("Callout").BaseStyle.NameLocal == doc.Styles(-4).NameLocal, "Callout is not based on heading 3")
    wa.require(doc.Tables.Count == 1 and doc.Tables(1).Style.NameLocal == "Banded", "table style")


def measure(word, case, parts, scratch):
    family = case["family"]
    op = case.get("op")
    path = os.path.join(scratch, "case.docx")
    wa.write_docx(parts, path)
    doc = wa.open_doc(word, path)
    out = {"parts": hashes(parts)}
    try:
        wa.require(doc.CompatibilityMode == 15, "compatibility mode")
        if family == "list":
            check_lists(doc, case)
            if op:
                apply_edit(doc, op)
            out["labels"] = labels(doc)
            out["layout"] = layout_of(doc)
        elif family == "style":
            check_style_setup(doc, case)
            if op:
                apply_edit(doc, op)
            out["prop_fields"] = PROP_FIELDS
            out["props"] = style_props(doc)
            out["pages"] = doc.ComputeStatistics(2)
            out["layout"] = layout_of(doc)
        elif family == "field_page":
            wa.require(doc.Sections.Count == 2, "sections")
            pdf = pdf_pages(doc, scratch)
            out["footers"] = [" ".join("/".join(m) for m in FOOTER_FIELDS.findall(pg["text"])) for pg in pdf]
            wa.require(all(out["footers"]), "a page without footer fields")
            out["layout"] = layout_of(doc)
        elif family == "field_body":
            begins = parts["word/document.xml"].count(b'fldCharType="begin"')
            wa.require(doc.Fields.Count == begins and doc.TablesOfContents.Count == 1, "fields %d != %d" % (doc.Fields.Count, begins))
            if op:
                apply_edit(doc, op)
            out["cached"] = body_texts(doc)
            out["layout_cached"] = layout_of(doc)
            doc.Fields.Update()
            doc.TablesOfContents(1).Update()
            doc.Repaginate()
            out["updated"] = body_texts(doc)
            out["layout"] = layout_of(doc)
        elif family == "review":
            want_rev = 2
            wa.require(doc.Revisions.Count == want_rev, "revisions %d" % doc.Revisions.Count)
            wa.require(doc.Comments.Count == 2 and doc.Comments(1).Scope.Text == "india juliet", "comments")
            wa.require(bool(doc.TrackRevisions) == case["axes"]["track"], "track revisions %s" % doc.TrackRevisions)
            same = save_copy(doc, scratch, "same.docx")
            wa.require(package_review(same) == review_struct(parts["word/document.xml"], parts["word/comments.xml"]),
                       "Word's unedited save reads back differently: %s" % package_review(same))
            if op:
                try:
                    apply_edit(doc, op)
                except wa.SetupMismatch:
                    raise
                except Exception as e:
                    out["refused"] = str(e)[:200]
                    return out
            out["word_counts"] = {"revisions": doc.Revisions.Count, "comments": doc.Comments.Count}
            edited = save_copy(doc, scratch, "edited.docx")
            out["review"] = package_review(edited)
        elif family == "image":
            pdf = pdf_pages(doc, scratch)
            images = [(i, box) for i, pg in enumerate(pdf, start=1) for box in pg["images"]]
            wa.require(len(images) == 1, "images in PDF %s" % images)
            page, box = images[0]
            want_w = 144.0
            want_h = 72.0 if case["axes"]["kind"] == "inline" else 108.0
            wa.require(abs(box[2] - box[0] - want_w) < 0.6 and abs(box[3] - box[1] - want_h) < 0.6, "image size %s" % box)
            if case["axes"]["kind"] == "inline":
                wa.require(doc.InlineShapes.Count == 1 and doc.InlineShapes(1).Range.Information(3) == page, "inline page")
            else:
                wa.require(doc.Shapes.Count == 1, "shapes %d" % doc.Shapes.Count)
                out["anchor_page"] = doc.Shapes(1).Anchor.Information(3)
            out["image"] = {"page": page, "box": box}
            lay = marker_layout(doc, pdf)
            out["markers"] = list(lay)
            out["page"] = [lay[m]["page"] for m in lay]
            out["y"] = [lay[m]["y"] for m in lay]
            out["pages"] = len(pdf)
        elif family == "header":
            wa.require(doc.Sections.Count == 3, "sections")
            if op:
                apply_edit(doc, op)
            pdf = pdf_pages(doc, scratch)
            out["marks"] = [sorted(set(wa.TOKEN.findall(pg["text"]))) for pg in pdf]
            lay = marker_layout(doc, pdf)
            out["first_page"] = {str(s): lay["P%03d" % (100 * (s - 1) + 1)]["page"] for s in (1, 2, 3)}
            out["layout"] = {"markers": list(lay), "page": [lay[m]["page"] for m in lay], "y": [lay[m]["y"] for m in lay]}
        else:
            raise ValueError(family)
    finally:
        wa.close(doc)
    return out


def measure_all(out_path, only):
    bases, cases = all_cases()
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    dpi, grid = wa.display_grid()
    word = wa.start_word()
    try:
        meta = {"meta": {"word": word.Version, "build": word.Build, "language": word.LanguageSettings.LanguageID(2),
                         "measured": datetime.date.today().isoformat(), "generator": "tests/word-oracle/word_axes2.py",
                         "cases": len(cases), "bases": len({c["base"] for c in cases}), "dpi": dpi, "grid_pt": round(grid, 4)}}
        lines = [json.dumps(meta, ensure_ascii=False)]
        used = []
        for c in cases:
            if c["base"] not in used:
                used.append(c["base"])
        blobs = {hashlib.sha256(data).hexdigest(): data for b in used for data in bases[b].values()}
        lines.append(json.dumps(blob_line(blobs)))
        lines += [json.dumps({"base": b, "parts": hashes(bases[b])}, ensure_ascii=False) for b in used]
        with tempfile.TemporaryDirectory() as scratch:
            for i, case in enumerate(cases, start=1):
                try:
                    case["word"] = measure(word, case, bases[case["base"]], scratch)
                except Exception:
                    print("failed case", case["id"], flush=True)
                    raise
                lines.append(json.dumps(case, ensure_ascii=False))
                if only:
                    print(case["id"], json.dumps({k: v for k, v in case["word"].items() if k != "parts"}, ensure_ascii=False)[:3000])
                if i % 20 == 0:
                    print(f"{i}/{len(cases)}", flush=True)
    finally:
        wa.stop_word(word)
    wa.require_grid(cases, grid)
    if only:
        return
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{len(cases)} cases -> {out_path}")


def reopen(directory, path):
    """Adds Word's reading of each product output (`<id>.docx` + `<id>.json` from the replay) as reopen lines."""
    names = sorted(n for n in os.listdir(directory) if n.endswith(".docx"))
    with open(path, encoding="utf-8") as f:
        kept = [line for line in f.read().splitlines() if line and not line.startswith('{"reopen"')]
    word = wa.start_word()
    records = []
    try:
        with tempfile.TemporaryDirectory() as scratch:
            for name in names:
                file = os.path.abspath(os.path.join(directory, name))
                with open(file[:-5] + ".json", encoding="utf-8") as f:
                    info = json.load(f)
                data = open(file, "rb").read()
                record = {"reopen": info["id"], "digest": output_digest(data)}
                try:
                    doc = wa.open_doc(word, file)
                except Exception as e:
                    record.update(opened=False, error=str(e)[:300])
                    records.append(record)
                    continue
                try:
                    record["opened"] = True
                    record["labels"] = labels(doc)
                    record["counts"] = {"revisions": doc.Revisions.Count, "comments": doc.Comments.Count}
                    saved = save_copy(doc, scratch, "reopen.docx")
                finally:
                    wa.close(doc)
                record["body_sha256"] = body_digest(wa.text_only(wa.package_struct(saved)))
                if info["id"].startswith("review/"):
                    record["review"] = package_review(saved)
                records.append(record)
    finally:
        wa.stop_word(word)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(kept + [json.dumps(r_, ensure_ascii=False) for r_ in records]) + "\n")
    print(f"{len(records)} reopen records -> {path}; not opened: {[r_['reopen'] for r_ in records if not r_['opened']]}")


def main():
    args = sys.argv[1:]
    if args and args[0] == "--reopen":
        reopen(args[1], args[2])
        return
    out = args[0] if args else "docs/office/word-axes2.jsonl"
    only = args[2] if len(args) > 2 and args[1] == "--only" else None
    measure_all(out, only)


if __name__ == "__main__":
    main()
