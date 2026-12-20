# -*- coding: utf-8 -*-
"""Word 16 layout model matrix: one set of DOCX cases for the open layout questions (docs/office/word-layout-model.md).

    python -I tests/word-oracle/layout_model_cases.py build DIR
    python -I tests/word-oracle/layout_model_cases.py measure DIR OUT.jsonl
    python -I tests/word-oracle/layout_model_cases.py analyze OUT.jsonl
    python -I tests/word-oracle/layout_model_cases.py fit OUT.jsonl
    python -I tests/word-oracle/layout_model_cases.py measure2 DIR OUT2.jsonl
    python -I tests/word-oracle/layout_model_cases.py analyze2 OUT2.jsonl
    python -I tests/word-oracle/layout_model_cases.py measure3 DIR OUT3.jsonl
    python -I tests/word-oracle/layout_model_cases.py analyze3 OUT3.jsonl
    python -I tests/word-oracle/layout_model_cases.py measure4 DIR OUT4.jsonl [ID_PREFIX]
    python -I tests/word-oracle/layout_model_cases.py analyze4 OUT4.jsonl
    python -I tests/word-oracle/layout_model_cases.py measure5 DIR OUT5.jsonl [ID_PREFIX]
    python -I tests/word-oracle/layout_model_cases.py analyze5 OUT5.jsonl
    python -I tests/word-oracle/layout_model_cases.py measure6 DIR OUT6.jsonl [ID_PREFIX]
    python -I tests/word-oracle/layout_model_cases.py analyze6 OUT6.jsonl
    python -I tests/word-oracle/layout_model_cases.py measure7 DIR OUT7.jsonl [ID_PREFIX]
    python -I tests/word-oracle/layout_model_cases.py analyze7 OUT7.jsonl
    python -I tests/word-oracle/layout_model_cases.py measure8 DIR OUT8.jsonl [ID_PREFIX]
    python -I tests/word-oracle/layout_model_cases.py analyze8 OUT8.jsonl
    python -I tests/word-oracle/layout_model_cases.py measure9 DIR OUT9.jsonl [ID_PREFIX]
    python -I tests/word-oracle/layout_model_cases.py measure10 DIR OUT10.jsonl [ID_PREFIX]
    python -I tests/word-oracle/layout_model_cases.py build10 DIR
    python -I tests/word-oracle/layout_model_cases.py analyze9 OUT9.jsonl

Families (each case is one DOCX, A4, margins 1 in, page content top 72 pt):
  LINE   line pitch and baseline offset: 4 fonts x 10 paragraph rules x compatibility mode 14/15 (80 cases).
  POS    a raised/lowered/script/bigger/picture run on one line of a 40-line paragraph (3 bases x 9 variants, 27 cases).
  TROW   table row height and table top/bottom: 2 fonts x 6 border sets x cell top/bottom margin 0/5 pt x row rule
         auto/atLeast/exact (30 pt), plus a mixed-height row set (74 cases).
  SPLIT  row split across pages: 2 fonts x header (none, 1 line, 25 lines) x cantSplit x row lines (3, 20, 38, 60)
         x paragraphs before the table (0, 10, 26) (144 cases).
  NOTE   footnote continuation: paragraphs before the reference (0, 20, 40) x footnote lines (5, 30, 60) or two notes
         of 30 lines (12 cases).

Measured quantities are PDF positions (PyMuPDF origin = baseline, pt, page). They do not depend on the display DPI.
Each marked line starts with a token such as L001, R01C1, H01L001, P001, N001 or AFTER; a token is read from the
first span of a PDF text line. The display DPI is recorded in the first line of OUT.jsonl as metadata only.
"""
import ctypes
import json
import os
import re
import statistics
import struct
import sys
import tempfile
import zipfile
import zlib
from xml.sax.saxutils import escape

FONTS = {"tnr": "Times New Roman", "cal": "Calibri", "mal": "Malgun Gothic"}
SAMPLE = {"la": "sample line text", "ko": "가나다라 마바사 아자차"}
W_NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
        'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"')
XML_HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
TOKEN = re.compile(r"(?:^|\s)([A-Z][A-Z0-9]{2,11})(?=\s|$)")
PT = 12700  # EMU per pt

LINE_FONTS = [("tnr", 12, "la"), ("cal", 11, "la"), ("mal", 11, "la"), ("mal", 12, "ko")]
LINE_RULES = [("auto", 240, "single"), ("auto", 276, "m1.15"), ("auto", 360, "m1.5"), ("auto", 480, "m2"),
              ("exact", 300, "exact15"), ("exact", 480, "exact24"), ("exact", 200, "exact10"),
              ("atLeast", 300, "atleast15"), ("atLeast", 480, "atleast24"), ("atLeast", 200, "atleast10")]
POS_BASES = [("tnr", 12), ("mal", 12), ("cal", 11)]
POS_VARIANTS = ["none", "pos_up", "pos_down", "sup", "sub", "big", "pic_auto", "pic_exact15", "pic_atleast15"]
BORDER_MODES = ["none", "tb4", "ih4", "all2", "all4", "all8"]
ROW_RULES = ["auto", "atleast600", "exact600"]


# ---------------------------------------------------------------- DOCX writer
def half(pt):
    return int(round(pt * 2))


def fonts_xml(font):
    f = FONTS[font]
    return f'<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{f}" w:cs="{f}"/>'


def run(item, font, size):
    if item == "BR":
        return "<w:r><w:br/></w:r>"
    if isinstance(item, str):
        item = ("t", item)
    kind = item[0]
    if kind == "raw":
        return item[1]
    if kind == "pic":
        return f"<w:r>{item[1]}</w:r>"
    text = item[1]
    sz, pos, va = size, "", ""
    if kind == "size":
        sz = item[2]
    if kind == "pos":
        pos = f'<w:position w:val="{item[2]}"/>'
    if kind == "sup":
        va = '<w:vertAlign w:val="superscript"/>'
    if kind == "sub":
        va = '<w:vertAlign w:val="subscript"/>'
    rpr = f'<w:rPr>{fonts_xml(font)}{pos}<w:sz w:val="{half(sz)}"/><w:szCs w:val="{half(sz)}"/>{va}</w:rPr>'
    return f'<w:r>{rpr}<w:t xml:space="preserve">{escape(text)}</w:t></w:r>'


def para(items, font, size, line=240, rule="auto", before=0, after=0, jc=None):
    ppr = (f'<w:pPr><w:spacing w:before="{before}" w:after="{after}" w:line="{line}" w:lineRule="{rule}"/>'
           + (f'<w:jc w:val="{jc}"/>' if jc else "") + "</w:pPr>")
    return "<w:p>" + ppr + "".join(run(i, font, size) for i in items) + "</w:p>"


def picture(width_pt, height_pt, rid="rIdImg1", n=1):
    cx, cy = int(width_pt * PT), int(height_pt * PT)
    return ('<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">'
            f'<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>'
            f'<wp:docPr id="{n}" name="Picture {n}"/><wp:cNvGraphicFramePr/>'
            '<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">'
            f'<pic:pic><pic:nvPicPr><pic:cNvPr id="{n}" name="p{n}.png"/><pic:cNvPicPr/></pic:nvPicPr>'
            f'<pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>'
            f'<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>'
            '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>'
            '</a:graphicData></a:graphic></wp:inline></w:drawing></w:r>')


def png_bytes(width=4, height=4, value=0x80):
    raw = b"".join(b"\x00" + bytes([value]) * 3 * width for _ in range(height))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw))
            + chunk(b"IEND", b""))


def border_xml(mode):
    edges = {"top": None, "left": None, "bottom": None, "right": None, "insideH": None, "insideV": None}
    if mode == "tb4":
        edges.update(top=4, bottom=4)
    elif mode == "ih4":
        edges.update(insideH=4)
    elif mode in ("all2", "all4", "all8"):
        sz = int(mode[3:])
        edges = {k: sz for k in edges}
    out = ""
    for name in ["top", "left", "bottom", "right", "insideH", "insideV"]:
        sz = edges[name]
        out += (f'<w:{name} w:val="single" w:sz="{sz}" w:space="0" w:color="auto"/>' if sz
                else f'<w:{name} w:val="nil"/>')
    return f"<w:tblBorders>{out}</w:tblBorders>"


def table(rows, widths, borders, mar_tb_twip):
    """rows: list of (trPr xml, [cell paragraph lists]). Cell margins: top/bottom `mar_tb_twip`, sides 108."""
    grid = "".join(f'<w:gridCol w:w="{w}"/>' for w in widths)
    pr = (f'<w:tblPr><w:tblW w:w="{sum(widths)}" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>{borders}'
          '<w:tblLayout w:type="fixed"/>'
          f'<w:tblCellMar><w:top w:w="{mar_tb_twip}" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
          f'<w:bottom w:w="{mar_tb_twip}" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr>')
    body = ""
    for trpr, cells in rows:
        tcs = "".join(f'<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr>{"".join(paras)}</w:tc>'
                      for w, paras in zip(widths, cells))
        body += f"<w:tr>{trpr}{tcs}</w:tr>"
    return f"<w:tbl>{pr}<w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"


def styles_xml(font, size, extra=""):
    return (XML_HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr>{fonts_xml(font)}'
            f'<w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/><w:lang w:val="en-US" w:eastAsia="ko-KR"/></w:rPr></w:rPrDefault>'
            '<w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault>'
            '</w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
            '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/>'
            '<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
            '<w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>' + extra + '</w:styles>')


def settings_xml(compat, notes, extra=""):
    fp = '<w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr>' if notes else ""
    return (XML_HEAD + f'<w:settings {W_NS}>{extra}{fp}<w:compat><w:compatSetting w:name="compatibilityMode" '
            f'w:uri="http://schemas.microsoft.com/office/word" w:val="{compat}"/></w:compat></w:settings>')


def footnotes_xml(notes, font, size, sep_mode=None):
    sep = ('<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
           '<w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p>'
           '<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>')
    body = "".join(f'<w:footnote w:id="{fid}">{"".join(paras)}</w:footnote>' for fid, paras in notes)
    if sep_mode is not None:
        sep = footnotes_sep_xml(sep_mode)
    return XML_HEAD + f"<w:footnotes {W_NS}>{sep}{body}</w:footnotes>"


def write_docx(path, case):
    font, size = case["font"], case["size"]
    notes = case.get("notes")
    sect = ('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" '
            'w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>')
    document = XML_HEAD + f'<w:document {W_NS}>{case.get("doc_pre", "")}<w:body>{case["body"]}{case.get("sect") or sect}</w:body></w:document>'
    rels = ['<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>',
            '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>']
    ctypes_ = ['<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>',
               '<Default Extension="xml" ContentType="application/xml"/>',
               '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>',
               '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>',
               '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>']
    parts = {}
    if notes:
        rels.append('<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>')
        ctypes_.append('<Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>')
        parts["word/footnotes.xml"] = footnotes_xml(notes, font, size, case.get("sep"))
    if case.get("picture"):
        rels.append('<Relationship Id="rIdImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>')
        ctypes_.append('<Default Extension="png" ContentType="image/png"/>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", XML_HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' + "".join(ctypes_) + "</Types>")
        z.writestr("_rels/.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + "".join(rels) + "</Relationships>")
        z.writestr("word/document.xml", document)
        z.writestr("word/styles.xml", styles_xml(font, size, case.get("styles_extra", "")))
        z.writestr("word/settings.xml", settings_xml(case["compat"], notes and case.get("sep") != "absent", case.get("settings_extra", "")))
        for name, data in parts.items():
            z.writestr(name, data)
        if case.get("picture"):
            z.writestr("word/media/image1.png", png_bytes(value=case.get("png_value", 0x80)))


# ---------------------------------------------------------------- cases
def case(cid, family, params, body, font, size, compat=15, notes=None, picture=False):
    return {"id": cid, "family": family, "params": params, "body": body, "font": font, "size": size,
            "compat": compat, "notes": notes, "picture": picture}


def fam_line():
    out = []
    for font, size, lang in LINE_FONTS:
        for rule, line, label in LINE_RULES:
            for compat in (14, 15):
                items = []
                for i in range(1, 41):
                    if i > 1:
                        items.append("BR")
                    items.append(f"L{i:03d} {SAMPLE[lang]}")
                body = para(items, font, size, line, rule)
                cid = f"line/{font}{size}/{label}/c{compat}"
                out.append(case(cid, "LINE", {"font": font, "size": size, "lang": lang, "rule": rule, "line": line,
                                             "label": label, "compat": compat}, body, font, size, compat))
    return out


def fam_pos():
    out = []
    for font, size in POS_BASES:
        for variant in POS_VARIANTS:
            pic = variant.startswith("pic")
            rule, line = ("auto", 240)
            if variant == "pic_exact15":
                rule, line = "exact", 300
            if variant == "pic_atleast15":
                rule, line = "atLeast", 300
            items_by_line = []
            for i in range(1, 41):
                items = [f"L{i:03d} sample line text"]
                if i == 21:
                    extra = {"none": None, "pos_up": ("pos", " up", 12), "pos_down": ("pos", " down", -12),
                             "sup": ("sup", " sup"), "sub": ("sub", " sub"), "big": ("size", " big", 24)}
                    if variant in extra and extra[variant]:
                        items.append(extra[variant])
                    if pic:
                        items.append(("pic", picture(72, 36)))
                items_by_line.append(items)
            joined = []
            for k, items in enumerate(items_by_line):
                if k:
                    joined.append("BR")
                joined.extend(items)
            body = para(joined, font, size, line, rule)
            cid = f"pos/{font}{size}/{variant}"
            out.append(case(cid, "POS", {"font": font, "size": size, "variant": variant, "rule": rule, "line": line},
                            body, font, size, 15, picture=pic))
    return out


def fam_trow():
    out = []
    configs = []
    for font, size, lang in [("tnr", 12, "la"), ("mal", 12, "ko")]:
        for mode in BORDER_MODES:
            for mar in (0, 100):
                for tr in ROW_RULES:
                    configs.append((font, size, lang, mode, mar, tr, False))
    for font, size, lang in [("tnr", 12, "la"), ("mal", 12, "ko")]:
        configs.append((font, size, lang, "all4", 0, "auto", True))
    for font, size, lang, mode, mar, tr, mixed in configs:
        trpr = {"auto": "", "atleast600": '<w:trPr><w:trHeight w:val="600" w:hRule="atLeast"/></w:trPr>',
                "exact600": '<w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr>'}[tr]
        rows = []
        for r in range(1, 21):
            c1 = [para([f"R{r:02d}C1 {SAMPLE[lang]}"], font, size)]
            if mixed:
                c2 = [para([f"R{r:02d}C2 {SAMPLE[lang]}"], font, size), para([f"R{r:02d}C2b {SAMPLE[lang]}"], font, size)]
            else:
                c2 = [para([f"R{r:02d}C2 {SAMPLE[lang]}"], font, size)]
            rows.append((trpr, [c1, c2]))
        body = para(["B001 before the table"], font, size, after=160)
        body += table(rows, [4500, 4500], border_xml(mode), mar)
        body += para(["AFTER line"], font, size)
        cid = f"trow/{lang}/{mode}/mar{mar}/{tr}" + ("/mixed" if mixed else "")
        out.append(case(cid, "TROW", {"font": font, "size": size, "lang": lang, "border": mode, "mar_twip": mar,
                                     "row_rule": tr, "mixed": mixed}, body, font, size))
    return out


def fam_split():
    out = []
    for font, size, lang in [("tnr", 12, "la"), ("mal", 12, "ko")]:
        for header in ["none", "h1", "h25"]:
            for cant in (False, True):
                for lines2 in (3, 20, 38, 60):
                    for before in (0, 10, 26):
                        body = "".join(para([f"P{k:03d} {SAMPLE[lang]}"], font, size) for k in range(1, before + 1))
                        rows = []
                        if header != "none":
                            n = 1 if header == "h1" else 25
                            rows.append(('<w:trPr><w:tblHeader/></w:trPr>',
                                         [[para([f"H01L{k:03d} header {SAMPLE[lang]}"], font, size) for k in range(1, n + 1)]]))
                        rows.append(("<w:trPr><w:cantSplit/></w:trPr>" if cant else "",
                                     [[para([f"R02L{k:03d} body {SAMPLE[lang]}"], font, size) for k in range(1, lines2 + 1)]]))
                        for r in (3, 4, 5):
                            rows.append(("", [[para([f"R{r:02d}C1 one {SAMPLE[lang]}"], font, size)]]))
                        body += table(rows, [9000], border_xml("all4"), 0)
                        body += para(["AFTER line"], font, size)
                        cid = f"split/{lang}/{header}/{'cant' if cant else 'split'}/L{lines2:02d}/P{before:02d}"
                        out.append(case(cid, "SPLIT", {"font": font, "size": size, "lang": lang, "header": header,
                                                       "cant": cant, "lines2": lines2, "before": before}, body, font, size))
    return out


def fam_note():
    out = []
    configs = [("one", [5]), ("one", [30]), ("one", [60]), ("two", [30, 30])]
    for before in (0, 20, 40):
        for kind, lines in configs:
            body = "".join(para([f"P{k:03d} {SAMPLE['la']}"], "tnr", 12) for k in range(1, before + 1))
            refs = []
            notes = []
            for nid, n in enumerate(lines, start=1):
                refs.append(("raw", f'<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="{nid}"/></w:r>'))
                paras = []
                first = True
                start = 1 if nid == 1 else sum(lines[:nid - 1]) + 1
                for k in range(start, start + n):
                    items = ([("raw", '<w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="20"/><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>')] if first else [])
                    items.append(f"N{k:03d} note {SAMPLE['la']}")
                    first = False
                    paras.append(para(items, "tnr", 10))
                notes.append((nid, paras))
            body += para(["REF body text"] + refs, "tnr", 12)
            body += para(["AFTER line"], "tnr", 12)
            cid = f"note/{kind}{'-'.join(str(x) for x in lines)}/P{before:02d}"
            out.append(case(cid, "NOTE", {"before": before, "kind": kind, "lines": lines}, body, "tnr", 12, 15, notes=notes))
    return out


def table_margin(top, bottom, rows, borders, font_lang=("tnr", 12, "la")):
    """A table whose cell top and bottom margins differ (twips): tblCellMar is written per side."""
    font, size, lang = font_lang
    pr_margin = (f'<w:tblCellMar><w:top w:w="{top}" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
                 f'<w:bottom w:w="{bottom}" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>')
    grid = '<w:gridCol w:w="9000"/>'
    body = ""
    for trpr, cells in rows:
        tcs = "".join(f'<w:tc><w:tcPr><w:tcW w:w="9000" w:type="dxa"/></w:tcPr>{"".join(p)}</w:tc>' for p in cells)
        body += f"<w:tr>{trpr}{tcs}</w:tr>"
    pr = (f'<w:tblPr><w:tblW w:w="9000" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>{borders}'
          f'<w:tblLayout w:type="fixed"/>{pr_margin}</w:tblPr>')
    return f"<w:tbl>{pr}<w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"


def fam_trow2():
    """Top and bottom cell margins set separately, against exact and atLeast row heights, one and two lines of text."""
    out = []
    for top, bottom in [(0, 0), (100, 0), (0, 100), (100, 100)]:
        for tr in ["auto", "atleast600", "exact600"]:
            for lines in (1, 2):
                for mode in ("none", "all4"):
                    trpr = {"auto": "", "atleast600": '<w:trPr><w:trHeight w:val="600" w:hRule="atLeast"/></w:trPr>',
                            "exact600": '<w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr>'}[tr]
                    rows = []
                    for r in range(1, 9):
                        cell = [para([f"R{r:02d}C1 {SAMPLE['la']}"], "tnr", 12) for _ in range(1)]
                        if lines == 2:
                            cell.append(para([f"R{r:02d}C1b {SAMPLE['la']}"], "tnr", 12))
                        rows.append((trpr, [cell]))
                    body = para(["B001 before the table"], "tnr", 12, after=160)
                    body += table_margin(top, bottom, rows, border_xml(mode))
                    body += para(["AFTER line"], "tnr", 12)
                    cid = f"trow2/top{top}/bot{bottom}/{tr}/n{lines}/{mode}"
                    out.append(case(cid, "TROW2", {"top": top, "bottom": bottom, "row_rule": tr, "lines": lines,
                                                   "border": mode}, body, "tnr", 12))
    return out


def fam_hblk():
    """A repeated header row above a cantSplit body row: header lines, body lines, and the paragraphs before (break position)."""
    out = []
    for header in (1, 10, 25):
        for cant in (True, False):
            for lines2 in (3, 20, 38, 52):
                for before in (0, 10, 20, 26, 30, 34):
                    body = "".join(para([f"P{k:03d} {SAMPLE['la']}"], "tnr", 12) for k in range(1, before + 1))
                    rows = [('<w:trPr><w:tblHeader/></w:trPr>',
                             [[para([f"H01L{k:03d} header {SAMPLE['la']}"], "tnr", 12) for k in range(1, header + 1)]]),
                            ("<w:trPr><w:cantSplit/></w:trPr>" if cant else "",
                             [[para([f"R02L{k:03d} body {SAMPLE['la']}"], "tnr", 12) for k in range(1, lines2 + 1)]]),
                            ("", [[para(["R03C1 after"], "tnr", 12)]])]
                    body += table(rows, [9000], border_xml("all4"), 0)
                    body += para(["AFTER line"], "tnr", 12)
                    cid = f"hblk/h{header:02d}/{'cant' if cant else 'split'}/L{lines2:02d}/P{before:02d}"
                    out.append(case(cid, "HBLK", {"header": header, "cant": cant, "lines2": lines2, "before": before},
                                    body, "tnr", 12))
    return out


def fam_note2():
    """Continuation with body text on the continuing page: the note area on page 2 sits under body lines that end at a
    measurable baseline, so the gap between the last body line and the first continued note line can be read."""
    out = []
    for note_lines in (60, 80):
        for body_lines in (70, 80, 90, 100, 110):
            body = "".join(para([f"P{k:03d} {SAMPLE['la']}"], "tnr", 12) for k in range(1, body_lines + 1))
            # The reference sits in the first body paragraph, so the note starts on page 1.
            first = body[: body.index("</w:p>") + len("</w:p>")]
            rest = body[len(first):]
            ref = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
            first = first.replace("</w:p>", ref + "</w:p>")
            notes = []
            paras = []
            for k in range(1, note_lines + 1):
                items = ([("raw", '<w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="20"/><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>')] if k == 1 else [])
                items.append(f"N{k:03d} note {SAMPLE['la']}")
                paras.append(para(items, "tnr", 10))
            notes.append((1, paras))
            cid = f"note2/n{note_lines:02d}/b{body_lines:03d}"
            out.append(case(cid, "NOTE2", {"note_lines": note_lines, "body_lines": body_lines}, first + rest, "tnr", 12, 15, notes=notes))
    return out


def all_cases():
    return fam_line() + fam_pos() + fam_trow() + fam_split() + fam_note() + fam_trow2() + fam_hblk() + fam_note2()


# ---------------------------------------------------------------- Word measurement
def dpi_info():
    user32 = ctypes.windll.user32
    gdi32 = ctypes.windll.gdi32
    hdc = user32.GetDC(0)
    logpix = gdi32.GetDeviceCaps(hdc, 88)
    user32.ReleaseDC(0, hdc)
    return {"logpixelsy": logpix, "get_dpi_for_system": user32.GetDpiForSystem()}


def read_pdf_lines(pdf):
    import pymupdf
    out = []
    with pymupdf.open(pdf) as d:
        pages = d.page_count
        for pno, page in enumerate(d, start=1):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    spans = line.get("spans", [])
                    if not spans:
                        continue
                    text = "".join(s["text"] for s in spans)
                    m = TOKEN.search(text)
                    if not m:
                        continue
                    first = spans[0]
                    out.append([m.group(1), pno, round(first["origin"][1], 4), round(first["origin"][0], 4),
                                first["font"], round(first["size"], 3)])
    return pages, out


def measure(directory, out):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases()
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    lines_out = [{"meta": {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases)}}]
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx(path, c)
            pdf = path[:-5] + ".pdf"
            doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                      Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                doc.Close(SaveChanges=0)
            pages, marks = read_pdf_lines(pdf)
            lines_out.append({"id": c["id"], "family": c["family"], "params": c["params"], "pages": pages, "lines": marks})
            print(c["id"], pages, len(marks), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8") as f:
        for r in lines_out:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def build(directory):
    os.makedirs(directory, exist_ok=True)
    manifest = []
    for c in all_cases():
        write_docx(os.path.join(directory, c["id"].replace("/", "_") + ".docx"), c)
        manifest.append({"id": c["id"], "family": c["family"], "params": c["params"]})
    with open(os.path.join(directory, "manifest.json"), "w", encoding="utf-8") as f:
        json.dump(manifest, f, ensure_ascii=False, indent=1)
    print(len(manifest), "cases in", directory)


# ---------------------------------------------------------------- analysis
def load(path):
    rows = [json.loads(line) for line in open(path, encoding="utf-8")]
    return rows[0]["meta"], rows[1:]


def first(lines, token, page=None):
    for tok, pg, base, x, font, size in lines:
        if tok == token and (page is None or pg == page):
            return pg, base
    return None, None


def analyze(path):
    meta, rows = load(path)
    print("meta", meta)
    print("\n== LINE: baseline offset b0 = first baseline - 72; pitch = median of consecutive same-page differences")
    print("font size label compat | pages b0 pitch | implied descent = pitch - b0 (pt)")
    for r in rows:
        if r["family"] != "LINE":
            continue
        p = r["params"]
        pos = [(pg, base) for tok, pg, base, *_ in r["lines"] if re.fullmatch(r"L\d{3}", tok)]
        pg1, b1 = first(r["lines"], "L001", 1)
        diffs = [b - a for (pa, a), (pb, b) in zip(pos, pos[1:]) if pa == pb]
        pitch = statistics.median(diffs) if diffs else float("nan")
        b0 = b1 - 72 if b1 is not None else float("nan")
        print(f"{p['font']:4s} {p['size']:3d} {p['label']:11s} c{p['compat']} | {r['pages']:2d} {b0:7.3f} {pitch:7.3f} | {pitch - b0:7.3f}")
    print("\n== POS: pitch before the odd line (L020-L019), into it (L021-L020), after it (L022-L021)")
    for r in rows:
        if r["family"] != "POS":
            continue
        g = {tok: base for tok, pg, base, *_ in r["lines"] if re.fullmatch(r"L\d{3}", tok)}
        pg = {tok: p for tok, p, *_ in r["lines"] if re.fullmatch(r"L\d{3}", tok)}
        if not all(k in g for k in ("L019", "L020", "L021", "L022")):
            print(r["id"], "missing lines", r["pages"]); continue
        print(f"{r['id']:28s} pages {r['pages']:2d} before {g['L020']-g['L019']:7.3f} into {g['L021']-g['L020']:7.3f} after {g['L022']-g['L021']:7.3f} pagesL21 {pg['L021']}")
    print("\n== TROW: row pitch (median), lead = R01C1 - B001, tail = AFTER - R20C1")
    for r in rows:
        if r["family"] != "TROW":
            continue
        g = {tok: base for tok, pg, base, *_ in r["lines"]}
        rr = [g[f"R{k:02d}C1"] for k in range(1, 21) if f"R{k:02d}C1" in g]
        pitch = statistics.median([b - a for a, b in zip(rr, rr[1:])]) if len(rr) > 1 else float("nan")
        lead = g.get("R01C1", float("nan")) - g.get("B001", float("nan"))
        tail = g.get("AFTER", float("nan")) - g.get("R20C1", float("nan"))
        print(f"{r['id']:42s} pages {r['pages']} pitch {pitch:7.3f} lead {lead:7.3f} tail {tail:7.3f} R01C1 {g.get('R01C1', float('nan')):8.3f}")
    print("\n== SPLIT: pages and first baseline of each marker occurrence (H01L001, R02L001, R03C1, R04C1, R05C1, AFTER)")
    for r in rows:
        if r["family"] != "SPLIT":
            continue
        occ = {}
        for tok, pg, base, *_ in r["lines"]:
            if tok in ("H01L001", "R02L001", "R03C1", "R04C1", "R05C1", "AFTER", "P010", "R02L060", "R02L038") or tok.startswith("R02L0"):
                occ.setdefault(tok, []).append((pg, round(base, 2)))
        short = {k: v[:3] for k, v in occ.items()}
        print(f"{r['id']:48s} pages {r['pages']} {short}")
    print("\n== NOTE: top-most footnote line on each page (sorted by baseline), last footnote line, REF line")
    for r in rows:
        if r["family"] != "NOTE":
            continue
        notes = sorted((pg, base, tok) for tok, pg, base, *_ in r["lines"] if tok.startswith("N"))
        tops = {}
        for pg, base, tok in notes:
            tops.setdefault(pg, (tok, round(base, 2)))
        last = notes[-1] if notes else None
        ref = [(pg, round(base, 2)) for tok, pg, base, *_ in r["lines"] if tok == "REF"]
        print(f"{r['id']:28s} pages {r['pages']} top {tops} last {last[2]}@{last[0]}:{last[1]:.2f} REF {ref}")


# ---------------------------------------------------------------- fit: candidate rules against the measured values
# Metrics in em (units / 2048): hhea line (ascender + descender + lineGap) and the OS/2 winDescent used as the
# descent below the baseline. Malgun Gothic's descent is measured (its winDescent is not in the test set).
LINE_EM = {"tnr": 2355 / 2048, "cal": 2500 / 2048, "mal": 3542 / 2048}
WIN_DESCENT_EM = {"tnr": 443 / 2048, "cal": 550 / 2048, "mal": 0.4318}


def line_model(font, size, rule, line):
    """Predicted (pitch, baseline offset) in pt of one line of text, under the rules in word-layout-model.md."""
    h = LINE_EM[font] * size
    natural_base = h - WIN_DESCENT_EM[font] * size
    if rule == "auto":
        return h * line / 240, natural_base
    target = line / 20
    if rule == "exact":
        return target, 0.8 * target
    pitch = max(target, h)  # atLeast
    return pitch, natural_base + (pitch - h)


def residuals(rows, family, fn):
    out = []
    for r in rows:
        if r["family"] != family:
            continue
        val = fn(r)
        if val is not None:
            out.append(val)
    return out


def stat(name, values):
    if not values:
        print(f"{name}: no data")
        return
    worst = max(values, key=abs)
    print(f"{name}: n={len(values)} mean={statistics.mean(values):+.3f} sd={statistics.pstdev(values):.3f} max|r|={abs(worst):.3f}")


def fit(path):
    meta, rows = load(path)
    print("== LINE: pitch and baseline offset against line_model (residual = measured - predicted, pt)")
    pitch_res, base_res = {}, {}
    for r in rows:
        if r["family"] != "LINE" or r["params"]["compat"] != 15:
            continue
        p = r["params"]
        pos = {}
        for tok, pg, base, *_ in r["lines"]:
            if re.fullmatch(r"L\d{3}", tok):
                pos.setdefault(pg, []).append(base)
        pages = [v for v in pos.values() if len(v) > 2]
        if not pages:
            continue
        v = pages[0]
        measured_pitch = (v[-1] - v[0]) / (len(v) - 1)
        first = min(pos[1]) if 1 in pos else None
        pred_pitch, pred_base = line_model(p["font"], p["size"], p["rule"], p["line"])
        key = (p["font"], p["size"], p["label"])
        pitch_res.setdefault(key, []).append(measured_pitch - pred_pitch)
        if first is not None:
            base_res.setdefault(key, []).append((first - 72) - pred_base)
    for key in pitch_res:
        print(f"  {key[0]:4s} {key[1]:3d} {key[2]:11s} pitch res {pitch_res[key][0]:+.3f}  b0 res {base_res.get(key, [float('nan')])[0]:+.3f}")
    allp = [x for v in pitch_res.values() for x in v]
    allb = [x for v in base_res.values() for x in v]
    stat("LINE pitch (all 40 configs)", allp)
    stat("LINE baseline offset (all 40 configs)", allb)

    print("== TROW2: row pitch against row_model (per-row height, 1..2 lines, border sz4 on all sides or none)")
    res = []
    for r in rows:
        if r["family"] != "TROW2":
            continue
        p = r["params"]
        g = {}
        for tok, pg, base, *_ in r["lines"]:
            g.setdefault(tok, []).append((pg, base))
        rr = [g[f"R{k:02d}C1"][0][1] for k in range(1, 9) if f"R{k:02d}C1" in g]
        if len(rr) < 3:
            continue
        measured = (rr[-1] - rr[0]) / (len(rr) - 1)
        h = LINE_EM["tnr"] * 12
        content = h * p["lines"]
        top, bottom = p["top"] / 20, p["bottom"] / 20
        bw = 0.5 if p["border"] == "all4" else 0.0
        if p["row_rule"] == "auto":
            pred = content + top + bottom + bw
        elif p["row_rule"] == "atleast600":
            pred = top + bottom + max(30.0, content) + bw
        else:
            pred = 30.0 + bottom
        res.append((p["row_rule"], p["lines"], p["border"], round(measured - pred, 3)))
    worst = max(res, key=lambda x: abs(x[3]))
    print(f"  n={len(res)} max|r|={abs(worst[3]):.3f} at {worst}")
    for rule in ("auto", "atleast600", "exact600"):
        vals = [x[3] for x in res if x[0] == rule]
        stat(f"  TROW2 {rule}", vals)

    print("== TROW: row pitch, lead (table top border + B paragraph) and tail (bottom border) against the row model")
    trow_res = {"pitch": [], "lead": [], "tail": []}
    for r in rows:
        if r["family"] != "TROW":
            continue
        p = r["params"]
        g = {}
        for tok, pg, base, *_ in r["lines"]:
            g.setdefault(tok, []).append((pg, base))
        if r["pages"] != 1 or "R20C1" not in g:
            continue  # pitch and tail need the whole table on one page
        rr = [g[f"R{k:02d}C1"][0][1] for k in range(1, 21)]
        h = LINE_EM[p["font"]] * p["size"]
        isz = {"none": 0, "tb4": 0, "ih4": 4, "all2": 2, "all4": 4, "all8": 8}[p["border"]]
        bw_in = isz / 8  # insideH width in pt
        bw_out = {"none": 0, "tb4": 4, "ih4": 0, "all2": 2, "all4": 4, "all8": 8}[p["border"]] / 8
        top, bottom = p["mar_twip"] / 20, p["mar_twip"] / 20
        if p["mixed"]:
            continue
        if p["row_rule"] == "auto":
            pred_pitch = h + top + bottom + bw_in
        elif p["row_rule"] == "atleast600":
            pred_pitch = top + bottom + max(30.0, h) + bw_in
        else:
            pred_pitch = 30.0 + bottom
        trow_res["pitch"].append(((rr[-1] - rr[0]) / 19 - pred_pitch, p["border"], p["row_rule"]))
        lead = g["R01C1"][0][1] - g["B001"][0][1]
        pred_lead = (h + 8.0) + top + bw_out  # B001 line, its 8 pt after, the cell top margin and the outer top border
        trow_res["lead"].append((lead - pred_lead, p["border"], p["row_rule"]))
        tail = g["AFTER"][0][1] - g["R20C1"][0][1]
        core = {"auto": h, "atleast600": max(30.0, h), "exact600": 30.0}[p["row_rule"]]
        # The last row has no inside border below it. An exact row keeps its inside border inside the exact height, so the
        # inside border is taken back from its bottom (measured: ih4 29.52, tb4 30.48, all4 30.00).
        pred_tail = core + bottom + bw_out - (bw_in if p["row_rule"] == "exact600" else 0.0)
        trow_res["tail"].append((tail - pred_tail, p["border"], p["row_rule"]))
    for key in ("pitch", "lead", "tail"):
        vals = [v[0] for v in trow_res[key]]
        if vals:
            worst = max(trow_res[key], key=lambda v: abs(v[0]))
            print(f"  TROW {key}: n={len(vals)} mean={statistics.mean(vals):+.3f} sd={statistics.pstdev(vals):.3f} max|r|={abs(worst[0]):.3f} at {worst[1]}/{worst[2]}")
    print("== POS: line that holds a raised or lowered run grows by the run's offset (residual, pt)")
    for r in rows:
        if r["family"] != "POS" or r["params"]["variant"] not in ("pos_up", "pos_down"):
            continue
        g = {tok: base for tok, pg, base, *_ in r["lines"] if re.fullmatch(r"L\d{3}", tok)}
        p = r["params"]
        pitch, base0 = line_model(p["font"], p["size"], "auto", 240)
        into = g["L021"] - g["L020"]
        after = g["L022"] - g["L021"]
        raise_pt = 6.0
        if p["variant"] == "pos_up":
            print(f"  {r['id']:24s} into res {into - (pitch + raise_pt):+.3f}   after res {after - pitch:+.3f}")
        else:
            print(f"  {r['id']:24s} into res {into - pitch:+.3f}   after res {after - (pitch + raise_pt):+.3f}")

# ---------------------------------------------------------------- second matrix (2026-12-15): HDR, BRD, EXACT, SEP, MAL, LINE259
# Unknowns closed here (docs/office/word-layout-model.md 6): U1 (malgun baseline), U3 (exact row overflow), U4 (footnote
# continuation separator), U5 (split piece bottom and borders), U6 (header block threshold), U8 (line 259 pitch).
# Records go to docs/office/word-layout-model-2.jsonl. Each record also keeps the PDF drawings (rectangles and lines, pt),
# so a border or shading position is read from the PDF rather than inferred.
PAGES = {"A4": (11906, 16838), "Letter": (12240, 15840)}


def sect2(page, margin_twip):
    w, h = PAGES[page]
    return (f'<w:sectPr><w:pgSz w:w="{w}" w:h="{h}"/><w:pgMar w:top="{margin_twip}" w:right="1440" '
            f'w:bottom="{margin_twip}" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>')


def body_pt(page, margin_twip):
    return (PAGES[page][1] - 2 * margin_twip) / 20.0


def exact_para(text, pt, font="tnr", size=12):
    """One paragraph whose line is exactly `pt` points (twips = 20 pt)."""
    runs = run(("t", text), font, size) if text else ""
    return (f'<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{int(round(pt * 20))}" w:lineRule="exact"/>'
            f'</w:pPr>{runs}</w:p>')


def bdr2(sz):
    if not sz:
        return ('<w:tblBorders>' + "".join(f'<w:{n} w:val="nil"/>' for n in
                ["top", "left", "bottom", "right", "insideH", "insideV"]) + '</w:tblBorders>')
    return ('<w:tblBorders>' + "".join(f'<w:{n} w:val="single" w:sz="{sz}" w:space="0" w:color="auto"/>' for n in
            ["top", "left", "bottom", "right", "insideH", "insideV"]) + '</w:tblBorders>')


def table2(rows, borders_sz, mar_tb_twip, width=9000):
    """rows: list of (trPr xml, [paragraph xml...], shade hex or None). One column, cell top/bottom margin mar_tb_twip."""
    pr = (f'<w:tblPr><w:tblW w:w="{width}" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>{bdr2(borders_sz)}'
          '<w:tblLayout w:type="fixed"/>'
          f'<w:tblCellMar><w:top w:w="{mar_tb_twip}" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
          f'<w:bottom w:w="{mar_tb_twip}" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr>')
    body = ""
    for trpr, paras, shade in rows:
        shd = f'<w:shd w:val="clear" w:color="auto" w:fill="{shade}"/>' if shade else ""
        body += (f'<w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{shd}</w:tcPr>'
                 + "".join(paras) + '</w:tc></w:tr>')
    return f'<w:tbl>{pr}<w:tblGrid><w:gridCol w:w="{width}"/></w:tblGrid>{body}</w:tbl>'


def footnotes_sep_xml(sep):
    """sep: "default" (the writer's separators), "absent" (no separator footnotes), or (font, size, after twips)."""
    if sep == "absent":
        return ""
    if sep == "default":
        return ('<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
                '<w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p>'
                '<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>')
    font, size, after = sep
    mark = (f'<w:pPr><w:spacing w:before="0" w:after="{after}" w:line="240" w:lineRule="auto"/>'
            f'<w:rPr>{fonts_xml(font)}<w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/></w:rPr></w:pPr>')
    return ('<w:footnote w:type="separator" w:id="-1"><w:p>' + mark + '<w:r><w:separator/></w:r></w:p></w:footnote>'
            '<w:footnote w:type="continuationSeparator" w:id="0"><w:p>' + mark
            + '<w:r><w:continuationSeparator/></w:r></w:p></w:footnote>')


def case2(cid, family, params, body, font="tnr", size=12, compat=15, notes=None, sect=None, sep="default", pixel=False):
    return {"id": cid, "family": family, "params": params, "body": body, "font": font, "size": size, "compat": compat,
            "notes": notes, "picture": False, "sect": sect, "sep": sep, "pixel": pixel}


def fam_hdr2():
    """U6. A repeated header row (exact 60 pt line) above a cantSplit body row (exact B pt line). H + B = S sweeps the page
    body height (1 pt steps around it). d = 0: table at the top of the page; d = 120: 120 pt of filler above the table."""
    out = []
    for page in ("A4", "Letter"):
        for margin in (1440, 720):
            body_h = body_pt(page, margin)
            for d in (0, 120):
                for S in range(round(body_h) - 8, round(body_h) + 9):
                    H = 60
                    B = S - H
                    before = [exact_para("filler", d)] if d else []
                    rows = [('<w:trPr><w:tblHeader/></w:trPr>', [exact_para("H01L001 header", H)], None),
                            ('<w:trPr><w:cantSplit/></w:trPr>', [exact_para("R02L001 body", B)], None),
                            ("", [para(["R03C1 after"], "tnr", 12)], None)]
                    body = "".join(before) + table2(rows, None, 0) + para(["AFTER line"], "tnr", 12)
                    mtag = "1in" if margin == 1440 else "05in"
                    cid = f"hdr/{page}{mtag}/d{d:03d}/S{S:03d}"
                    out.append(case2(cid, "HDR", {"page": page, "margin_twip": margin, "body_h": body_h, "d": d, "S": S,
                                                  "H": H, "B": B}, body, sect=sect2(page, margin)))
    return out


def fam_brd2():
    """U5 and U2. One cell with 60 one-line paragraphs (rows may split), border width none / sz4 / sz12, cell top and bottom
    margin 0 / 5 pt, and a filler d pt above the table (moves the break). The piece bottom and page-2 top come from the drawings."""
    out = []
    for mode in (None, 4, 12):
        for mar in (0, 100):
            for d in (0, 2, 4, 6, 8, 10, 12):
                before = [exact_para("filler", d)] if d else []
                paras = [para([f"R02L{k:03d} body {SAMPLE['la']}"], "tnr", 12) for k in range(1, 61)]
                body = "".join(before) + table2([("", paras, None)], mode, mar) + para(["AFTER line"], "tnr", 12)
                cid = f"brd/b{mode or 0}/m{mar}/d{d:02d}"
                out.append(case2(cid, "BRD", {"border_sz": mode or 0, "mar_twip": mar, "d": d}, body))
    return out


def fam_exact2():
    """U3. Row 1: trHeight exact 30 pt, shaded, with k one-line paragraphs (13.8 pt each). Row 2: exact 30 pt, empty.
    Overflow (text below the shaded bottom edge) is read as dark pixels in the empty row 2 band."""
    out = []
    for k in (1, 2, 3):
        for mode in (None, 4):
            rows = [('<w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr>',
                     [para([f"E01L{j:03d} exact row"], "tnr", 12) for j in range(1, k + 1)], "E0E0E0"),
                    ('<w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr>', ["<w:p/>"], None),
                    ("", [para(["R03C1 after"], "tnr", 12)], None)]
            body = table2(rows, mode, 0) + para(["AFTER line"], "tnr", 12)
            cid = f"exact/k{k}/b{mode or 0}"
            out.append(case2(cid, "EXACT", {"lines": k, "border_sz": mode or 0, "V": 30}, body, pixel=True))
    return out


SEP_VARIANTS = ["absent", "default", ("tnr", 12, 0), ("tnr", 10, 0), ("tnr", 12, 120), ("tnr", 10, 120),
                ("cal", 11, 0), ("cal", 11, 120), ("mal", 12, 0), ("mal", 12, 120)]


def sep_name(v):
    return v if isinstance(v, str) else f"{v[0]}{v[1]}a{v[2]}"


def fam_sep2():
    """U4. A 60-line note (10 pt TNR) that continues on page 2 under 100 body lines. The continuation separator's
    paragraph mark font and space after vary (SEP_VARIANTS). Measured: continuation rule y and the first continued line."""
    out = []
    for v in SEP_VARIANTS:
        body = "".join(para([f"P{k:03d} {SAMPLE['la']}"], "tnr", 12) for k in range(1, 101))
        first = body[: body.index("</w:p>") + len("</w:p>")]
        rest = body[len(first):]
        ref = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
        first = first.replace("</w:p>", ref + "</w:p>")
        paras = []
        for k in range(1, 61):
            items = ([("raw", '<w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="20"/><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>')] if k == 1 else [])
            items.append(f"N{k:03d} note {SAMPLE['la']}")
            paras.append(para(items, "tnr", 10))
        out.append(case2(f"sep/{sep_name(v)}", "SEP", {"sep": sep_name(v), "variant": v}, first + rest, "tnr", 12, 15,
                         notes=[(1, paras)], sep=v if isinstance(v, str) else v))
    return out


def fam_brd3():
    """U2 (fit with the bottom border). The first piece's last line bottom + cell margin is swept in 0.5 pt steps
    through the page bottom (770 pt): a border of 0.48 or 1.44 pt either fits or pushes the last line out."""
    out = []
    for mode in (4, 12):
        for k in range(0, 29):
            d = k * 0.5
            before = [exact_para("filler", d)] if d else []
            paras = [para([f"R02L{j:03d} body {SAMPLE['la']}"], "tnr", 12) for j in range(1, 61)]
            body = "".join(before) + table2([("", paras, None)], mode, 0) + para(["AFTER line"], "tnr", 12)
            out.append(case2(f"brd2/b{mode}/d{d:04.1f}", "BRD2", {"border_sz": mode, "mar_twip": 0, "d": d}, body))
    return out


def fam_exact3():
    """U3, boundary. A row of V = 26 pt with two lines (line 2 baseline 24.98 inside, bottom 27.6 outside) and V = 40 pt
    with three lines (line 3 baseline 38.8 inside, bottom 41.4 outside): separates a baseline rule from a bottom rule."""
    out = []
    for V, k in ((26, 2), (40, 3)):
        rows = [(f'<w:trPr><w:trHeight w:val="{V * 20}" w:hRule="exact"/></w:trPr>',
                 [para([f"E01L{j:03d} exact row"], "tnr", 12) for j in range(1, k + 1)], "E0E0E0"),
                ('<w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr>', ["<w:p/>"], None),
                ("", [para(["R03C1 after"], "tnr", 12)], None)]
        body = table2(rows, None, 0) + para(["AFTER line"], "tnr", 12)
        out.append(case2(f"exact2/V{V}/k{k}", "EXACT2", {"lines": k, "border_sz": 0, "V": V}, body, pixel=True))
    return out


def fam_sep3():
    """U4, second part. The continued note text is 8 to 12 pt or another font; the separator is the writer default.
    The rule-to-first-line distance is compared across the note font (the note text sets the line's baseline)."""
    out = []
    for nf, ns in (("tnr", 8), ("tnr", 9), ("tnr", 12), ("cal", 10), ("mal", 10)):
        body = "".join(para([f"P{k:03d} {SAMPLE['la']}"], "tnr", 12) for k in range(1, 101))
        first = body[: body.index("</w:p>") + len("</w:p>")]
        rest = body[len(first):]
        ref = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
        first = first.replace("</w:p>", ref + "</w:p>")
        paras = []
        for k in range(1, 61):
            items = ([("raw", f'<w:r><w:rPr><w:rFonts w:ascii="{FONTS[nf]}" w:hAnsi="{FONTS[nf]}"/><w:sz w:val="{half(ns)}"/><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>')] if k == 1 else [])
            items.append(f"N{k:03d} note {SAMPLE['la']}")
            paras.append(para(items, nf, ns))
        out.append(case2(f"sep2/{nf}{ns}", "SEP2", {"note_font": nf, "note_size": ns, "sep": "default"}, first + rest,
                         "tnr", 12, 15, notes=[(1, paras)], sep="default"))
    return out


def fam_mal2():
    """U1 and U5 (Malgun baseline). Malgun Gothic 9 to 16 pt in 0.5 pt steps, single and 1.5 lines, Korean; 11 and 12 pt
    Latin as a check. Six lines each."""
    out = []
    sizes = [9 + 0.5 * i for i in range(15)]
    for size in sizes:
        for rule, line in (("auto", 240), ("auto", 360)):
            body = "".join(para([f"L{k:03d} {SAMPLE['ko']}"], "mal", size, line, rule) for k in range(1, 7))
            label = "single" if line == 240 else "m1.5"
            out.append(case2(f"mal/ko{size:04.1f}/{label}", "MAL", {"font": "mal", "size": size, "lang": "ko",
                                                              "line": line, "label": label}, body, "mal", size, 15))
    for size in (11, 12):
        for line, label in ((240, "single"), (360, "m1.5")):
            body = "".join(para([f"L{k:03d} {SAMPLE['la']}"], "mal", size, line, "auto") for k in range(1, 7))
            out.append(case2(f"mal/la{size}/{label}", "MAL", {"font": "mal", "size": size, "lang": "la", "line": line,
                                                             "label": label}, body, "mal", size, 15))
    return out


def fam_line259():
    """U8. Line pitch for w:line 250, 259, 264 (auto): 40 lines, four font and size pairs."""
    out = []
    for font, size, lang in [("tnr", 12, "la"), ("cal", 11, "la"), ("mal", 11, "la"), ("mal", 12, "ko")]:
        for line in (250, 259, 264):
            items = []
            for i in range(1, 41):
                if i > 1:
                    items.append("BR")
                items.append(f"L{i:03d} {SAMPLE[lang]}")
            out.append(case2(f"line259/{font}{size}/w{line}", "LINE259", {"font": font, "size": size, "lang": lang,
                                                                     "line": line}, para(items, font, size, line, "auto"),
                             font, size, 15))
    return out


def all_cases2():
    return fam_hdr2() + fam_brd2() + fam_exact2() + fam_sep2() + fam_sep3() + fam_mal2() + fam_line259() + fam_brd3() + fam_exact3()


def drawings_of(page):
    out = []
    for dr in page.get_drawings():
        r = dr["rect"]
        if r.width <= 0 and r.height <= 0:
            continue
        fill = dr.get("fill")
        out.append([round(r.x0, 3), round(r.y0, 3), round(r.x1, 3), round(r.y1, 3),
                    None if fill is None else [round(c, 3) for c in fill]])
    return out


def read_pdf2(pdf, pixel):
    import pymupdf
    pages, marks = read_pdf_lines(pdf)
    drawings, dark = [], None
    with pymupdf.open(pdf) as d:
        for pno, page in enumerate(d, start=1):
            drawings.append([pno, drawings_of(page)])
        if pixel:
            page = d[0]
            shades = [x for x in drawings[0][1] if x[4] and x[3] - x[1] > 20 and x[2] - x[0] > 100]
            if shades:
                x0, y0, x1, y1, _ = shades[0]
                band = pymupdf.Rect(x0 + 1, y1 + 0.5, x1 - 1, y1 + 29.0)
                pix = page.get_pixmap(clip=band, colorspace=pymupdf.csGRAY, dpi=300, alpha=False)
                dark = sum(1 for v in pix.samples if v < 110)
    return pages, marks, drawings, dark


def measure2(directory, out, only=None):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases2()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    lines_out = [{"meta": {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases),
                           "generator": "tests/word-oracle/layout_model_cases.py measure2", "file": os.path.basename(out)}}]
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx(path, c)
            pdf = path[:-5] + ".pdf"
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:  # Word refused the file: record it and go on
                lines_out.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                doc.Close(SaveChanges=0)
            pages, marks, drawings, dark = read_pdf2(pdf, c.get("pixel", False))
            lines_out.append({"id": c["id"], "family": c["family"], "params": c["params"], "pages": pages,
                              "lines": marks, "drawings": drawings, "dark": dark})
            print(c["id"], pages, len(marks), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        for r in lines_out:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")




def _tok_first(lines, tok):
    got = [(pg, base) for t, pg, base, *_ in lines if t == tok]
    return got[0] if got else (None, None)


def _hthin(drawings, page):
    """Horizontal thin rectangles or lines (height < 2 pt, width > 100 pt) on one page: (y0, y1, x0, x1)."""
    out = []
    for x0, y0, x1, y1, _fill in drawings.get(page, []):
        if (y1 - y0) < 2 and (x1 - x0) > 100:
            out.append((y0, y1, x0, x1))
    return sorted(out)


def analyze2(path):
    meta, rows = load(path)
    print("meta", meta)
    by = {}
    for r in rows:
        dr = {}
        for pg, drs in r["drawings"]:
            dr[pg] = drs
        r["_dr"] = dr
        by.setdefault(r["family"], []).append(r)

    print("\n== HDR (U6): class per case. together = header and first body row on the same page; alone = header left behind")
    groups = {}
    for r in by.get("HDR", []):
        p = r["params"]
        hp = sorted({tok_pg for tok_pg in [pg for t, pg, *_ in r["lines"] if t == "H01L001"]})
        rowpg = _tok_first(r["lines"], "R02L001")[0]
        hdrfirst = hp[0] if hp else None
        if hdrfirst is None or rowpg is None:
            cls = "missing"
        elif rowpg == hdrfirst:
            cls = "together"
        else:
            cls = "alone"
        key = (p["page"], p["margin_twip"], p["d"])
        groups.setdefault(key, []).append((p["S"], p["body_h"], cls, hp, rowpg))
    for key in sorted(groups):
        items = sorted(groups[key])
        body_h = items[0][1]
        s_alone = [s for s, _, c, *_ in items if c != "together"]
        s_tog = [s for s, _, c, *_ in items if c == "together"]
        print(f"  {key[0]:6s} margin {key[1]:4d} d {key[2]:3d} body {body_h:7.1f}: together S {min(s_tog) if s_tog else '-'}..{max(s_tog) if s_tog else '-'}"
              f" | other S {[s for s in s_alone]}")
        for s, bh, c, hp, rowpg in items:
            print(f"      S {s} (S-body {s - bh:+6.1f}) {c:9s} header pages {hp} row page {rowpg}")

    print("\n== BRD (U5, U2): split piece of a 60-line row. bottom = horizontal rules on page 1 below 700 pt; top = page 2 rules above 100 pt")
    for r in by.get("BRD", []) + by.get("BRD2", []):
        p = r["params"]
        pages = r["pages"]
        r2 = [int(t[4:7]) for t, pg, *_ in r["lines"] if t.startswith("R02L") and pg == 1]
        last1 = max(r2) if r2 else None
        _, base1 = None, None
        b1 = [base for t, pg, base, *_ in r["lines"] if t == f"R02L{last1:03d}"] if last1 else []
        pg2 = [(pg, base) for t, pg, base, *_ in r["lines"] if t.startswith("R02L") and pg == 2]
        first2 = min(pg2, key=lambda x: x[1]) if pg2 else (None, None)
        bot = [(y0, y1) for y0, y1, x0, x1 in _hthin(r["_dr"], 1) if y0 > 690]
        top2 = [(y0, y1) for y0, y1, *_ in _hthin(r["_dr"], 2) if y0 < 100]
        print(f"  {r['id']:22s} pages {pages} last1 R02L{last1:03d} base {b1[0] if b1 else None} bottom rules {bot}"
              f" | page2 first base {first2[1]} top rules {top2}")

    print("\n== EXACT (U3): shaded exact-30 row 1 with k lines. dark = dark pixels in the band under its bottom edge")
    for r in by.get("EXACT", []) + by.get("EXACT2", []):
        p = r["params"]
        sh = [x for x in r["_dr"][1] if x[4] and (x[3] - x[1]) > 20 and (x[2] - x[0]) > 100]
        h = (sh[0][3] - sh[0][1]) if sh else None
        top = sh[0][1] if sh else None
        r3 = _tok_first(r["lines"], "R03C1")[1]
        e = [round(b - top, 2) for t, pg, b, *_ in r["lines"] if t.startswith("E01L")] if top is not None else []
        print(f"  {r['id']:18s} shade height {h} line baselines from row top {e} dark {r['dark']} R03C1 base-top {None if top is None or r3 is None else round(r3 - top, 2)}")

    print("\n== SEP (U4): continuation rule y on page 2 and the first continued note line. S = first line - rule y")
    for r in by.get("SEP", []) + by.get("SEP2", []):
        rules2 = _hthin(r["_dr"], 2)
        rule_y = min((y0 for y0, y1, x0, x1 in rules2 if x1 - x0 < 400), default=None)
        nlines = sorted((base, t) for t, pg, base, *_ in r["lines"] if t.startswith("N") and pg == 2)
        first2 = nlines[0][0] if nlines else None
        rules1 = [y0 for y0, y1, x0, x1 in _hthin(r["_dr"], 1) if x1 - x0 < 400]
        print(f"  {r['params']['sep']:12s} page2 rule y {rule_y} first N line {nlines[0][1] if nlines else None} base {first2}"
              f" S {None if rule_y is None or first2 is None else round(first2 - rule_y, 3)} page1 rule {rules1[:2]}")

    print("\n== MAL (U1): Malgun baseline b = first baseline - 72, pitch = (last - first) / 5")
    for r in by.get("MAL", []):
        p = r["params"]
        base = [b for t, pg, b, *_ in r["lines"] if re.fullmatch(r"L\d{3}", t)]
        if len(base) < 2:
            print("  missing", r["id"]); continue
        b0 = base[0] - 72
        pitch = (base[-1] - base[0]) / (len(base) - 1)
        print(f"  {p['lang']:2s} {p['size']:5.1f} {p['label']:7s} b {b0:7.3f} pitch {pitch:7.3f} b/size {b0 / p['size']:.4f} pitch/size {pitch / p['size']:.4f}")

    print("\n== LINE259 (U8): pitch against em x size x line/240")
    for r in by.get("LINE259", []):
        p = r["params"]
        base = [b for t, pg, b, *_ in r["lines"] if re.fullmatch(r"L\d{3}", t) and pg == 1]
        if len(base) < 3:
            print("  missing", r["id"]); continue
        pitch = (base[-1] - base[0]) / (len(base) - 1)
        pred = LINE_EM[p["font"]] * p["size"] * p["line"] / 240
        print(f"  {r['id']:24s} pitch {pitch:8.4f} predicted {pred:8.4f} residual {pitch - pred:+.4f}")


# ---------------------------------------------------------------- third matrix (2026-12-16): table rows after step 5
# Open questions after step 5 (docs/office/word-layout-model.md 4.2, bugs record 198): border width per w:sz beyond sz4/sz8,
# each horizontal edge on its own (top, insideH, bottom) in auto, atLeast and exact rows, border style and colour, cell borders
# (w:tcBorders) against the table's, row exceptions (w:tblPrEx), row height and cantSplit from a table style, exact rows at a
# page boundary, cell margins that differ inside one row, vAlign in exact rows, and the exact-row clip rule for other fonts.
# Records go to docs/office/word-layout-model-3.jsonl with the PDF text spans, drawings, clip rectangles and, for the pixel
# families, the rows of dark ink around the shaded row.
EDGE_ORDER = ["top", "left", "bottom", "right", "insideH", "insideV"]
ROW_TR = {"auto": None, "atleast600": ("atLeast", 600), "exact600": ("exact", 600)}
INK_TEXT = "gypsy jpq"


def bedge(name, spec):
    """One border edge: None is nil, an int is a single auto line of that w:sz, a tuple is (val, sz, color)."""
    if spec is None:
        return f'<w:{name} w:val="nil"/>'
    if isinstance(spec, int):
        spec = ("single", spec, "auto")
    val, sz, color = spec
    return f'<w:{name} w:val="{val}" w:sz="{sz}" w:space="0" w:color="{color}"/>'


def borders3(tag, edges):
    """`edges` maps edge names to specs; only the edges it names are written (a cell's other edges come from the table)."""
    return f"<w:{tag}>" + "".join(bedge(n, edges[n]) for n in EDGE_ORDER if n in edges) + f"</w:{tag}>"


def hedges(top, inside_h, bottom, vertical=None):
    """Table border edges with the three horizontal edges given and the vertical ones `vertical` (nil by default)."""
    return {"top": top, "left": vertical, "bottom": bottom, "right": vertical, "insideH": inside_h, "insideV": vertical}


def trpr3(rule=None, cant=False, header=False):
    """rule: None, a ROW_TR key, or (hRule, twips)."""
    if isinstance(rule, str):
        rule = ROW_TR[rule]
    inner = ("<w:cantSplit/>" if cant else "") + (f'<w:trHeight w:val="{rule[1]}" w:hRule="{rule[0]}"/>' if rule else "")
    inner += "<w:tblHeader/>" if header else ""
    return f"<w:trPr>{inner}</w:trPr>" if inner else ""


def tc3(width, cell):
    pr = f'<w:tcW w:w="{width}" w:type="dxa"/>'
    if cell.get("borders"):
        pr += borders3("tcBorders", cell["borders"])
    if cell.get("shade"):
        pr += f'<w:shd w:val="clear" w:color="auto" w:fill="{cell["shade"]}"/>'
    if cell.get("mar"):
        t, b = cell["mar"]
        pr += f'<w:tcMar><w:top w:w="{t}" w:type="dxa"/><w:bottom w:w="{b}" w:type="dxa"/></w:tcMar>'
    if cell.get("valign"):
        pr += f'<w:vAlign w:val="{cell["valign"]}"/>'
    return f'<w:tc><w:tcPr>{pr}</w:tcPr>{"".join(cell["paras"]) or "<w:p/>"}</w:tc>'


def table3(rows, widths, edges, mar=(0, 0), style=None, look=""):
    """rows: list of {"trpr", "prex" (tblPrEx edges or None), "cells": [cell dicts]}. `edges` None writes no tblBorders."""
    top, bottom = mar
    pr = ("<w:tblPr>" + (f'<w:tblStyle w:val="{style}"/>' if style else "")
          + f'<w:tblW w:w="{sum(widths)}" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>'
          + (borders3("tblBorders", edges) if edges is not None else "") + '<w:tblLayout w:type="fixed"/>'
          + f'<w:tblCellMar><w:top w:w="{top}" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
          f'<w:bottom w:w="{bottom}" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>' + look + "</w:tblPr>")
    grid = "".join(f'<w:gridCol w:w="{w}"/>' for w in widths)
    body = ""
    for row in rows:
        prex = f'<w:tblPrEx>{borders3("tblBorders", row["prex"])}</w:tblPrEx>' if row.get("prex") else ""
        body += "<w:tr>" + prex + row.get("trpr", "") + "".join(tc3(w, c) for w, c in zip(widths, row["cells"])) + "</w:tr>"
    return f"<w:tbl>{pr}<w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"


def case3(cid, family, params, body, font="tnr", size=12, sect=None, pixel=False, styles_extra=""):
    c = case2(cid, family, params, body, font, size, sect=sect, pixel=pixel)
    c["styles_extra"] = styles_extra
    return c


def rows_table(n, trpr, cols=1, text=None):
    """n rows of one-line cells R01C1 ... (and R01C2 ... for two columns)."""
    out = []
    for r in range(1, n + 1):
        cells = [{"paras": [para([f"R{r:02d}C{c} {text or SAMPLE['la']}"], "tnr", 12)]} for c in range(1, cols + 1)]
        out.append({"trpr": trpr, "cells": cells})
    return out


def framed(table_xml, font="tnr", size=12):
    """B001 (8 pt after) above the table and AFTER below it, as in TROW."""
    return para(["B001 before the table"], font, size, after=160) + table_xml + para(["AFTER line"], font, size)


def fam_bw3():
    """BW: border width per w:sz. All three horizontal edges sz, six auto rows, cell margins 0."""
    out = []
    for sz in (2, 3, 4, 6, 8, 12, 16, 18, 20, 24, 36, 48, 96):
        t = table3(rows_table(6, ""), [9000], hedges(sz, sz, sz))
        out.append(case3(f"bw/sz{sz:02d}", "BW", {"sz": sz}, framed(t)))
    return out


EDGE_VALUES = [None, 2, 4, 8, 12, 24]


def edge_combos():
    """12 (top, insideH, bottom) triples: each edge takes every value twice and the pairs differ (a fractional design)."""
    v = EDGE_VALUES
    out = []
    for i in range(6):
        out.append((v[i], v[(i + 2) % 6], v[(i + 4) % 6]))
        out.append((v[i], v[(i + 3) % 6], v[(i + 1) % 6]))
    return out


def fam_edge3():
    """EDGE: top, insideH and bottom set independently (12 triples) x row rule auto / atLeast 30 / exact 30 x cell margins
    0/0 and 5/5 pt. Six rows of one line."""
    out = []
    for top, ins, bot in edge_combos():
        for tr in ("auto", "atleast600", "exact600"):
            for mar in (0, 100):
                t = table3(rows_table(6, trpr3(tr)), [9000], hedges(top, ins, bot), (mar, mar))
                cid = f"edge/t{top or 0:02d}i{ins or 0:02d}b{bot or 0:02d}/{tr}/m{mar}"
                out.append(case3(cid, "EDGE", {"top": top or 0, "inside_h": ins or 0, "bottom": bot or 0, "row_rule": tr,
                                               "mar_twip": mar}, framed(t)))
    return out


BORDER_VALS = ["single", "double", "thick", "dotted", "dashed", "thinThickSmallGap"]


def fam_style3():
    """STYLE: border w:val x sz 4/12 x auto and exact rows (auto colour), and colour FF0000 at sz 12 in auto rows."""
    out = []
    for val in BORDER_VALS:
        for sz in (4, 12):
            for tr in ("auto", "exact600"):
                spec = (val, sz, "auto")
                t = table3(rows_table(6, trpr3(tr)), [9000], hedges(spec, spec, spec))
                out.append(case3(f"style/{val}/sz{sz}/{tr}", "STYLE", {"val": val, "sz": sz, "color": "auto", "row_rule": tr},
                                 framed(t)))
    for val in BORDER_VALS:
        spec = (val, 12, "FF0000")
        t = table3(rows_table(6, ""), [9000], hedges(spec, spec, spec))
        out.append(case3(f"style/{val}/sz12/auto/red", "STYLE", {"val": val, "sz": 12, "color": "FF0000", "row_rule": "auto"},
                         framed(t)))
    return out


# TCB variants: name -> (table insideH sz, {(row, col): tcBorders edges}); rows and columns from 1; table top/bottom sz4.
TCB_VARIANTS = {
    "base": (4, {}),
    "r2c1b24": (4, {(2, 1): {"bottom": 24}}),
    "r2c12b24": (4, {(2, 1): {"bottom": 24}, (2, 2): {"bottom": 24}}),
    "r2c1b12c2b24": (4, {(2, 1): {"bottom": 12}, (2, 2): {"bottom": 24}}),
    "r2c1bnil": (4, {(2, 1): {"bottom": None}}),
    "r2c12bnil": (4, {(2, 1): {"bottom": None}, (2, 2): {"bottom": None}}),
    "r3c1t24": (4, {(3, 1): {"top": 24}}),
    "r2c1b2r3c1t24": (4, {(2, 1): {"bottom": 2}, (3, 1): {"top": 24}}),
    "r2c1b24r3c1t2": (4, {(2, 1): {"bottom": 24}, (3, 1): {"top": 2}}),
    "ih12r2c12b2": (12, {(2, 1): {"bottom": 2}, (2, 2): {"bottom": 2}}),
    "r1c12t24": (4, {(1, 1): {"top": 24}, (1, 2): {"top": 24}}),
    "r4c12b24": (4, {(4, 1): {"bottom": 24}, (4, 2): {"bottom": 24}}),
    "ihnilr2c12b12": (None, {(2, 1): {"bottom": 12}, (2, 2): {"bottom": 12}}),
}


def fam_tcb3():
    """TCB: cell borders (w:tcBorders) over the table's horizontal edges, two columns, four rows, auto and exact rows."""
    out = []
    for name, (ins, cellb) in TCB_VARIANTS.items():
        for tr in ("auto", "exact600"):
            rows = rows_table(4, trpr3(tr), cols=2)
            for (r, c), edges in cellb.items():
                rows[r - 1]["cells"][c - 1]["borders"] = edges
            t = table3(rows, [4500, 4500], hedges(4, ins, 4))
            out.append(case3(f"tcb/{name}/{tr}", "TCB", {"variant": name, "inside_h": ins or 0, "cells": {f"{r}.{c}": e for (r, c), e in cellb.items()},
                                                     "row_rule": tr}, framed(t)))
    return out


PREX_VARIANTS = {"all24": {"top": 24, "bottom": 24, "insideH": 24}, "ih24": {"insideH": 24}, "top24": {"top": 24},
                 "bot24": {"bottom": 24}, "allnil": {"top": None, "bottom": None, "insideH": None}}


def fam_prex3():
    """PREX: row 3 of four carries w:tblPrEx/w:tblBorders; the table has sz4 on all horizontal edges."""
    out = []
    for name, edges in PREX_VARIANTS.items():
        for tr in ("auto", "exact600"):
            rows = rows_table(4, trpr3(tr))
            rows[2]["prex"] = edges
            t = table3(rows, [9000], hedges(4, 4, 4))
            out.append(case3(f"prex/{name}/{tr}", "PREX", {"variant": name, "edges": {k: (v or 0) for k, v in edges.items()},
                                                       "row_rule": tr}, framed(t)))
    return out


def tstyle(trpr="", cond=""):
    return ('<w:style w:type="table" w:styleId="T3"><w:name w:val="T3"/><w:basedOn w:val="TableNormal"/>'
            '<w:tblPr><w:tblInd w:w="0" w:type="dxa"/></w:tblPr>' + trpr + cond + '</w:style>')


def fam_tsty3():
    """TSTY: w:trPr inside a table style (row height, cantSplit, tblHeader) and inside a firstRow conditional format."""
    out = []
    exact = '<w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr>'
    atleast = '<w:trPr><w:trHeight w:val="600" w:hRule="atLeast"/></w:trPr>'
    cond = '<w:tblStylePr w:type="firstRow"><w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr></w:tblStylePr>'
    look_on = '<w:tblLook w:val="0020" w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="1" w:noVBand="1"/>'
    look_off = '<w:tblLook w:val="0600" w:firstRow="0" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="1" w:noVBand="1"/>'
    nil = hedges(None, None, None)
    for name, sty, look, own in (("exact", tstyle(exact), look_off, None), ("atleast", tstyle(atleast), look_off, None),
                                 ("first_on", tstyle("", cond), look_on, None), ("first_off", tstyle("", cond), look_off, None),
                                 ("exact_own_atleast400", tstyle(exact), look_off, ("atLeast", 400))):
        rows = rows_table(6, "")
        if own:
            rows[1]["trpr"] = trpr3(own)
        t = table3(rows, [9000], nil, style="T3", look=look)
        out.append(case3(f"tsty/{name}", "TSTY", {"variant": name}, framed(t), styles_extra=sty))
    # cantSplit from the style: a 60-line row after 600 pt of filler (splits unless cantSplit applies).
    for name, sty in (("cant_style", tstyle("<w:trPr><w:cantSplit/></w:trPr>")), ("cant_none", tstyle(""))):
        rows = [{"trpr": "", "cells": [{"paras": [para([f"R01L{k:03d} body {SAMPLE['la']}"], "tnr", 12) for k in range(1, 61)]}]},
                {"trpr": "", "cells": [{"paras": [para(["R02C1 after"], "tnr", 12)]}]}]
        t = table3(rows, [9000], nil, style="T3", look=look_off)
        out.append(case3(f"tsty/{name}", "TSTY", {"variant": name}, exact_para("filler", 600) + t + para(["AFTER line"], "tnr", 12),
                         styles_extra=sty))
    # tblHeader from the style: 80 rows, does row 1 repeat on page 2?
    sty = tstyle("<w:trPr><w:tblHeader/></w:trPr>")
    t = table3(rows_table(80, ""), [9000], nil, style="T3", look=look_off)
    out.append(case3("tsty/header_style", "TSTY", {"variant": "header_style"}, framed(t), styles_extra=sty))
    return out


BODY_A4 = 697.9  # A4, 1 in margins


def fam_pgb3():
    """PGB: an exact or atLeast row of V pt (shaded, k one-line paragraphs) after a filler that leaves r pt on the page."""
    out = []
    configs = []
    for V in (100, 300):
        for r in (V + 10, V - 10, V // 2, 30):
            configs.append((V, r))
    for rule in ("exact", "atLeast"):
        for V, r in configs:
            d = round(BODY_A4 - 13.8 - r, 2)
            out.append((rule, V, r, d))
        for d in (0, 100):
            out.append((rule, 750, None, d))
    cases = []
    for rule, V, r, d in out:
        k = int(V // 13.8) if V < 700 else 54
        rows = [{"trpr": "", "cells": [{"paras": [para(["R01C1 first row"], "tnr", 12)]}]},
                {"trpr": trpr3((rule, V * 20)), "cells": [{"paras": [para([f"P02L{j:03d} {INK_TEXT}"], "tnr", 12) for j in range(1, k + 1)],
                                                         "shade": "E0E0E0"}]},
                {"trpr": "", "cells": [{"paras": [para(["R03C1 after"], "tnr", 12)]}]}]
        body = (exact_para("filler", d) if d else "") + table3(rows, [9000], hedges(None, None, None)) + para(["AFTER line"], "tnr", 12)
        cid = f"pgb/{rule}/V{V}/" + (f"r{r:03d}" if r is not None else f"top{d:03d}")
        cases.append(case3(cid, "PGB", {"rule": rule, "V": V, "room": r, "d": d, "lines": k}, body))
    return cases


MAR_VARIANTS = {"b0b200": ((0, 0), (0, 200)), "t0t200": ((0, 0), (200, 0)), "t200b200": ((200, 0), (0, 200)),
                "m100m0": ((100, 100), (0, 0))}


def fam_mar3():
    """MAR: two cells of one row with different w:tcMar top/bottom (twips), auto / atLeast 30 / exact 30, four rows."""
    out = []
    for name, (m1, m2) in MAR_VARIANTS.items():
        for tr in ("auto", "atleast600", "exact600"):
            rows = rows_table(4, trpr3(tr), cols=2)
            for row in rows:
                row["cells"][0]["mar"] = m1
                row["cells"][1]["mar"] = m2
            t = table3(rows, [4500, 4500], hedges(None, None, None))
            out.append(case3(f"mar/{name}/{tr}", "MAR", {"variant": name, "c1": list(m1), "c2": list(m2), "row_rule": tr}, framed(t)))
    return out


def pixel_rows(test_trpr, test_cell, font="tnr", size=12, mar=(0, 0), above=True):
    """Exact 30 pt empty row (if `above`), the shaded test row, an exact 30 pt empty row, then an auto row R04C1."""
    empty = {"trpr": trpr3("exact600"), "cells": [{"paras": []}]}
    rows = ([empty] if above else []) + [{"trpr": test_trpr, "cells": [test_cell]}, dict(empty),
                                         {"trpr": "", "cells": [{"paras": [para(["R04C1 after"], font, size)]}]}]
    return table3(rows, [9000], hedges(None, None, None), mar)


def fam_val3():
    """VAL: vAlign top / center / bottom in an exact row of V pt with k lines (smaller and larger than V), and atLeast rows."""
    out = []
    for rule, V, k in (("exact", 30, 1), ("exact", 30, 3), ("exact", 60, 2), ("exact", 60, 5), ("atLeast", 60, 2), ("atLeast", 30, 3)):
        for va in ("top", "center", "bottom"):
            if rule == "atLeast" and va == "top":
                continue
            cell = {"paras": [para([f"V02L{j:03d} {INK_TEXT}"], "tnr", 12) for j in range(1, k + 1)], "shade": "E0E0E0", "valign": va}
            body = pixel_rows(trpr3((rule, V * 20)), cell) + para(["AFTER line"], "tnr", 12)
            out.append(case3(f"val/{rule}/V{V}/k{k}/{va}", "VAL", {"rule": rule, "V": V, "lines": k, "valign": va}, body, pixel=True))
    return out


CLIP_FONTS = {"tnr12": ("tnr", 12, 13.80 + 11.16), "cal11": ("cal", 11, 13.428 + 10.44), "mal12": ("mal", 12, 20.754 + 15.50)}


def fam_clip3():
    """CLIP: exact row with two lines; V = line 2's baseline (b2) + delta, delta -11.5 .. +1 pt in 0.5 pt steps (from line 2's
    top to below its baseline), three fonts: which lines are printed and where the clip is. TNR also with a bottom margin of
    5 pt (is the clip at V or V + b?) and a top margin of 5 pt."""
    out = []
    for key, (font, size, b2) in CLIP_FONTS.items():
        for delta in [-11.5 + 0.5 * i for i in range(26)]:
            out.append((key, font, size, b2, delta, (0, 0)))
    font, size, b2 = CLIP_FONTS["tnr12"]
    for delta in (-2.0, -0.5, 1.0):
        out.append(("tnr12", font, size, b2, delta, (0, 100)))
    for delta in (4.5, 5.5):
        out.append(("tnr12", font, size, b2, delta, (100, 0)))
    cases = []
    for key, font, size, b2, delta, mar in out:
        V = round(b2 + delta, 2)
        twips = int(round(V * 20))
        cell = {"paras": [para([f"E01L{j:03d} {INK_TEXT}"], font, size) for j in (1, 2)], "shade": "E0E0E0"}
        body = pixel_rows(trpr3(("exact", twips)), cell, font, size, mar, above=False) + para(["AFTER line"], font, size)
        cid = f"clip/{key}/d{delta:+.2f}/t{mar[0]}b{mar[1]}"
        cases.append(case3(cid, "CLIP", {"font": font, "size": size, "b2": b2, "delta": delta, "V": twips / 20, "mar": list(mar)},
                           body, font, size, pixel=True))
    return cases


def rrun(text, font, size, extra="", pos=0):
    """One run with optional w:position (half-points) and extra rPr after w:szCs (highlight, u)."""
    p = f'<w:position w:val="{pos}"/>' if pos else ""
    return ("raw", f'<w:r><w:rPr>{fonts_xml(font)}{p}<w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/>{extra}</w:rPr>'
                   f'<w:t xml:space="preserve">{escape(text)}</w:t></w:r>')


DESC = "gjpqy gjpqy"


def fam_clipx3():
    """CLIPX (clip design record M1-M5) and the line-drop threshold.
    M1: V 26, two lines, line 2 plain / underlined / highlighted / with a 20 pt run (descender text), bottom margin 0 and 5 pt (M2).
    M2: line-drop sweep with bottom margin 5 pt (is the limit V or V + b). M3: a long unbreakable word and a negative left indent
    in a 150 pt cell, auto and exact rows (ink beside the cell). M4: a 60 pt picture and a nested table in an exact 30 pt row.
    M5: w:position +10 pt on line 1 of an exact row with an exact empty row above. DROP: 0.1 pt steps inside the drop bracket of
    CLIP for each font, and TNR 24 pt in 0.5 pt steps."""
    out = []
    line1 = lambda font="tnr", size=12: para([f"E01L001 {DESC}"], font, size)
    variants = {"plain": [f"E01L002 {DESC}"],
                "underline": [rrun(f"E01L002 {DESC}", "tnr", 12, '<w:u w:val="single"/>')],
                "highlight": [rrun(f"E01L002 {DESC}", "tnr", 12, '<w:highlight w:val="yellow"/>')],
                "big20": [rrun("E01L002 ", "tnr", 12), rrun(DESC, "tnr", 20)]}
    for b in (0, 100):
        for name, items in variants.items():
            cell = {"paras": [line1(), para(items, "tnr", 12)], "shade": "E0E0E0"}
            body = pixel_rows(trpr3(("exact", 520)), cell, mar=(0, b), above=False) + para(["AFTER line"], "tnr", 12)
            out.append(case3(f"clipx/m1/{name}/b{b}", "CLIPX", {"m": "M1", "variant": name, "V": 26, "mar": [0, b]}, body, pixel=True))
    for k in range(14):
        V = 11.5 + 0.5 * k
        cell = {"paras": [line1(), para([f"E01L002 {DESC}"], "tnr", 12)], "shade": "E0E0E0"}
        body = pixel_rows(trpr3(("exact", int(round(V * 20)))), cell, mar=(0, 100), above=False) + para(["AFTER line"], "tnr", 12)
        out.append(case3(f"clipx/m2/V{V:04.1f}", "CLIPX", {"m": "M2", "V": V, "mar": [0, 100]}, body, pixel=True))
    long_word = "E01L001 " + "W" * 30
    neg = ('<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="-720"/></w:pPr>'
           + run(("t", f"E01L001 {DESC} negative indent"), "tnr", 12) + "</w:p>")
    for name, p in (("longword", para([long_word], "tnr", 12)), ("negindent", neg)):
        for tr in ("auto", "exact600"):
            rows = [{"trpr": trpr3(tr), "cells": [{"paras": [p], "shade": "E0E0E0"}, {"paras": []}]},
                    {"trpr": "", "cells": [{"paras": [para(["R02C1 after"], "tnr", 12)]}, {"paras": []}]}]
            body = para(["B001 before"], "tnr", 12, after=160) + table3(rows, [3000, 6000], hedges(None, None, None)) + para(["AFTER line"], "tnr", 12)
            c = case3(f"clipx/m3/{name}/{tr}", "CLIPX", {"m": "M3", "variant": name, "row_rule": tr}, body, pixel="x")
            out.append(c)
    pic = {"paras": [para(["E01L001 pic ", ("raw", picture(40, 60))], "tnr", 12)], "shade": "E0E0E0"}
    c = case3("clipx/m4/picture60", "CLIPX", {"m": "M4", "variant": "picture60", "V": 30},
              pixel_rows(trpr3("exact600"), pic, above=False) + para(["AFTER line"], "tnr", 12), pixel=True)
    c["picture"], c["png_value"] = True, 0x20
    out.append(c)
    inner = table3([{"trpr": "", "cells": [{"paras": [para([f"N{r:02d}C1 {DESC}"], "tnr", 12)]}]} for r in range(1, 5)],
                   [4000], hedges(None, None, None))
    nest = {"paras": [inner, "<w:p/>"], "shade": "E0E0E0"}
    out.append(case3("clipx/m4/nested4", "CLIPX", {"m": "M4", "variant": "nested4", "V": 30},
                     pixel_rows(trpr3("exact600"), nest, above=False) + para(["AFTER line"], "tnr", 12), pixel=True))
    for tr in ("exact600", "auto"):
        cell = {"paras": [para(["E01L001 ", rrun(f"raised {DESC}", "tnr", 12, pos=20)], "tnr", 12)], "shade": "E0E0E0"}
        out.append(case3(f"clipx/m5/raise10/{tr}", "CLIPX", {"m": "M5", "variant": "raise10", "row_rule": tr},
                         pixel_rows(trpr3(tr), cell, above=True) + para(["AFTER line"], "tnr", 12), pixel=True))
    fine = {"tnr12": [17.05, 17.15, 17.25, 17.35], "cal11": [16.95, 17.05, 17.15, 17.25], "mal12": [27.35, 27.45, 27.55, 27.65]}
    for key, vs in fine.items():
        font, size, b2 = CLIP_FONTS[key]
        for V in vs:
            cell = {"paras": [para([f"E01L{j:03d} {INK_TEXT}"], font, size) for j in (1, 2)], "shade": "E0E0E0"}
            body = pixel_rows(trpr3(("exact", int(round(V * 20)))), cell, font, size, above=False) + para(["AFTER line"], font, size)
            out.append(case3(f"clipx/drop/{key}/V{V:05.2f}", "CLIPX", {"m": "DROP", "font": font, "size": size, "b2": b2, "V": V}, body,
                             font, size, pixel=True))
    for k in range(17):
        V = 29 + 0.5 * k
        cell = {"paras": [para([f"E01L{j:03d} {INK_TEXT}"], "tnr", 24) for j in (1, 2)], "shade": "E0E0E0"}
        body = pixel_rows(trpr3(("exact", int(round(V * 20)))), cell, "tnr", 24, above=False) + para(["AFTER line"], "tnr", 24)
        out.append(case3(f"clipx/drop/tnr24/V{V:04.1f}", "CLIPX", {"m": "DROP", "font": "tnr", "size": 24, "b2": 27.6 + 22.32, "V": V},
                         body, "tnr", 24, pixel=True))
    return out


def all_cases3():
    return (fam_bw3() + fam_edge3() + fam_style3() + fam_tcb3() + fam_prex3() + fam_tsty3() + fam_pgb3() + fam_mar3()
            + fam_val3() + fam_clip3() + fam_clipx3())


def read_spans3(pdf):
    """Every marked span (a token at its start): [token, page, baseline y, x, font, size, visible]. The spans are read without
    PyMuPDF's TEXT_CLIP flag (on by default in get_text "dict"), so text that Word writes but clips away is listed too;
    `visible` is 1 when the span is also found with TEXT_CLIP on (its glyph boxes reach inside the clip path), else 0.
    Rounds 1 and 2 read with the default flags, which leave out the clipped spans."""
    import pymupdf
    clip_flag = getattr(pymupdf, "TEXT_CLIP", 64)
    out = []
    with pymupdf.open(pdf) as d:
        for pno, page in enumerate(d, start=1):
            found = {}
            for flags in (pymupdf.TEXTFLAGS_DICT & ~clip_flag, pymupdf.TEXTFLAGS_DICT | clip_flag):
                spans = []
                for block in page.get_text("dict", flags=flags)["blocks"]:
                    for line in block.get("lines", []):
                        for s in line.get("spans", []):
                            m = TOKEN.match(" " + s["text"])
                            if m:
                                spans.append([m.group(1), pno, round(s["origin"][1], 4), round(s["origin"][0], 4), s["font"], round(s["size"], 3)])
                found[flags & clip_flag] = spans
            visible = {(t, round(b, 2)) for t, _, b, *_ in found[clip_flag]}
            out += [x + [1 if (x[0], round(x[2], 2)) in visible else 0] for x in found[0]]
        pages = d.page_count
    return pages, out


def ink_rows(page, rect, dpi=288):
    """Runs of pixel rows inside `rect` that hold a dark pixel (< 110 of 255): [[y0, y1], ...] in pt."""
    import pymupdf
    pix = page.get_pixmap(clip=rect, colorspace=pymupdf.csGRAY, dpi=dpi, alpha=False)
    s, stride, w = pix.samples, pix.stride, pix.width
    step = 72.0 / dpi
    runs, start = [], None
    for y in range(pix.height):
        dark = min(s[y * stride: y * stride + w]) < 110
        if dark and start is None:
            start = y
        if not dark and start is not None:
            runs.append([round(rect.y0 + start * step, 2), round(rect.y0 + y * step, 2)])
            start = None
    if start is not None:
        runs.append([round(rect.y0 + start * step, 2), round(rect.y0 + pix.height * step, 2)])
    return runs


def ink_cols(page, rect, dpi=288):
    """Runs of pixel columns inside `rect` that hold a dark pixel: [[x0, x1], ...] in pt."""
    import pymupdf
    pix = page.get_pixmap(clip=rect, colorspace=pymupdf.csGRAY, dpi=dpi, alpha=False)
    s, stride, w, h = pix.samples, pix.stride, pix.width, pix.height
    dark = [False] * w
    for y in range(h):
        row = s[y * stride: y * stride + w]
        for x in range(w):
            if row[x] < 110:
                dark[x] = True
    step = 72.0 / dpi
    runs, start = [], None
    for x, d in enumerate(dark + [False]):
        if d and start is None:
            start = x
        if not d and start is not None:
            runs.append([round(rect.x0 + start * step, 2), round(rect.x0 + x * step, 2)])
            start = None
    return runs


def read_pdf3(pdf, pixel):
    import pymupdf
    pages, marks = read_spans3(pdf)
    drawings, clips, ink = [], [], None
    with pymupdf.open(pdf) as d:
        for pno, page in enumerate(d, start=1):
            drawings.append([pno, drawings_of(page)])
            sc = set()
            for item in page.get_drawings(extended=True):
                if item.get("type") == "clip" and item.get("scissor") is not None:
                    r = item["scissor"]
                    if r.height < 800:
                        sc.add((round(r.x0, 2), round(r.y0, 2), round(r.x1, 2), round(r.y1, 2)))
            clips.append([pno, sorted(sc)])
        if pixel:
            page = d[0]
            shades = [x for x in drawings[0][1] if x[4] and x[4] != [0.0, 0.0, 0.0] and x[3] - x[1] > 5 and x[2] - x[0] > 100]
            if shades:
                x0, y0, x1, y1, _ = max(shades, key=lambda x: (x[3] - x[1]) * (x[2] - x[0]))
                band = pymupdf.Rect(x0 + 1, max(0, y0 - 32), x1 - 1, y1 + 32)
                ink = {"shade": [x0, y0, x1, y1], "rows": ink_rows(page, band)}
                if pixel == "x":  # columns of ink across the page width at the shaded row's height
                    ink["cols"] = ink_cols(page, pymupdf.Rect(0, y0 + 0.5, page.rect.width, y1 - 0.5))
    return pages, marks, drawings, clips, ink


def measure3(directory, out, only=None):
    import datetime
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases3()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases), "date": str(datetime.date.today()),
            "generator": "tests/word-oracle/layout_model_cases.py measure3", "file": os.path.basename(out),
            "ink": "rows of pixels < 110/255 at 288 dpi, page 1, 32 pt above and below the largest shaded rectangle"}
    records = []
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)  # Word does not overwrite a PDF of an earlier run ("read-only")
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:  # Word refused the file: record it and go on
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            except Exception as e:  # export failed: record it and go on
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": "export: " + str(e)[:300]})
                print(c["id"], "EXPORT FAILED", flush=True)
                continue
            finally:
                doc.Close(SaveChanges=0)
            pages, marks, drawings, clips, ink = read_pdf3(pdf, c.get("pixel", False))
            records.append({"id": c["id"], "family": c["family"], "params": c["params"], "pages": pages, "lines": marks,
                            "drawings": drawings, "clips": clips, "ink": ink})
            print(c["id"], pages, len(marks), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    meta["errors"] = sum(1 for r in records if "error" in r)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


# ---------------------------------------------------------------- third matrix analysis
H_TNR = 2355 / 2048 * 12  # 13.80
B_TNR = H_TNR - 443 / 2048 * 12  # 11.20 by the font file; measured 11.16
SHADE = [0.878, 0.878, 0.878]


def _g(r, tok, page=None):
    return [(pg, b) for t, pg, b, *_ in r["lines"] if t == tok and (page is None or pg == page)]


def _b(r, tok):
    got = _g(r, tok)
    return got[0][1] if got else None


def _x_of(r, tok):
    return [(pg, b, x) for t, pg, b, x, *_ in r["lines"] if t == tok]


def bands(r, page=1, x_range=None):
    """Horizontal border bands on a page: drawn rectangles that are not shading, wider than 100 pt (or inside x_range) and
    at most 13 pt tall, merged where they overlap in y. [(y0, y1), ...]"""
    drs = dict((pg, d) for pg, d in r["drawings"]).get(page, [])
    rects = []
    for x0, y0, x1, y1, fill in drs:
        if fill is None or fill == SHADE or (y1 - y0) > 13 or (y1 - y0) <= 0:
            continue
        if x_range is None and (x1 - x0) < 100:
            continue
        if x_range is not None and not (x0 >= x_range[0] - 1 and x1 <= x_range[1] + 1 and (x1 - x0) > 50):
            continue
        rects.append((y0, y1))
    rects.sort()
    out = []
    for y0, y1 in rects:
        if out and y0 <= out[-1][1] + 0.005:
            out[-1] = (out[-1][0], max(out[-1][1], y1))
        else:
            out.append((y0, y1))
    return [(round(a, 3), round(b, 3)) for a, b in out]


def device_width(sz):
    """Border width rule candidate: sz/8 pt truncated to whole 1/600 in (Word's 600 dpi layout unit)."""
    return int(sz / 8 * 600 / 72 + 1e-9) * 72 / 600


def lstsq(xs, ys):
    """Least squares with a constant: returns coefficients [c0, c1, ...] and the max residual."""
    n = len(xs[0]) + 1
    a = [[0.0] * n for _ in range(n)]
    v = [0.0] * n
    for x, y in zip(xs, ys):
        row = [1.0] + list(x)
        for i in range(n):
            v[i] += row[i] * y
            for j in range(n):
                a[i][j] += row[i] * row[j]
    for i in range(n):  # Gaussian elimination with partial pivoting
        p = max(range(i, n), key=lambda k: abs(a[k][i]))
        a[i], a[p], v[i], v[p] = a[p], a[i], v[p], v[i]
        if abs(a[i][i]) < 1e-12:
            continue
        for k in range(i + 1, n):
            f = a[k][i] / a[i][i]
            for j in range(i, n):
                a[k][j] -= f * a[i][j]
            v[k] -= f * v[i]
    c = [0.0] * n
    for i in reversed(range(n)):
        c[i] = (v[i] - sum(a[i][j] * c[j] for j in range(i + 1, n))) / a[i][i] if abs(a[i][i]) > 1e-12 else 0.0
    res = [y - (c[0] + sum(ci * xi for ci, xi in zip(c[1:], x))) for x, y in zip(xs, ys)]
    return c, max(abs(e) for e in res)


def row_geometry(r, nrows, col="C1"):
    base = [_b(r, f"R{k:02d}{col}") for k in range(1, nrows + 1)]
    b0, after = _b(r, "B001"), _b(r, "AFTER")
    pitches = [None if a is None or b is None else round(b - a, 3) for a, b in zip(base, base[1:])]
    lead = None if b0 is None or base[0] is None else round(base[0] - b0, 3)
    tail = None if after is None or base[-1] is None else round(after - base[-1], 3)
    return base, pitches, lead, tail


def analyze3(path):
    meta, rows = load(path)
    print("meta", meta)
    by = {}
    for r in rows:
        by.setdefault(r["family"], []).append(r)
    errors = [r for r in rows if "error" in r]
    print("errors", len(errors), [(r["id"], r["error"][:80]) for r in errors])
    ok = lambda fam: [r for r in by.get(fam, []) if "error" not in r]

    print("\n== BW: border width per w:sz. drawn = band heights (top, insideH..., bottom); in = mean pitch (R06-R01)/5 - H;"
          " top = lead - 21.86 (the lead without borders); bottom = tail - H (auto rows, margins 0)")
    for r in ok("BW"):
        sz = r["params"]["sz"]
        base, p, lead, tail = row_geometry(r, 6)
        th = [round(b - a, 3) for a, b in bands(r)]
        print(f"  sz {sz:2d} sz/8 {sz / 8:6.3f} 600dpi {device_width(sz):6.3f} 0.96sz/8 {0.96 * sz / 8:6.3f} | drawn {th}"
              f" | in {(base[5] - base[0]) / 5 - H_TNR:+.3f} top {lead - 21.86:+.3f} bottom {tail - H_TNR:+.3f}")

    w = lambda sz: device_width(sz) if sz else 0.0
    print("\n== EDGE: per row rule, least squares of p1 (R02-R01), p (median R03..R06), lead (R01-B001), tail (AFTER-R06)"
          " on [mar, w_top, w_in, w_bot] (w = 600 dpi width)")
    for tr in ("auto", "atleast600", "exact600"):
        data = []
        for r in ok("EDGE"):
            p = r["params"]
            if p["row_rule"] != tr:
                continue
            _, pit, lead, tail = row_geometry(r, 6)
            x = [p["mar_twip"] / 20, w(p["top"]), w(p["inside_h"]), w(p["bottom"])]
            data.append((r["id"], x, pit[0], statistics.median(pit[1:]), lead, tail, r["pages"]))
        if not data:
            continue
        for name, k in (("p1", 2), ("p", 3), ("lead", 4), ("tail", 5)):
            c, worst = lstsq([d[1] for d in data], [d[k] for d in data])
            print(f"  {tr:10s} {name:4s} = {c[0]:7.3f} + {c[1]:+.3f} mar + {c[2]:+.3f} w_top + {c[3]:+.3f} w_in + {c[4]:+.3f} w_bot"
                  f"   max|res| {worst:.3f}  (n {len(data)})")
        for d in data:
            print(f"      {d[0]:34s} x {[round(v, 2) for v in d[1]]} p1 {d[2]:7.3f} p {d[3]:7.3f} lead {d[4]:7.3f} tail {d[5]:7.3f} pages {d[6]}")

    print("\n== STYLE: bands of the line between R02 and R03, row pitch (R03-R02), lead, tail")
    for r in ok("STYLE"):
        base, pit, lead, tail = row_geometry(r, 6)
        bs = [b for b in bands(r) if base[1] < b[0] < base[2]]
        allb = bands(r)
        print(f"  {r['id']:36s} inside {bs} ext {round(bs[-1][1] - bs[0][0], 3) if bs else None} pitch {pit[1]} lead {lead} tail {tail}"
              f" top {allb[0] if allb else None} bottom {allb[-1] if allb else None}")

    print("\n== TCB: per row pitch (C1 and C2 baselines), bands between R02 and R03 in column 1 (x < 297) and column 2")
    for r in ok("TCB"):
        base, pit, lead, tail = row_geometry(r, 4)
        base2, pit2, _, _ = row_geometry(r, 4, "C2")
        mid = (base[1], base[2])
        c1 = [b for b in bands(r, 1, (72, 297.1)) if mid[0] < b[0] < mid[1]]
        c2 = [b for b in bands(r, 1, (297.0, 522.2)) if mid[0] < b[0] < mid[1]]
        allc1 = bands(r, 1, (72, 297.1))
        print(f"  {r['id']:28s} pitch C1 {pit} C2 {pit2} lead {lead} tail {tail} | line r2/r3 c1 {c1} c2 {c2} | c1 bands {allc1}")

    print("\n== PREX: row 3 has tblPrEx borders. pitches, lead, tail, bands")
    for r in ok("PREX"):
        base, pit, lead, tail = row_geometry(r, 4)
        print(f"  {r['id']:22s} pitch {pit} lead {lead} tail {tail} bands {bands(r)}")

    print("\n== TSTY: table style trPr")
    for r in ok("TSTY"):
        v = r["params"]["variant"]
        if v.startswith("cant"):
            pages = sorted({pg for t, pg, *_ in r["lines"] if t.startswith("R01L")})
            first = [(pg, b) for t, pg, b, *_ in r["lines"] if t == "R01L001"]
            print(f"  {r['id']:28s} R01 lines on pages {pages} R01L001 {first} pages {r['pages']}")
        elif v == "header_style":
            p2 = sorted((b, t) for t, pg, b, *_ in r["lines"] if pg == 2)[:2]
            print(f"  {r['id']:28s} page 2 first lines {p2} R01C1 count {len(_g(r, 'R01C1'))}")
        else:
            _, pit, lead, tail = row_geometry(r, 6)
            print(f"  {r['id']:28s} pitch {pit} lead {lead} tail {tail}")

    print("\n== PGB: rows at the page end. per page: P02 lines, shading rectangles (y0, y1), clip rectangles; R03C1")
    for r in ok("PGB"):
        p = r["params"]
        out = []
        for pg in range(1, r["pages"] + 1):
            pl = sorted(int(t[4:7]) for t, g, *_ in r["lines"] if t.startswith("P02L") and g == pg)
            sh = [(x[1], x[3]) for x in dict((g, d) for g, d in r["drawings"]).get(pg, []) if x[4] == SHADE and x[2] - x[0] > 400]
            cl = [c[1:4:2] for c in dict((g, c) for g, c in r["clips"]).get(pg, []) if c[2] - c[0] > 400]
            out.append(f"p{pg}: L{pl[0] if pl else '-'}..{pl[-1] if pl else '-'} ({len(pl)}) shade {sh} clip {cl}")
        print(f"  {r['id']:26s} d {p['d']:7.2f} k {p['lines']} R01 {_g(r, 'R01C1')} R03 {_g(r, 'R03C1')} | " + " | ".join(out))

    print("\n== MAR: per-cell tcMar (top, bottom twips). baselines C1/C2 of rows 1..2, pitch, lead, tail")
    for r in ok("MAR"):
        base, pit, lead, tail = row_geometry(r, 4)
        base2, pit2, _, _ = row_geometry(r, 4, "C2")
        print(f"  {r['id']:24s} c1 {r['params']['c1']} c2 {r['params']['c2']} R01 C1 {base[0]} C2 {base2[0]} pitch {pit} lead {lead} tail {tail}")

    print("\n== VAL, CLIP: vAlign and the exact-row clip. baselines from the shade top (v = inside the clip path by PyMuPDF's"
          " TEXT_CLIP test, clipped = written but outside it), clip of the row, ink rows (from shade top)")
    for r in ok("VAL") + ok("CLIP"):
        ink = r.get("ink") or {}
        sh = ink.get("shade")
        if not sh:
            print("  no shade", r["id"]); continue
        top = sh[1]
        lines = [(t, round(b - top, 2), "v" if vis else "clipped") for t, pg, b, x, f, sz, vis in r["lines"]
                 if (t.startswith("V02L") or t.startswith("E01L")) and pg == 1]
        cl = [(round(c[1] - top, 2), round(c[3] - top, 2)) for c in dict((g, c) for g, c in r["clips"]).get(1, [])
              if c[2] - c[0] > 400 and c[1] < sh[3] - 1 and c[3] > top + 1]
        ink_rel = [(round(a - top, 2), round(b - top, 2)) for a, b in ink.get("rows", [])]
        p = r["params"]
        extra = f"V {p['V']}" + (f" b2 {p['b2']:.2f} delta {p['delta']:+.1f} mar {p['mar']}" if r["family"] == "CLIP" else "")
        print(f"  {r['id']:32s} {extra} shade h {round(sh[3] - top, 2)} lines {lines} clip {cl} ink {ink_rel}")

    print("\n== CLIPX: M1-M5 and the drop threshold. y from the shade top; clips (x0, y0, x1, y1); yellow = highlight rects")
    for r in ok("CLIPX"):
        ink = r.get("ink") or {}
        sh = ink.get("shade")
        if not sh:
            print("  no shade", r["id"]); continue
        top = sh[1]
        lines = [(t, round(b - top, 2), round(x, 1), "v" if vis else "clipped") for t, pg, b, x, f, sz, vis in r["lines"]
                 if pg == 1 and t not in ("AFTER", "B001")]
        cl = [(c[0], round(c[1] - top, 2), c[2], round(c[3] - top, 2)) for c in dict((g, c) for g, c in r["clips"]).get(1, [])
              if c[1] < sh[3] + 1 and c[3] > top - 1]
        yellow = [(round(x[1] - top, 2), round(x[3] - top, 2)) for x in dict((g, d) for g, d in r["drawings"]).get(1, [])
                  if x[4] and x[4][0] > 0.9 and x[4][1] > 0.9 and x[4][2] < 0.1]
        ink_rel = [(round(a - top, 2), round(b - top, 2)) for a, b in ink.get("rows", [])]
        p = r["params"]
        print(f"  {r['id']:30s} V {p.get('V')} mar {p.get('mar')} shade y {round(sh[1] - top, 2)}..{round(sh[3] - top, 2)} x {sh[0]}..{sh[2]}"
              f" lines {lines} clip {cl} ink rows {ink_rel}" + (f" yellow {yellow}" if yellow else "")
              + (f" ink cols {ink['cols']}" if "cols" in ink else ""))


# ---------------------------------------------------------------- fourth matrix (indents, cell fill, column x)
SHADE4 = "E0E0E0"
IND_WORDS = " ".join(f"I{k:03d}" for k in range(1, 41))


def ind_para(left=None, right=None, first=None, hanging=None, jc=None, text=IND_WORDS):
    """A TNR 12 pt paragraph with w:ind (twips) and an optional w:jc. Each word is a token, so every wrapped line is marked."""
    attrs = "".join(f' w:{k}="{v}"' for k, v in (("left", left), ("right", right), ("firstLine", first), ("hanging", hanging)) if v is not None)
    ppr = ('<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>' + (f"<w:ind{attrs}/>" if attrs else "")
           + (f'<w:jc w:val="{jc}"/>' if jc else "") + "</w:pPr>")
    return "<w:p>" + ppr + run(("t", text), "tnr", 12) + "</w:p>"


IND_VARIANTS = {
    "L-720": dict(left=-720),
    "L-720H360": dict(left=-720, hanging=360),
    "L0H720": dict(left=0, hanging=720),
    "L-720F360": dict(left=-720, first=360),
    "R-720right": dict(right=-720, jc="right", text="I001 I002 I003"),
    "R-720both": dict(right=-720, jc="both"),
    "L-2160": dict(left=-2160, text="I001 I002 I003 I004 I005 I006"),
    "L720": dict(left=720),
    "R720right": dict(right=720, jc="right", text="I001 I002 I003"),
}


def table4(rows, widths, edges=None, ind=0, shd=None, style=None, mar=(0, 0)):
    """table3 with a w:tblInd, a table-level w:shd and a table style. `edges` None writes every edge nil."""
    edges = edges if edges is not None else hedges(None, None, None)
    pr = ("<w:tblPr>" + (f'<w:tblStyle w:val="{style}"/>' if style else "")
          + f'<w:tblW w:w="{sum(widths)}" w:type="dxa"/><w:tblInd w:w="{ind}" w:type="dxa"/>' + borders3("tblBorders", edges)
          + (f'<w:shd w:val="clear" w:color="auto" w:fill="{shd}"/>' if shd else "") + '<w:tblLayout w:type="fixed"/>'
          + f'<w:tblCellMar><w:top w:w="{mar[0]}" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
          f'<w:bottom w:w="{mar[1]}" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr>')
    grid = "".join(f'<w:gridCol w:w="{w}"/>' for w in widths)
    body = ""
    for row in rows:
        body += "<w:tr>" + row.get("trpr", "") + "".join(tc4(w, c) for w, c in zip(widths, row["cells"])) + "</w:tr>"
    return f"<w:tbl>{pr}<w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"


def tc4(width, cell):
    """tc3 with a raw w:shd (`shd_xml`) when the cell gives one."""
    if "shd_xml" not in cell:
        return tc3(width, cell)
    pr = f'<w:tcW w:w="{width}" w:type="dxa"/>' + cell["shd_xml"]
    return f'<w:tc><w:tcPr>{pr}</w:tcPr>{"".join(cell["paras"]) or "<w:p/>"}</w:tc>'


def case4(cid, family, params, body, compat=15, **extra):
    c = case2(cid, family, params, body, "tnr", 12, compat=compat)
    c["styles_extra"] = extra.pop("styles_extra", "")
    c.update(extra)
    return c


def fam_ind4():
    """IND: w:ind left / right / firstLine / hanging, negative and positive, in the body, in column 1 (x 72) and column 2 of a
    3000 + 6000 twip table (both cells shaded): where each line starts and ends, and where its ink is cut."""
    out = []
    for name, spec in IND_VARIANTS.items():
        spec = dict(spec)
        test = ind_para(**spec)
        for where in ("body", "cell1", "cell2"):
            if where == "body":
                body = para(["B001 before"], "tnr", 12, after=160) + test + para(["AFTER line"], "tnr", 12)
            else:
                other = {"paras": [para([f"R01C{2 if where == 'cell1' else 1} other cell"], "tnr", 12)], "shade": SHADE4}
                mine = {"paras": [test], "shade": SHADE4}
                cells = [mine, other] if where == "cell1" else [other, mine]
                t = table4([{"cells": cells}], [3000, 6000])
                body = para(["B001 before"], "tnr", 12, after=160) + t + para(["AFTER line"], "tnr", 12)
            out.append(case4(f"ind/{where}/{name}", "IND", {"where": where, "variant": name, **{k: v for k, v in spec.items() if k != "text"}},
                             body, pixel="ind"))
    return out


def anchored_picture(x_pt, y_pt, w_pt, h_pt, behind=True, rid="rIdImg1", n=1):
    """A floating picture placed from the page's top left corner, no text wrap, behind the text when `behind`."""
    cx, cy, px, py = (int(v * PT) for v in (w_pt, h_pt, x_pt, y_pt))
    return ('<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" '
            f'behindDoc="{1 if behind else 0}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
            f'<wp:positionH relativeFrom="page"><wp:posOffset>{px}</wp:posOffset></wp:positionH>'
            f'<wp:positionV relativeFrom="page"><wp:posOffset>{py}</wp:posOffset></wp:positionV>'
            f'<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/>'
            f'<wp:docPr id="{n}" name="Picture {n}"/><wp:cNvGraphicFramePr/>'
            '<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">'
            f'<pic:pic><pic:nvPicPr><pic:cNvPr id="{n}" name="p{n}.png"/><pic:cNvPicPr/></pic:nvPicPr>'
            f'<pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>'
            f'<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>'
            '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>'
            '</a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>')


FILL_SHD = {"none": None, "auto": '<w:shd w:val="clear" w:color="auto" w:fill="auto"/>',
            "white": '<w:shd w:val="clear" w:color="auto" w:fill="FFFFFF"/>', "nil": '<w:shd w:val="nil"/>'}
# Page regions (pt) of the FILL table: two 4500 twip columns, two exact 40 pt rows from y 93.86; `below` is beside the AFTER line.
FILL_REGIONS = {"r1c2": (300, 97, 519, 130), "r2c1": (75, 137, 294, 170), "r2c2": (300, 137, 519, 170), "below": (300, 200, 519, 260)}
NEST_REGIONS = {"inner": (200, 96, 270, 120), "outer": (300, 96, 510, 180), "below": (300, 200, 519, 260)}
SHADE_STYLE = ('<w:style w:type="table" w:styleId="ShadeStyle"><w:name w:val="Shade Style"/><w:basedOn w:val="TableNormal"/>'
               '<w:tblPr/><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/></w:tcPr></w:style>')


def fam_fill4():
    """FILL: does Word paint cells without shading? A dark picture behind the text (behindDoc) lies under a 2 x 2 table of exact
    40 pt rows; the cells have no w:shd, w:shd auto, FFFFFF or nil, the table a w:tblPr/w:shd, or its style a w:tcPr/w:shd. A
    page colour (w:background) under unshaded and white cells. A nested table without shading (or FFFFFF) in a shaded cell."""
    out = []
    pic = anchored_picture(60, 90, 475, 180)
    rows = lambda shd: [{"trpr": trpr3(("exact", 800)), "cells": [{"paras": [para(["R01C1 token"], "tnr", 12)], **shd}, {"paras": [], **shd}]},
                        {"trpr": trpr3(("exact", 800)), "cells": [{"paras": [], **shd}, {"paras": [], **shd}]}]
    first = '<w:p><w:pPr><w:spacing w:before="0" w:after="160" w:line="240" w:lineRule="auto"/></w:pPr>' + run(("t", "B001 before"), "tnr", 12) + pic + "</w:p>"
    after = para(["AFTER line"], "tnr", 12)
    for name, shd in FILL_SHD.items():
        cell = {} if shd is None else {"shd_xml": shd}
        c = case4(f"fill/pic/{name}", "FILL", {"under": "picture", "cell": name}, first + table4(rows(cell), [4500, 4500]) + after,
                  pixel="fill", regions=FILL_REGIONS)
        c["picture"], c["png_value"] = True, 0x20
        out.append(c)
    for name, kw in (("tblshd", dict(shd="D9D9D9")), ("styleshd", dict(style="ShadeStyle"))):
        c = case4(f"fill/pic/{name}", "FILL", {"under": "picture", "cell": name}, first + table4(rows({}), [4500, 4500], **kw) + after,
                  pixel="fill", regions=FILL_REGIONS, styles_extra=SHADE_STYLE)
        c["picture"], c["png_value"] = True, 0x20
        out.append(c)
    plain_first = para(["B001 before"], "tnr", 12, after=160)
    for name in ("none", "white"):
        cell = {} if name == "none" else {"shd_xml": FILL_SHD["white"]}
        out.append(case4(f"fill/pagebg/{name}", "FILL", {"under": "page colour FFFF00", "cell": name},
                         plain_first + table4(rows(cell), [4500, 4500]) + after, pixel="fill", regions=FILL_REGIONS,
                         doc_pre='<w:background w:color="FFFF00"/>', settings_extra="<w:displayBackgroundShape/>"))
    for name in ("none", "white"):
        icell = {} if name == "none" else {"shd_xml": FILL_SHD["white"]}
        inner = table4([{"cells": [{"paras": [para([f"N{r:02d}C1 inner"], "tnr", 12)], **icell}]} for r in (1, 2)], [4000])
        outer = table4([{"trpr": trpr3(("exact", 2000)), "cells": [{"paras": [inner, "<w:p/>"], "shade": SHADE4}]}], [9000])
        out.append(case4(f"fill/nested/{name}", "FILL", {"under": "outer cell E0E0E0", "cell": name},
                         plain_first + outer + after, pixel="fill", regions=NEST_REGIONS))
    return out


def xcol_rows(n_cols):
    """Two rows of shaded cells: R01Cc left aligned, R02Cc right aligned (its right end is the right of the text area)."""
    return [{"cells": [{"paras": [para([f"R01C{c} left"], "tnr", 12)], "shade": SHADE4} for c in range(1, n_cols + 1)]},
            {"cells": [{"paras": [para([f"R02C{c} right"], "tnr", 12, jc="right")], "shade": SHADE4} for c in range(1, n_cols + 1)]}]


def fam_xcol4():
    """XCOL: the x of a table's cells and text. Width 1440 .. 9000 twips at tblInd 0, left and right borders sz 4, 12, 24, two
    columns with insideV, tblInd +-360, compatibility mode 14, and a body paragraph left and right aligned."""
    out = []
    wrap = lambda t: para(["B001 before"], "tnr", 12, after=160) + t + para(["AFTER line"], "tnr", 12)
    for w in (1440, 2880, 3000, 4000, 4500, 6000, 9000):
        out.append(case4(f"xcol/w{w}", "XCOL", {"widths": [w], "ind": 0, "sz": 0}, wrap(table4(xcol_rows(1), [w]))))
    for sz in (4, 12, 24):
        e = {"top": None, "left": sz, "bottom": None, "right": sz, "insideH": None, "insideV": None}
        out.append(case4(f"xcol/lr{sz:02d}", "XCOL", {"widths": [9000], "ind": 0, "sz": sz}, wrap(table4(xcol_rows(1), [9000], e))))
    for name, e in (("iv12", {"top": None, "left": None, "bottom": None, "right": None, "insideH": None, "insideV": 12}),
                    ("all12", {k: 12 for k in EDGE_ORDER})):
        out.append(case4(f"xcol/2col/{name}", "XCOL", {"widths": [4500, 4500], "ind": 0, "edges": name},
                         wrap(table4(xcol_rows(2), [4500, 4500], e))))
    for ind in (360, -360):
        out.append(case4(f"xcol/ind{ind:+d}", "XCOL", {"widths": [4500], "ind": ind, "sz": 0}, wrap(table4(xcol_rows(1), [4500], ind=ind))))
    for sz in (0, 12):
        e = None if not sz else {"top": None, "left": sz, "bottom": None, "right": sz, "insideH": None, "insideV": None}
        out.append(case4(f"xcol/c14/lr{sz:02d}", "XCOL", {"widths": [9000], "ind": 0, "sz": sz, "compat": 14},
                         wrap(table4(xcol_rows(1), [9000], e)), compat=14))
    body = (para(["B001 before"], "tnr", 12, after=160) + para(["L001 left aligned"], "tnr", 12)
            + para(["L002 right aligned"], "tnr", 12, jc="right") + para(["AFTER line"], "tnr", 12))
    out.append(case4("xcol/body", "XCOL", {"widths": [], "body": True}, body))
    return out


def all_cases4():
    return fam_ind4() + fam_fill4() + fam_xcol4()


def read_lines4(pdf):
    """Every PDF text line whose first span starts with a token: [token, page, baseline, x0 (origin), x1 (bbox right of the line),
    visible]. Read without TEXT_CLIP; `visible` as in read_spans3."""
    import pymupdf
    clip_flag = getattr(pymupdf, "TEXT_CLIP", 64)
    out = []
    with pymupdf.open(pdf) as d:
        for pno, page in enumerate(d, start=1):
            found = {}
            for flags in (pymupdf.TEXTFLAGS_DICT & ~clip_flag, pymupdf.TEXTFLAGS_DICT | clip_flag):
                lines = []
                for block in page.get_text("dict", flags=flags)["blocks"]:
                    for line in block.get("lines", []):
                        spans = line.get("spans", [])
                        if not spans:
                            continue
                        m = TOKEN.match(" " + spans[0]["text"])
                        if m:
                            x1 = max(s["bbox"][2] for s in spans)
                            lines.append([m.group(1), pno, round(spans[0]["origin"][1], 4), round(spans[0]["origin"][0], 4), round(x1, 4)])
                found[flags & clip_flag] = lines
            visible = {(t, round(b, 2)) for t, _, b, *_ in found[clip_flag]}
            out += [x + [1 if (x[0], round(x[2], 2)) in visible else 0] for x in found[0]]
        pages = d.page_count
    return pages, out


def region_stats(page, rect, dpi=144):
    """Mean grey (0..255) and the share of dark pixels (< 110) inside `rect` (pt)."""
    import pymupdf
    pix = page.get_pixmap(clip=pymupdf.Rect(*rect), colorspace=pymupdf.csGRAY, dpi=dpi, alpha=False)
    s, stride, w, h = pix.samples, pix.stride, pix.width, pix.height
    vals = [s[y * stride + x] for y in range(h) for x in range(w)]
    return [round(sum(vals) / len(vals), 1), round(sum(1 for v in vals if v < 110) / len(vals), 4)]


def read_pdf4(pdf, case):
    import pymupdf
    pages, lines = read_lines4(pdf)
    drawings, clips, ink = [], [], {}
    with pymupdf.open(pdf) as d:
        for pno, page in enumerate(d, start=1):
            drawings.append([pno, drawings_of(page)])
            sc = set()
            for item in page.get_drawings(extended=True):
                if item.get("type") == "clip" and item.get("scissor") is not None:
                    r = item["scissor"]
                    sc.add((round(r.x0, 3), round(r.y0, 3), round(r.x1, 3), round(r.y1, 3)))
            clips.append([pno, sorted(sc)])
        page = d[0]
        if case.get("pixel") == "ind":  # ink columns across the page at each of the first four test lines (I001.. tokens)
            marked = [x for x in lines if x[1] == 1 and x[0].startswith("I")][:4]
            ink["cols"] = [[x[0], x[2], ink_cols(page, pymupdf.Rect(0, x[2] - 9.5, page.rect.width, x[2] + 2.5))] for x in marked]
        if case.get("pixel") == "fill":
            ink["regions"] = {k: region_stats(page, r) for k, r in case["regions"].items()}
    return pages, lines, drawings, clips, ink


def measure4(directory, out, only=None):
    import datetime
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases4()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # a new instance of our own; other Word windows are not touched
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases), "date": str(datetime.date.today()),
            "generator": "tests/word-oracle/layout_model_cases.py measure4", "file": os.path.basename(out),
            "lines": "[token, page, baseline, x0 origin, x1 line bbox right, visible], read without TEXT_CLIP",
            "ink": "IND: ink column runs (< 110/255, 288 dpi) across the page at each of the first four I-lines; FILL: per region"
                   " [mean grey, dark share] at 144 dpi"}
    records = []
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": "export: " + str(e)[:300]})
                print(c["id"], "EXPORT FAILED", flush=True)
                continue
            finally:
                doc.Close(SaveChanges=0)
            pages, lines, drawings, clips, ink = read_pdf4(pdf, c)
            records.append({"id": c["id"], "family": c["family"], "params": c["params"], "pages": pages, "lines": lines,
                            "drawings": drawings, "clips": clips, "ink": ink})
            print(c["id"], pages, len(lines), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    meta["errors"] = sum(1 for r in records if "error" in r)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def analyze4(path):
    meta, rows = load(path)
    print("meta", meta)
    errors = [r for r in rows if "error" in r]
    print("errors", len(errors), [(r["id"], r["error"][:80]) for r in errors])
    ok = lambda fam: [r for r in rows if r["family"] == fam and "error" not in r]
    shade = [round(int(SHADE4[i:i + 2], 16) / 255, 3) for i in (0, 2, 4)]

    print("\n== IND: per I-line (page 1): x0, x1, visible; shaded cell rects; clips; ink columns of the first lines")
    for r in ok("IND"):
        ls = [(t, round(b, 2), round(x0, 3), round(x1, 3), v) for t, pg, b, x0, x1, v in r["lines"] if pg == 1 and t.startswith("I")]
        cells = sorted({(x[0], x[2]) for pg, d in r["drawings"] if pg == 1 for x in d if x[4] == shade and x[2] - x[0] > 100})
        cl = sorted({(c[0], c[2]) for pg, c_ in r["clips"] if pg == 1 for c in c_ if c[3] - c[1] < 800})
        cols = [(t, [tuple(c) for c in cs][:3]) for t, b, cs in (r.get("ink") or {}).get("cols", [])]
        print(f"  {r['id']:26s} lines {ls[:7]} | cells {cells} clips {cl} | ink {cols[:2]}")

    print("\n== FILL: region [mean grey, dark share]; drawings with fills on page 1 (white rects?)")
    for r in ok("FILL"):
        fills = sorted({(tuple(x[4]) if x[4] else None) for pg, d in r["drawings"] if pg == 1 for x in d})
        white = [x[:4] for pg, d in r["drawings"] if pg == 1 for x in d if x[4] == [1.0, 1.0, 1.0]]
        print(f"  {r['id']:22s} {r['ink'].get('regions')} fills {fills} white rects {white[:4]}")

    print("\n== XCOL: shaded cell rects (x0, x1), border rects, R01 x0, R02 x1 (right aligned), per column")
    for r in ok("XCOL"):
        d1 = dict((pg, d) for pg, d in r["drawings"]).get(1, [])
        cells = sorted({(x[0], x[2]) for x in d1 if x[4] == shade and x[3] - x[1] > 10})
        borders = sorted({(x[0], x[2]) for x in d1 if x[4] == [0.0, 0.0, 0.0] and x[2] - x[0] < 10})
        toks = [(t, round(x0, 3), round(x1, 3)) for t, pg, b, x0, x1, v in r["lines"] if t not in ("B001", "AFTER")]
        cl = sorted({(c[0], c[2]) for pg, c_ in r["clips"] if pg == 1 for c in c_ if c[3] - c[1] < 800})
        print(f"  {r['id']:18s} cells {cells} vborders {borders} clips {cl} text {toks}")


# ---------------------------------------------------------------- fifth matrix (tables in headers, footers, notes, text boxes)
# docs/office/word-table-stories.md. The same three-row table goes into the body, a header, a footer, a footnote, an endnote and a
# text box, so each story's numbers are compared with the body's numbers of the same run.
NS5 = (W_NS + ' xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"'
       ' xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"'
       ' xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"')
RULES5 = {"auto": None, "atleast": ("atLeast", 600), "exact": ("exact", 600)}
EDGES5 = {"nil": (None, None, None), "b4": (4, 4, 4), "mix": (12, 4, 12)}
SHADE5 = "E0E0E0"
STORIES5 = ["body", "header", "footer", "footnote", "endnote", "textbox"]
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
CT = "application/vnd.openxmlformats-officedocument.wordprocessingml"


def story_table(rule, edges, width=9000):
    """R01C1 (one line), R02L001..R02L003 (three lines, shaded), R03C1 (one line); every row the rule `rule` (RULES5 key), the
    horizontal edges `edges` (EDGES5 key), no vertical edges, cell margins 0."""
    tr = trpr3(RULES5[rule])
    rows = [{"trpr": tr, "cells": [{"paras": [para([f"R01C1 {INK_TEXT}"], "tnr", 12)]}]},
            {"trpr": tr, "cells": [{"paras": [para([f"R02L{j:03d} {INK_TEXT}"], "tnr", 12) for j in (1, 2, 3)], "shade": SHADE5}]},
            {"trpr": tr, "cells": [{"paras": [para([f"R03C1 {INK_TEXT}"], "tnr", 12)]}]}]
    return table3(rows, [width], hedges(*EDGES5[edges]))


def story_framed(table_xml, first_items=None):
    """S001 (8 pt after, as B001 in the body families), the table, SAFTER (the story's last paragraph)."""
    return para(first_items or ["S001 before the table"], "tnr", 12, after=160) + table_xml + para(["SAFTER line"], "tnr", 12)


NOTE_REF = ('<w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:vertAlign w:val="superscript"/>'
            '</w:rPr><w:{kind}Ref/></w:r>')


def filler5(n=400):
    """n paragraphs P001.. of 1.5 pt text on exact 2 pt lines: the last one on page 1 gives the body bottom to 2 pt."""
    return "".join(exact_para(f"P{k:03d} f", 2, size=1.5) for k in range(1, n + 1))


def text_box5(content, x_pt, y_pt, w_pt, h_pt, autofit=False, n=1):
    """A wps text box placed from the page's top left corner, red 0.75 pt outline, no fill, default insets (7.2 / 3.6 pt)."""
    cx, cy, px, py = (int(v * PT) for v in (w_pt, h_pt, x_pt, y_pt))
    fit = "<a:spAutoFit/>" if autofit else "<a:noAutofit/>"
    return ('<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" '
            'simplePos="0" relativeHeight="2" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
            f'<wp:positionH relativeFrom="page"><wp:posOffset>{px}</wp:posOffset></wp:positionH>'
            f'<wp:positionV relativeFrom="page"><wp:posOffset>{py}</wp:posOffset></wp:positionV>'
            f'<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/>'
            f'<wp:docPr id="{n}" name="Text Box {n}"/><wp:cNvGraphicFramePr/>'
            '<a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp>'
            '<wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/>'
            f'<a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/>'
            '<a:ln w="9525"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:ln></wps:spPr>'
            f'<wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx>'
            '<wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t" anchorCtr="0">'
            f'{fit}</wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r>')


def vml_box5(content, x_pt, y_pt, w_pt, h_pt):
    """A VML rectangle with a v:textbox at the same place (red outline, default insets)."""
    style = (f"position:absolute;margin-left:{x_pt}pt;margin-top:{y_pt}pt;width:{w_pt}pt;height:{h_pt}pt;z-index:2;"
             "mso-position-horizontal-relative:page;mso-position-vertical-relative:page")
    return (f'<w:r><w:pict><v:rect id="vbox1" style="{style}" strokecolor="red" strokeweight=".75pt" filled="f">'
            f'<v:textbox inset="7.2pt,3.6pt,7.2pt,3.6pt"><w:txbxContent>{content}</w:txbxContent></v:textbox></v:rect></w:pict></w:r>')


def case5(cid, family, params, **parts):
    """parts: body, header, footer, footnote, endnote (story XML), hdr_distance (twips), ink (list of page rects to scan)."""
    c = case2(cid, family, params, parts.pop("body"), "tnr", 12)
    c.update(parts)
    return c


def write_docx5(path, case):
    """write_docx with header, footer, footnote and endnote parts. The section has 1 in margins, header and footer 708 twips."""
    font, size = case["font"], case["size"]
    hd = case.get("hdr_distance", 708)
    refs = ""
    rels = [f'<Relationship Id="rId1" Type="{REL}/styles" Target="styles.xml"/>',
            f'<Relationship Id="rId2" Type="{REL}/settings" Target="settings.xml"/>']
    types = ['<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>',
             '<Default Extension="xml" ContentType="application/xml"/>',
             f'<Override PartName="/word/document.xml" ContentType="{CT}.document.main+xml"/>',
             f'<Override PartName="/word/styles.xml" ContentType="{CT}.styles+xml"/>',
             f'<Override PartName="/word/settings.xml" ContentType="{CT}.settings+xml"/>']
    parts = {}
    sep = lambda kind: (f'<w:{kind} w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
                        f'<w:r><w:separator/></w:r></w:p></w:{kind}><w:{kind} w:type="continuationSeparator" w:id="0"><w:p>'
                        f'<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:{kind}>')
    for kind, tag, rid in (("header", "hdr", "rIdH"), ("footer", "ftr", "rIdF")):
        if case.get(kind):
            parts[f"word/{kind}1.xml"] = XML_HEAD + f"<w:{tag} {NS5}>{case[kind]}</w:{tag}>"
            rels.append(f'<Relationship Id="{rid}" Type="{REL}/{kind}" Target="{kind}1.xml"/>')
            types.append(f'<Override PartName="/word/{kind}1.xml" ContentType="{CT}.{kind}+xml"/>')
            refs += f'<w:{kind}Reference w:type="default" r:id="{rid}"/>'
    note_pr = ""
    for kind, rid in (("footnote", "rIdFn"), ("endnote", "rIdEn")):
        if case.get(kind):
            parts[f"word/{kind}s.xml"] = XML_HEAD + f'<w:{kind}s {NS5}>{sep(kind)}<w:{kind} w:id="1">{case[kind]}</w:{kind}></w:{kind}s>'
            rels.append(f'<Relationship Id="{rid}" Type="{REL}/{kind}s" Target="{kind}s.xml"/>')
            types.append(f'<Override PartName="/word/{kind}s.xml" ContentType="{CT}.{kind}s+xml"/>')
            note_pr += f'<w:{kind}Pr><w:{kind} w:id="-1"/><w:{kind} w:id="0"/></w:{kind}Pr>'
    sect = (f'<w:sectPr>{refs}<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" '
            f'w:left="1440" w:header="{hd}" w:footer="708" w:gutter="0"/></w:sectPr>')
    document = XML_HEAD + f'<w:document {NS5}><w:body>{case["body"]}{sect}</w:body></w:document>'
    settings = (XML_HEAD + f'<w:settings {W_NS}>{note_pr}<w:compat><w:compatSetting w:name="compatibilityMode" '
                'w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", XML_HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' + "".join(types) + "</Types>")
        z.writestr("_rels/.rels", XML_HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + "".join(rels) + "</Relationships>")
        z.writestr("word/document.xml", document)
        z.writestr("word/styles.xml", case.get("styles_xml") or styles_xml(font, size))
        z.writestr("word/settings.xml", settings)
        for name, data in parts.items():
            z.writestr(name, data)


def place5(story, content):
    """The parts of a case that puts `content` (S001, table, SAFTER) into `story`."""
    if story == "body":
        return {"body": content}
    if story == "header":
        return {"header": content, "body": para(["B001 body"], "tnr", 12) + para(["B002 body"], "tnr", 12)}
    if story == "footer":
        return {"footer": content, "body": filler5()}
    if story in ("footnote", "endnote"):
        first = [("raw", NOTE_REF.format(kind=story)), "S001 before the table"]
        note = content.replace(para(["S001 before the table"], "tnr", 12, after=160), para(first, "tnr", 12, after=160), 1)
        ref = f'<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:{story}Reference w:id="1"/></w:r>'
        body = para(["B001 body", ("raw", ref)], "tnr", 12) + para(["B002 body"], "tnr", 12)
        return {story: note, "body": body}
    if story == "textbox":
        return {"body": para(["B001 anchor", ("raw", text_box5(content, 72, 300, 300, 250))], "tnr", 12)}
    raise ValueError(story)


def fam_story5():
    """STORY: the table (3 rules x 3 edge sets) framed by S001 and SAFTER in each of six stories."""
    out = []
    for story in STORIES5:
        for rule in RULES5:
            for edges in EDGES5:
                width = 5400 if story == "textbox" else 9000
                content = story_framed(story_table(rule, edges, width))
                out.append(case5(f"story/{story}/{rule}/{edges}", "STORY", {"story": story, "rule": rule, "edges": edges}, **place5(story, content)))
    return out


def one_row5(rule, V, edges="nil", lines=1):
    tr = trpr3(None if rule == "auto" else (rule, int(round(V * 20))))
    cell = {"paras": [para([f"R01L{j:03d} {INK_TEXT}"], "tnr", 12) for j in range(1, lines + 1)], "shade": SHADE5}
    return table3([{"trpr": tr, "cells": [cell]}], [9000], hedges(*EDGES5[edges]))


def fam_hht5():
    """HHT: a header or footer that is one table row and an empty paragraph (Word ends every story with a paragraph). Where the
    body starts (header) or ends (footer) as the row grows through the top (bottom) margin: block = distance + row + last paragraph."""
    out = []
    body = para(["B001 body"], "tnr", 12) + para(["B002 body"], "tnr", 12)
    empty = "<w:p/>"
    tiny = '<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="40" w:lineRule="exact"/></w:pPr></w:p>'
    specs = [("exact", 10, "nil", empty), ("exact", 20, "nil", empty), ("exact", 24, "nil", empty), ("exact", 30, "nil", empty),
             ("exact", 40, "nil", empty), ("exact", 30, "b4", empty), ("exact", 30, "mix", empty), ("atLeast", 30, "nil", empty),
             ("auto", 0, "nil", empty), ("exact", 30, "nil", tiny), ("exact", 30, "nil", "")]
    for rule, V, edges, last in specs:
        name = {empty: "empty", tiny: "exact2pt", "": "none"}[last]
        table = one_row5(rule, V, edges)
        out.append(case5(f"hht/header/{rule}{V:02d}/{edges}/{name}", "HHT", {"edge": "header", "rule": rule, "V": V, "edges": edges, "last": name},
                         header=table + last, body=body))
    for rule, V in (("exact", 10), ("exact", 40), ("auto", 0)):
        out.append(case5(f"hht/footer/{rule}{V:02d}/nil/empty", "HHT", {"edge": "footer", "rule": rule, "V": V, "edges": "nil", "last": "empty"},
                         footer=one_row5(rule, V) + empty, body=filler5()))
    # The header's exact row holds three lines: is it clipped at V in the header too, and does the body start below V?
    out.append(case5("hht/header/exact30/nil/empty/k3", "HHT", {"edge": "header", "rule": "exact", "V": 30, "edges": "nil", "last": "empty", "lines": 3},
                     header=one_row5("exact", 30, "nil", 3) + empty, body=body))
    return out


def fam_tbx5():
    """TBX: a text box smaller than its table (300 x 40 pt), without and with spAutoFit; and the VML text box."""
    out = []
    for rule in ("auto", "exact"):
        content = story_framed(story_table(rule, "b4", 5400))
        out.append(case5(f"tbx/small/{rule}/b4", "TBX", {"box": "wps 300x40", "rule": rule, "edges": "b4"},
                         body=para(["B001 anchor", ("raw", text_box5(content, 72, 300, 300, 40))], "tnr", 12), ink=[[72, 290, 372, 520]]))
    content = story_framed(story_table("auto", "b4", 5400))
    out.append(case5("tbx/autofit/auto/b4", "TBX", {"box": "wps 300x40 spAutoFit", "rule": "auto", "edges": "b4"},
                     body=para(["B001 anchor", ("raw", text_box5(content, 72, 300, 300, 40, autofit=True))], "tnr", 12), ink=[[72, 290, 372, 520]]))
    for rule in ("auto", "exact"):
        content = story_framed(story_table(rule, "b4", 5400))
        out.append(case5(f"tbx/vml/{rule}/b4", "TBX", {"box": "vml 300x250", "rule": rule, "edges": "b4"},
                         body=para(["B001 anchor", ("raw", vml_box5(content, 72, 300, 300, 250))], "tnr", 12)))
    content = story_framed(story_table("exact", "b4", 5400))
    out.append(case5("tbx/vmlsmall/exact/b4", "TBX", {"box": "vml 300x40", "rule": "exact", "edges": "b4"},
                     body=para(["B001 anchor", ("raw", vml_box5(content, 72, 300, 300, 40))], "tnr", 12), ink=[[72, 290, 372, 520]]))
    return out


def all_cases5():
    return fam_story5() + fam_hht5() + fam_tbx5()


def read_pdf5(pdf, case):
    import pymupdf
    pages, lines = read_lines4(pdf)
    _, spans = read_spans3(pdf)
    drawings, clips, ink = [], [], {}
    with pymupdf.open(pdf) as d:
        for pno, page in enumerate(d, start=1):
            drawings.append([pno, drawings_of(page)])
            sc = set()
            for item in page.get_drawings(extended=True):
                if item.get("type") == "clip" and item.get("scissor") is not None:
                    r = item["scissor"]
                    sc.add((round(r.x0, 3), round(r.y0, 3), round(r.x1, 3), round(r.y1, 3)))
            clips.append([pno, sorted(sc)])
        shade = [round(int(SHADE5[i:i + 2], 16) / 255, 3) for i in (0, 2, 4)]
        for pno, page in enumerate(d, start=1):
            shades = [x for x in drawings[pno - 1][1] if x[4] == shade and x[3] - x[1] > 5 and x[2] - x[0] > 100]
            if shades:
                x0, y0, x1, y1, _ = max(shades, key=lambda x: (x[3] - x[1]) * (x[2] - x[0]))
                band = pymupdf.Rect(x0 + 1, max(0, y0 - 32), x1 - 1, min(page.rect.height, y1 + 32))
                ink.setdefault("shade", []).append([pno, [x0, y0, x1, y1], ink_rows(page, band)])
        for rect in case.get("ink", []):
            ink.setdefault("rects", []).append([rect, ink_rows(d[0], pymupdf.Rect(*rect))])
    return pages, lines, spans, drawings, clips, ink


def measure5(directory, out, only=None):
    import datetime
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases5()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # a new instance of our own; other Word windows are not touched
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases), "date": str(datetime.date.today()),
            "generator": "tests/word-oracle/layout_model_cases.py measure5", "file": os.path.basename(out),
            "lines": "[token, page, baseline, x0 origin, x1 line bbox right, visible], read without TEXT_CLIP",
            "spans": "[token, page, baseline, x, font, size, visible] of every span that starts with a token (a note's first line"
                     " starts with its reference mark, so its token is not the line's first span)",
            "ink": "shade: per page [page, E0E0E0 rect, ink row runs (< 110/255, 288 dpi) in the rect's x range from 32 pt above to"
                   " 32 pt below]; rects: [rect, ink row runs] on page 1"}
    records = []
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx5(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": "export: " + str(e)[:300]})
                print(c["id"], "EXPORT FAILED", flush=True)
                continue
            finally:
                doc.Close(SaveChanges=0)
            pages, lines, spans, drawings, clips, ink = read_pdf5(pdf, c)
            records.append({"id": c["id"], "family": c["family"], "params": c["params"], "pages": pages, "lines": lines,
                            "spans": spans, "drawings": drawings, "clips": clips, "ink": ink})
            print(c["id"], pages, len(lines), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    meta["errors"] = sum(1 for r in records if "error" in r)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def _y5(r, tok, page=1):
    for t, pg, b, x0, x1, v in r["lines"]:
        if t == tok and pg == page:
            return b
    for t, pg, b, *_ in r.get("spans", []):  # a note's first line starts with its mark
        if t == tok and pg == page:
            return b
    return None


def _vis5(r, tok, page=1):
    return next((v for t, pg, b, x0, x1, v in r["lines"] if t == tok and pg == page), None)


def _rnd(v, n=2):
    return None if v is None else round(v, n)


def story_numbers(r):
    """S001, R01C1, R02L001, R02L003, R03C1, SAFTER baselines (page 1) and the steps lead, p12, p23, tail."""
    ys = {t: _y5(r, t) for t in ("S001", "R01C1", "R02L001", "R02L003", "R03C1", "SAFTER")}
    d = lambda a, b: None if ys[a] is None or ys[b] is None else round(ys[b] - ys[a], 2)
    return ys, {"lead": d("S001", "R01C1"), "p12": d("R01C1", "R02L001"), "p23": d("R02L001", "R03C1"), "tail": d("R03C1", "SAFTER")}


def analyze5(path):
    meta, rows = load(path)
    print("meta", meta)
    errors = [r for r in rows if "error" in r]
    print("errors", len(errors), [(r["id"], r["error"][:80]) for r in errors])
    ok = lambda fam: [r for r in rows if r["family"] == fam and "error" not in r]
    black = [0.0, 0.0, 0.0]

    print("\n== STORY: steps (pt) per story; delta to the body case of the same rule and edges; R02 shade, clips over it, ink")
    body = {(r["params"]["rule"], r["params"]["edges"]): story_numbers(r)[1] for r in ok("STORY") if r["params"]["story"] == "body"}
    for r in ok("STORY"):
        p = r["params"]
        ys, st = story_numbers(r)
        ref = body.get((p["rule"], p["edges"]), {})
        delta = {k: (None if st[k] is None or ref.get(k) is None else round(st[k] - ref[k], 2)) for k in st}
        sh = (r["ink"].get("shade") or [[None, None, []]])[0]
        rect = sh[1]
        cl = []
        if rect:
            cl = sorted({tuple(c) for pg, cs in r["clips"] if pg == sh[0] for c in cs
                         if c[1] < rect[3] + 40 and c[3] > rect[1] - 40 and c[3] - c[1] < 300})
        rel = lambda v: None if v is None or not rect else round(v - rect[1], 2)
        inks = [(rel(a), rel(b)) for a, b in sh[2]] if rect else []
        print(f"  {r['id']:32s} pages {r['pages']} y S001 {_rnd(ys['S001'])} R01 {_rnd(ys['R01C1'])} R02L3 {_rnd(ys['R02L003'])}"
              f"(vis {_vis5(r, 'R02L003')}) SAFTER {_rnd(ys['SAFTER'])} | {st} | d {delta}")
        print(f"      shade {rect} h {None if not rect else round(rect[3] - rect[1], 2)} clips {cl} ink(rel shade top) {inks}")

    print("\n== STORY header/footer/notes: where the body starts or ends, and story anchors")
    for r in ok("STORY"):
        p = r["params"]
        ys, st = story_numbers(r)
        if p["story"] == "header":
            b = _y5(r, "B001")
            print(f"  {r['id']:32s} B001 {b} body top {None if b is None else round(b - 11.16, 2)} SAFTER bottom {_rnd(ys['SAFTER'] and ys['SAFTER'] + 2.64)}"
                  f" S001 top {_rnd(ys['S001'] and ys['S001'] - 11.16)}")
        elif p["story"] == "footer":
            last = max((b for t, pg, b, *_ in r["lines"] if pg == 1 and t.startswith("P")), default=None)
            lastt = max((t for t, pg, b, *_ in r["lines"] if pg == 1 and t.startswith("P")), default=None)
            print(f"  {r['id']:32s} last body line {lastt} baseline {last} (line bottom {None if last is None else round(last + 0.4, 2)})"
                  f" S001 top {_rnd(ys['S001'] and ys['S001'] - 11.16)} SAFTER bottom {_rnd(ys['SAFTER'] and ys['SAFTER'] + 2.64)}")
        elif p["story"] in ("footnote", "endnote"):
            hl = sorted({tuple(x[:4]) for pg, ds in r["drawings"] if pg == 1 for x in ds if x[4] == black and x[3] - x[1] < 2 and 100 < x[2] - x[0] < 200})
            print(f"  {r['id']:32s} B001 {_y5(r, 'B001')} B002 {_y5(r, 'B002')} sep {hl} S001 {_rnd(ys['S001'])} SAFTER {_rnd(ys['SAFTER'])}"
                  f" SAFTER bottom {_rnd(ys['SAFTER'] and ys['SAFTER'] + 2.64)}")
        elif p["story"] == "textbox":
            red = sorted({tuple(x[:4]) for pg, ds in r["drawings"] if pg == 1 for x in ds if x[4] == [1.0, 0.0, 0.0]})
            boxclips = sorted({tuple(c) for pg, cs in r["clips"] if pg == 1 for c in cs if c[3] - c[1] > 100})
            print(f"  {r['id']:32s} S001 {_rnd(ys['S001'])} (top {_rnd(ys['S001'] and ys['S001'] - 11.16)}) red {red[:2]} big clips {boxclips}")

    print("\n== HHT: one-row header/footer; body top (B001 - 11.16) or last body line; row shade; clips")
    for r in ok("HHT"):
        p = r["params"]
        sh = (r["ink"].get("shade") or [[None, None, []]])[0]
        rect = sh[1]
        b = _y5(r, "B001")
        r1 = _y5(r, "R01L001")
        lastp = max(((b_, t) for t, pg, b_, *_ in r["lines"] if pg == 1 and t.startswith("P")), default=None)
        cl = sorted({tuple(c) for pg, cs in r["clips"] if pg == 1 for c in cs if rect and c[1] < rect[3] + 40 and c[3] > rect[1] - 40 and c[3] - c[1] < 300})
        inks = [(round(a - rect[1], 2), round(c - rect[1], 2)) for a, c in sh[2]] if rect else []
        extra = f"B001 {b} body top {None if b is None else round(b - 11.16, 2)}" if p["edge"] == "header" else f"last P {lastp}"
        print(f"  {r['id']:36s} R01L001 {r1} R01L003 {_y5(r, 'R01L003')}(vis {_vis5(r, 'R01L003')}) shade {rect} {extra} clips {cl} ink {inks}")

    print("\n== TBX: text box smaller than the table, VML box: S001, rows, red outline, clips, ink rows of the scan rect")
    for r in ok("TBX"):
        ys, st = story_numbers(r)
        red = sorted({tuple(x[:4]) for pg, ds in r["drawings"] if pg == 1 for x in ds if x[4] == [1.0, 0.0, 0.0]})
        strokes = sorted({tuple(x[:4]) for pg, ds in r["drawings"] if pg == 1 for x in ds if x[4] is None})
        cls = sorted({tuple(c) for pg, cs in r["clips"] if pg == 1 for c in cs if c[3] - c[1] < 700})
        print(f"  {r['id']:26s} {dict((k, _rnd(v)) for k, v in ys.items())} vis R02L003 {_vis5(r, 'R02L003')} SAFTER {_vis5(r, 'SAFTER')} | {st}")
        print(f"      red {red[:4]} unfilled {strokes[:4]} clips {cls} ink {r['ink'].get('rects')}")


# ---------------------------------------------------------------- sixth matrix (empty paragraphs, the paragraph mark)
# docs/office/word-layout-model.md §4.7. An empty paragraph has no text to read: its height is the step it adds between the
# token lines around it (B001 above, AFTER below) against the same case without it (`ref`). Every token paragraph carries a
# TNR 12 pt mark, so only the paragraph under test has another mark.
BIG_STYLES6 = ('<w:style w:type="paragraph" w:styleId="Big"><w:name w:val="Big"/><w:basedOn w:val="Normal"/>'
               '<w:rPr><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr></w:style>'
               '<w:style w:type="character" w:styleId="BigChar"><w:name w:val="Big Char"/>'
               '<w:rPr><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr></w:style>'
               '<w:style w:type="table" w:styleId="BigTable"><w:name w:val="Big Table"/><w:basedOn w:val="TableNormal"/>'
               '<w:rPr><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr><w:tblPr/></w:style>')
DEFAULTS6 = {  # docDefaults rFonts and size (pt); lang en-US / ko-KR as styles_xml
    "tnr12": ('<w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/>', 12),
    "cal11": ('<w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/>', 11),
    "mal10": ('<w:rFonts w:ascii="Malgun Gothic" w:hAnsi="Malgun Gothic" w:eastAsia="Malgun Gothic" w:cs="Malgun Gothic"/>', 10),
    "calmal10": ('<w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Malgun Gothic" w:cs="Calibri"/>', 10),
}


def styles6(defaults="tnr12"):
    fonts, size = DEFAULTS6[defaults]
    return (XML_HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr>{fonts}'
            f'<w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/><w:lang w:val="en-US" w:eastAsia="ko-KR"/></w:rPr></w:rPrDefault>'
            '<w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault>'
            '</w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
            '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/>'
            '<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
            '<w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>' + BIG_STYLES6 + '</w:styles>')


def mark6(font="tnr", ea=None, size=12, hint=None, rstyle=None, extra=""):
    """A paragraph mark's w:rPr: rStyle, rFonts (ascii/hAnsi/cs `font`, eastAsia `ea` or `font`, w:hint), `extra` (w:vanish,
    w:position), size (pt). `font` None writes no rFonts, `size` None no w:sz."""
    fonts = ""
    if font:
        f, e = FONTS[font], FONTS[ea or font]
        fonts = f'<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{e}" w:cs="{f}"' + (f' w:hint="{hint}"' if hint else "") + "/>"
    sz = f'<w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/>' if size else ""
    return "<w:rPr>" + (f'<w:rStyle w:val="{rstyle}"/>' if rstyle else "") + fonts + extra + sz + "</w:rPr>"


MARK_TNR12 = mark6()


def p6(text=None, mark=MARK_TNR12, pstyle=None, spacing=None, br=None):
    """A paragraph: `text` as a TNR 12 pt run (and a second line `br` after a w:br), the mark `mark` ("" none), w:pStyle,
    w:spacing attributes (`spacing`, e.g. 'w:line="360" w:lineRule="auto"'). `text` None is an empty paragraph."""
    ppr = ((f'<w:pStyle w:val="{pstyle}"/>' if pstyle else "") + (f'<w:spacing w:before="0" w:after="0" {spacing}/>' if spacing else "")
           + mark)
    runs = "" if text is None else run(("t", text), "tnr", 12)
    if br:
        runs += "<w:r><w:br/></w:r>" + run(("t", br), "tnr", 12)
    return "<w:p>" + (f"<w:pPr>{ppr}</w:pPr>" if ppr else "") + runs + "</w:p>"


def framed6(test):
    return p6("B001 before") + test + p6("AFTER line")


def case6(cid, family, params, body, defaults="tnr12", **parts):
    c = case5(cid, family, params, body=body, **parts)
    c["styles_xml"] = styles6(defaults)
    return c


def cell_table6(test_paras, style=None):
    """Three auto rows of one 9000 twip cell, no borders, margins 0: R01C1, the cell under test, R03C1."""
    rows = [{"cells": [{"paras": [p6("R01C1 text")]}]}, {"cells": [{"paras": test_paras}]}, {"cells": [{"paras": [p6("R03C1 text")]}]}]
    return table3(rows, [9000], hedges(None, None, None), style=style)


def fam_emp6():
    """EMP: one empty paragraph between B001 and AFTER, by the source of its mark's font and size; MARK: a text line whose mark is
    larger or smaller than its text; CELL: an empty cell paragraph in an auto row; HDR: a header's last empty paragraph."""
    out = []
    empties = [
        ("ref", ""),
        ("plain", "<w:p/>"),
        ("plain3", "<w:p/><w:p/><w:p/>"),
        ("sz24", p6(mark=mark6(size=24))),
        ("sz8", p6(mark=mark6(size=8))),
        ("cal11", p6(mark=mark6("cal", size=11))),
        ("mal12", p6(mark=mark6("mal", size=12))),
        ("ea_mal12", p6(mark=mark6("tnr", ea="mal", size=12))),
        ("ea_mal12_hint", p6(mark=mark6("tnr", ea="mal", size=12, hint="eastAsia"))),
        ("pstyle20", p6(mark="", pstyle="Big")),
        ("pstyle20_mark8", p6(mark=mark6(font=None, size=8), pstyle="Big")),
        ("rstyle20", p6(mark=mark6(font=None, size=None, rstyle="BigChar"))),
        ("m150", p6(mark="", spacing='w:line="360" w:lineRule="auto"')),
        ("m150_sz24", p6(mark=mark6(size=24), spacing='w:line="360" w:lineRule="auto"')),
        ("atleast10_sz24", p6(mark=mark6(size=24), spacing='w:line="200" w:lineRule="atLeast"')),
        ("exact20_sz24", p6(mark=mark6(size=24), spacing='w:line="400" w:lineRule="exact"')),
        ("pos6", p6(mark=mark6(extra='<w:position w:val="12"/>'))),
        ("vanish", p6(mark=mark6(extra="<w:vanish/>"))),
    ]
    for name, test in empties:
        out.append(case6(f"emp/{name}", "EMP", {"test": name}, framed6(test)))
    for defaults in ("cal11", "mal10", "calmal10"):
        for name, test in (("ref", ""), ("plain", "<w:p/>")):
            out.append(case6(f"emp/def_{defaults}/{name}", "EMP", {"test": name, "defaults": defaults}, framed6(test), defaults=defaults))
    marks = [
        ("ref", p6("L001 text")),
        ("big24", p6("L001 text", mark=mark6(size=24))),
        ("big24_2lines", p6("L001 text", mark=mark6(size=24), br="L002 text")),
        ("small8", p6("L001 text", mark=mark6(size=8))),
        ("mal12", p6("L001 text", mark=mark6("mal", size=12))),
    ]
    for name, test in marks:
        out.append(case6(f"mark/{name}", "MARK", {"test": name}, framed6(test)))
    cells = [
        ("ref", [p6("R02C1 text")], None),
        ("plain", ["<w:p/>"], None),
        ("sz24", [p6(mark=mark6(size=24))], None),
        ("tstyle20", ["<w:p/>"], "BigTable"),
        ("text_mark24", [p6("R02C1 text", mark=mark6(size=24))], None),
    ]
    for name, paras, style in cells:
        out.append(case6(f"cell/{name}", "CELL", {"test": name, "table_style": style}, framed6(cell_table6(paras, style))))
    body = p6("B001 body") + p6("B002 body")
    for name, last in (("sz24", p6(mark=mark6(size=24))), ("pstyle20", p6(mark="", pstyle="Big"))):
        out.append(case6(f"hdr/{name}", "HDR6", {"test": name}, body, header=one_row5("exact", 30) + last))
    return out


def measure6(directory, out, only=None):
    import datetime
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = fam_emp6()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # a new instance of our own; other Word windows are not touched
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases), "date": str(datetime.date.today()),
            "generator": "tests/word-oracle/layout_model_cases.py measure6", "file": os.path.basename(out),
            "lines": "[token, page, baseline, x0 origin, x1 line bbox right, visible], read without TEXT_CLIP"}
    records = []
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx5(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": "export: " + str(e)[:300]})
                print(c["id"], "EXPORT FAILED", flush=True)
                continue
            finally:
                doc.Close(SaveChanges=0)
            pages, lines = read_lines4(pdf)
            records.append({"id": c["id"], "family": c["family"], "params": c["params"], "pages": pages, "lines": lines})
            print(c["id"], pages, len(lines), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    meta["errors"] = sum(1 for r in records if "error" in r)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def analyze6(path):
    """Per case: the token baselines and the step the paragraph under test adds against its family's `ref` (same defaults)."""
    meta, rows = load(path)
    print("meta", meta)
    errors = [r for r in rows if "error" in r]
    print("errors", len(errors), [(r["id"], r["error"][:80]) for r in errors])
    ok = [r for r in rows if "error" not in r]
    ys = lambda r: {t: round(b, 2) for t, pg, b, *_ in r["lines"] if pg == 1}
    refs = {}
    for r in ok:
        if r["params"].get("test") == "ref":
            refs[(r["family"], r["params"].get("defaults"))] = ys(r)
    for r in ok:
        y = ys(r)
        ref = refs.get((r["family"], r["params"].get("defaults")), {})
        first, last = ("B001", "AFTER") if r["family"] != "HDR6" else (None, "B001")
        step = None if first is None or last not in y or first not in y else round(y[last] - y[first], 2)
        ref_step = None if first is None or last not in ref else round(ref[last] - ref[first], 2)
        added = None if step is None or ref_step is None else round(step - ref_step, 2)
        print(f"  {r['id']:28s} {y}  step {step} added {added}")


# ---------------------------------------------------------------- seventh matrix (compatibility modes, table-style shading, page colour)
# docs/office/word-layout-model.md §4.8-4.10. COMPAT: the same table-x, line, row and empty-paragraph documents under seven settings
# (no settings part, settings without w:compat, an empty w:compat, compatibilityMode 11, 12, 14, 15); Word's own CompatibilityMode
# of each opened file is recorded. TSHD: which table-style w:shd fills a cell (conditional formats, w:tblLook forms, band sizes,
# precedence, direct cell w:shd), read from the PDF fill rectangles and the RGB of each cell. PAGE: w:background with and without
# w:displayBackgroundShape, its drawing order, and what lies over it. The first record's meta also holds what Word writes for a new
# blank document (Documents.Add, SaveAs2) and for a table it inserts.
COMPAT_MODES7 = ["nosettings", "nocompat", "compat_empty", "c11", "c12", "c14", "c15"]
TSHD_COLORS = {"base": "D9D9D9", "wholeTable": "EEEEEE", "band1Horz": "FFC0C0", "band2Horz": "C0FFC0", "band1Vert": "C0C0FF",
               "band2Vert": "FFFFC0", "firstRow": "FF0000", "lastRow": "00FF00", "firstCol": "0000FF", "lastCol": "FF00FF",
               "nwCell": "000080", "neCell": "008000", "swCell": "800000", "seCell": "808000"}
TSHD_LOOKS = {
    "all": '<w:tblLook w:firstRow="1" w:lastRow="1" w:firstColumn="1" w:lastColumn="1" w:noHBand="0" w:noVBand="0"/>',
    "v04A0": '<w:tblLook w:val="04A0"/>',
    "a04A0": '<w:tblLook w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/>',
    "absent": "",
    "v0000": '<w:tblLook w:val="0000"/>',
    "off": '<w:tblLook w:firstRow="0" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="1" w:noVBand="1"/>',
    "lastonly": '<w:tblLook w:firstRow="0" w:lastRow="1" w:firstColumn="0" w:lastColumn="1" w:noHBand="0" w:noVBand="0"/>',
    "conflict": '<w:tblLook w:val="04A0" w:firstRow="0"/>',
    "v01E0": '<w:tblLook w:val="01E0"/>',
    "frfc_bands": '<w:tblLook w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="0"/>',
    "fr_bands": '<w:tblLook w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="0" w:noVBand="0"/>',
    "hb_only": '<w:tblLook w:firstRow="0" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/>',
    "fr_hb": '<w:tblLook w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/>',
    "attr_fr1": '<w:tblLook w:firstRow="1"/>',
    "attr_fr0": '<w:tblLook w:firstRow="0"/>',
}
TSHD_W, TSHD_H = 2250, 600  # cell width and exact row height (twips): 112.5 x 30 pt


def settings7(mode, extra=""):
    """The settings part for a COMPAT mode (None: no part). `extra` goes first (w:displayBackgroundShape)."""
    if mode == "nosettings":
        return None
    compat = {"nocompat": "", "compat_empty": "<w:compat/>"}.get(mode)
    if compat is None:
        compat = ('<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
                  f'w:val="{int(mode[1:])}"/></w:compat>')
    return XML_HEAD + f'<w:settings {W_NS}>{extra}<w:defaultTabStop w:val="720"/>{compat}</w:settings>'


def write_docx7(path, c):
    """A package with styles, an optional settings part (`settings` None: none), an optional default header, w:background
    (`doc_pre`) and the picture part."""
    rels = [f'<Relationship Id="rId1" Type="{REL}/styles" Target="styles.xml"/>']
    types = ['<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>',
             '<Default Extension="xml" ContentType="application/xml"/>',
             f'<Override PartName="/word/document.xml" ContentType="{CT}.document.main+xml"/>',
             f'<Override PartName="/word/styles.xml" ContentType="{CT}.styles+xml"/>']
    parts = {"word/styles.xml": c.get("styles_xml") or styles_xml("tnr", 12, c.get("styles_extra", ""))}
    if c.get("settings") is not None:
        rels.append(f'<Relationship Id="rId2" Type="{REL}/settings" Target="settings.xml"/>')
        types.append(f'<Override PartName="/word/settings.xml" ContentType="{CT}.settings+xml"/>')
        parts["word/settings.xml"] = c["settings"]
    refs = ""
    if c.get("header"):
        parts["word/header1.xml"] = XML_HEAD + f"<w:hdr {NS5}>{c['header']}</w:hdr>"
        rels.append(f'<Relationship Id="rIdH" Type="{REL}/header" Target="header1.xml"/>')
        types.append(f'<Override PartName="/word/header1.xml" ContentType="{CT}.header+xml"/>')
        refs = '<w:headerReference w:type="default" r:id="rIdH"/>'
    if c.get("picture"):
        rels.append(f'<Relationship Id="rIdImg1" Type="{REL}/image" Target="media/image1.png"/>')
        types.append('<Default Extension="png" ContentType="image/png"/>')
        parts["word/media/image1.png"] = png_bytes(value=c.get("png_value", 0x20))
    sect = (f'<w:sectPr>{refs}<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" '
            'w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>')
    parts["word/document.xml"] = XML_HEAD + f'<w:document {NS5}>{c.get("doc_pre", "")}<w:body>{c["body"]}{sect}</w:body></w:document>'
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", XML_HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' + "".join(types) + "</Types>")
        z.writestr("_rels/.rels", XML_HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + "".join(rels) + "</Relationships>")
        for name, data in parts.items():
            z.writestr(name, data)


def case7(cid, family, params, body, settings, **extra):
    c = {"id": cid, "family": family, "params": params, "body": body, "settings": settings}
    c.update(extra)
    return c


def compat_bodies7():
    """COMPAT tests: name -> body. Table x as XCOL (shaded cells, R02 right aligned), lines of six rules, a bordered table of
    auto / atLeast / exact rows with 5 pt cell margins, and empty paragraphs."""
    wrap = lambda t: para(["B001 before"], "tnr", 12, after=160) + t + para(["AFTER line"], "tnr", 12)
    lr = lambda sz: {"top": None, "left": sz, "bottom": None, "right": sz, "insideH": None, "insideV": None}
    shade = f'<w:shd w:val="clear" w:color="auto" w:fill="{SHADE4}"/>'
    mar_rows = [{"cells": [{"paras": [para(["R01C1 left"], "tnr", 12)], "shd_xml": shade + '<w:tcMar><w:left w:w="216" w:type="dxa"/></w:tcMar>'}]},
                {"cells": [{"paras": [para(["R02C1 left"], "tnr", 12)], "shade": SHADE4}]},
                {"cells": [{"paras": [para(["R03C1 right"], "tnr", 12, jc="right")], "shade": SHADE4}]}]
    lines = ""
    for tok, font, size, line, rule, text in (("L", "tnr", 12, 240, "auto", "sample line text"), ("C", "cal", 11, 259, "auto", "sample line text"),
                                              ("M", "mal", 12, 240, "auto", SAMPLE["ko"]), ("A", "tnr", 12, 200, "atLeast", "sample line text"),
                                              ("P", "tnr", 12, 360, "auto", "sample line text"), ("X", "tnr", 12, 300, "exact", "sample line text")):
        lines += "".join(para([f"{tok}{k:03d} {text}"], font, size, line=line, rule=rule) for k in range(1, 6))
    trow_rows = [{"trpr": trpr3(rule), "cells": [{"paras": [para([f"R{r:02d}C1 {SAMPLE['la']}"], "tnr", 12)]}]}
                 for r, rule in enumerate([None, None, ("atLeast", 600), ("exact", 600), None], start=1)]
    emp = (para(["B001 before"], "tnr", 12) + "<w:p/>" + para(["B002 after empty"], "tnr", 12) + p6(mark=mark6(size=24))
           + para(["B003 after mark24"], "tnr", 12) + para(["AFTER line"], "tnr", 12))
    return {
        "lr00": wrap(table4(xcol_rows(1), [9000])),
        "lr04": wrap(table4(xcol_rows(1), [9000], lr(4))),
        "lr12": wrap(table4(xcol_rows(1), [9000], lr(12))),
        "ind360": wrap(table4(xcol_rows(1), [4500], ind=360)),
        "mar216": wrap(table4(mar_rows, [9000])),
        "lines": lines + para(["AFTER line"], "tnr", 12),
        "trow": framed(table3(trow_rows, [9000], hedges(4, 4, 4), mar=(100, 100))),
        "emp": emp,
    }


def fam_compat7():
    out = []
    for mode in COMPAT_MODES7:
        for name, body in compat_bodies7().items():
            out.append(case7(f"compat/{mode}/{name}", "COMPAT", {"mode": mode, "test": name}, body, settings7(mode)))
    return out


def shd7(fill, val="clear", color="auto"):
    return f'<w:shd w:val="{val}" w:color="{color}"' + (f' w:fill="{fill}"' if fill is not None else "") + "/>"


def tstyle7(sid, base=None, conds=None, rowband=None, colband=None, based_on="TableNormal"):
    """A table style: whole-style w:tcPr/w:shd `base`, and w:tblStylePr `conds` (type -> w:shd xml)."""
    bands = (f'<w:tblStyleRowBandSize w:val="{rowband}"/>' if rowband else "") + (f'<w:tblStyleColBandSize w:val="{colband}"/>' if colband else "")
    s = (f'<w:style w:type="table" w:styleId="{sid}"><w:name w:val="{sid}"/>' + (f'<w:basedOn w:val="{based_on}"/>' if based_on else "")
         + f"<w:tblPr>{bands}</w:tblPr>" + (f"<w:tcPr>{base}</w:tcPr>" if base else ""))
    for name, shd in (conds or {}).items():
        s += f'<w:tblStylePr w:type="{name}"><w:tcPr>{shd}</w:tcPr></w:tblStylePr>'
    return s + "</w:style>"


ALL_CONDS7 = {k: shd7(v) for k, v in TSHD_COLORS.items() if k != "base"}
TSHD_STYLES = (
    tstyle7("AllCond", shd7(TSHD_COLORS["base"]), ALL_CONDS7)
    + tstyle7("NoCorner", shd7(TSHD_COLORS["base"]), {k: v for k, v in ALL_CONDS7.items() if not k.endswith("Cell") and k != "wholeTable"})
    + tstyle7("Band2", None, {k: ALL_CONDS7[k] for k in ("band1Horz", "band2Horz", "band1Vert", "band2Vert", "firstRow", "firstCol")}, 2, 2)
    + tstyle7("WholeVsBase", shd7(TSHD_COLORS["base"]), {"wholeTable": ALL_CONDS7["wholeTable"]})
    + tstyle7("Derived", None, {"firstRow": shd7("00FFFF")}, based_on="AllCond")
    + tstyle7("CondAuto", shd7(TSHD_COLORS["base"]), {"firstRow": shd7("auto"), "band1Horz": '<w:shd w:val="nil"/>', "band2Horz": ALL_CONDS7["band2Horz"]})
    + tstyle7("Pattern", None, {"firstRow": shd7("auto", "solid", "00FFFF"), "band1Horz": shd7("FFFFFF", "pct50", "000000"),
                                "band2Horz": shd7("C0FFC0", "clear", "FF0000")}, 1, 1)
    + tstyle7("NoBaseH", None, {k: v for k, v in ALL_CONDS7.items() if k not in ("wholeTable", "band1Vert", "band2Vert")})
    + tstyle7("NoBaseH1", None, {k: v for k, v in ALL_CONDS7.items() if k not in ("wholeTable", "band1Vert", "band2Vert")}, 1, 1)
    + tstyle7("NoBaseHV", None, {k: v for k, v in ALL_CONDS7.items() if k != "wholeTable"}, 1, 1)
    + tstyle7("WholeBand1", None, {"wholeTable": ALL_CONDS7["wholeTable"], "band1Horz": ALL_CONDS7["band1Horz"]}, 1, 1)
    + tstyle7("BaseBand1", shd7(TSHD_COLORS["base"]), {"band1Horz": ALL_CONDS7["band1Horz"], "band1Vert": ALL_CONDS7["band1Vert"]}, 1, 1)
    + tstyle7("NoBaseH2", None, {k: ALL_CONDS7[k] for k in ("band1Horz", "band2Horz", "firstRow")}, rowband=2))


def tshd_table(style, look, direct=None, tbl_shd=None, rows=6, cols=4):
    """`rows` x `cols` empty cells of TSHD_W twips, exact rows of TSHD_H, no borders. `direct` maps (row, col) from 1 to a raw w:shd."""
    pr = ("<w:tblPr>" + (f'<w:tblStyle w:val="{style}"/>' if style else "") + f'<w:tblW w:w="{TSHD_W * cols}" w:type="dxa"/>'
          '<w:tblInd w:w="0" w:type="dxa"/>' + borders3("tblBorders", hedges(None, None, None)) + (shd7(tbl_shd) if tbl_shd else "")
          + '<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
          '<w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>' + TSHD_LOOKS[look] + "</w:tblPr>")
    grid = "".join(f'<w:gridCol w:w="{TSHD_W}"/>' for _ in range(cols))
    body = ""
    for r in range(1, rows + 1):
        tcs = "".join(f'<w:tc><w:tcPr><w:tcW w:w="{TSHD_W}" w:type="dxa"/>{(direct or {}).get((r, c), "")}</w:tcPr><w:p/></w:tc>'
                      for c in range(1, cols + 1))
        body += f'<w:tr><w:trPr><w:trHeight w:val="{TSHD_H}" w:hRule="exact"/></w:trPr>{tcs}</w:tr>'
    return f"<w:tbl>{pr}<w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"


def fam_tshd7():
    out = []
    wrap = lambda t: para(["B001 before"], "tnr", 12, after=160) + t + para(["AFTER line"], "tnr", 12)
    settings = settings7("c15")

    def add(name, style, look, **kw):
        styles_x = kw.pop("styles_xml", None)
        params = {"style": style, "look": look, **{k: (str(v) if k == "direct" else v) for k, v in kw.items()}}
        out.append(case7(f"tshd/{name}", "TSHD", params, wrap(tshd_table(style, look, **kw)), settings,
                         styles_extra=TSHD_STYLES, styles_xml=styles_x, grid=(6, 4)))
    for look in ("all", "v04A0", "a04A0", "absent", "v0000", "off", "lastonly", "conflict", "v01E0"):
        add(f"all/{look}", "AllCond", look)
    add("nocorner/all", "NoCorner", "all")
    add("band2/v0000", "Band2", "v0000")
    add("band2/frfc_bands", "Band2", "frfc_bands")
    add("wholevsbase/all", "WholeVsBase", "all")
    add("derived/all", "Derived", "all")
    add("condauto/fr_bands", "CondAuto", "fr_bands")
    add("pattern/fr_bands", "Pattern", "fr_bands")
    direct = {(1, 1): shd7("404040"), (2, 2): shd7("auto"), (3, 2): '<w:shd w:val="nil"/>', (4, 2): shd7("FFFFFF"),
              (2, 3): shd7(None), (3, 3): shd7("auto", "solid", "00FFFF")}
    add("direct/all", "AllCond", "all", direct=direct)
    add("tblshd/all", "AllCond", "all", tbl_shd="A0A0A0")
    default_styles = styles_xml("tnr", 12).replace(
        "</w:tblCellMar></w:tblPr></w:style>",
        "</w:tblCellMar></w:tblPr>" + f"<w:tcPr>{shd7(TSHD_COLORS['base'])}</w:tcPr>"
        + f'<w:tblStylePr w:type="firstRow"><w:tcPr>{ALL_CONDS7["firstRow"]}</w:tcPr></w:tblStylePr></w:style>', 1)
    add("default/v04A0", None, "v04A0", styles_xml=default_styles)
    add("normalexplicit/v04A0", "TableNormal", "v04A0", styles_xml=default_styles)
    other_default = styles_xml("tnr", 12, tstyle7("DefShade", shd7(TSHD_COLORS["base"]), {"firstRow": ALL_CONDS7["firstRow"]}).replace(
        '<w:style w:type="table" w:styleId="DefShade">', '<w:style w:type="table" w:default="1" w:styleId="DefShade">')).replace(
        '<w:style w:type="table" w:default="1" w:styleId="TableNormal">', '<w:style w:type="table" w:styleId="TableNormal">')
    add("otherdefault/v04A0", None, "v04A0", styles_xml=other_default)
    add("nobaseh/hb_only", "NoBaseH", "hb_only")
    add("nobaseh/v0000", "NoBaseH", "v0000")
    for look in ("absent", "attr_fr1", "attr_fr0", "conflict", "v04A0"):
        add(f"nobasehv/{look}", "NoBaseHV", look)
    add("wholeband1/hb_only", "WholeBand1", "hb_only")
    add("nobaseh1/hb_only", "NoBaseH1", "hb_only")
    add("baseband1/v0000", "BaseBand1", "v0000")
    add("nobaseh2/fr_hb", "NoBaseH2", "fr_hb")
    add("pattern/hb_only", "Pattern", "hb_only")
    return out


PAGE_REGIONS7 = {"margin": (10, 10, 50, 50), "cell_shaded": (150, 105, 290, 128), "cell_plain": (310, 105, 510, 128),
                 "picture": (320, 420, 430, 480), "body_blank": (100, 600, 500, 700)}


def fam_page7():
    """PAGE: a header line, B001 with a dark picture behind the text, a 2-cell exact 40 pt row (E0E0E0 and unshaded), AFTER, a
    page break and a second page, under w:background variants."""
    out = []
    pic = anchored_picture(300, 400, 150, 100)
    first = ('<w:p><w:pPr><w:spacing w:before="0" w:after="160" w:line="240" w:lineRule="auto"/></w:pPr>'
             + run(("t", "B001 before"), "tnr", 12) + pic + "</w:p>")
    tbl = table4([{"trpr": trpr3(("exact", 800)), "cells": [{"paras": [], "shade": SHADE4}, {"paras": []}]}], [4500, 4500])
    body = (first + tbl + para(["AFTER line"], "tnr", 12) + '<w:p><w:r><w:br w:type="page"/></w:r></w:p>'
            + para(["P2L1 second page"], "tnr", 12))
    vml = ('<w:background w:color="FFFF00"><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="#00ffff">'
           '<v:fill color2="#00ffff"/></v:background></w:background>')
    for name, bg, display, mode in (("yellow/on", '<w:background w:color="FFFF00"/>', True, "c15"),
                                    ("yellow/off", '<w:background w:color="FFFF00"/>', False, "c15"),
                                    ("white/on", '<w:background w:color="FFFFFF"/>', True, "c15"),
                                    ("auto/on", '<w:background w:color="auto"/>', True, "c15"),
                                    ("theme/on", '<w:background w:themeColor="accent1"/>', True, "c15"),
                                    ("vml/on", vml, True, "c15"),
                                    ("yellow/on/c14", '<w:background w:color="FFFF00"/>', True, "c14")):
        out.append(case7(f"page/{name}", "PAGE", {"background": bg[:60], "display": display, "mode": mode}, body,
                         settings7(mode, "<w:displayBackgroundShape/>" if display else ""), doc_pre=bg,
                         header=para(["H001 header"], "tnr", 12), picture=True, png_value=0x20))
    return out


def all_cases7():
    return fam_compat7() + fam_tshd7() + fam_page7()


def region_rgb(page, rect, dpi=72):
    """Mean R, G, B (0..255) inside `rect` (pt)."""
    import pymupdf
    pix = page.get_pixmap(clip=pymupdf.Rect(*rect), colorspace=pymupdf.csRGB, dpi=dpi, alpha=False)
    s, stride, w, h, n = pix.samples, pix.stride, pix.width, pix.height, pix.n
    sums = [0, 0, 0]
    for y in range(h):
        row = y * stride
        for x in range(w):
            for k in range(3):
                sums[k] += s[row + x * n + k]
    return [round(v / (w * h), 1) for v in sums]


def hex_of(fill):
    return None if fill is None else "".join(f"{int(round(v * 255)):02X}" for v in fill)


def read_pdf7(pdf, case):
    import pymupdf
    pages, lines = read_lines4(pdf)
    drawings, ink = [], {}
    with pymupdf.open(pdf) as d:
        for pno, page in enumerate(d, start=1):
            drawings.append([pno, drawings_of(page)])
        if case["family"] == "TSHD":  # per cell: the last fill rectangle over its centre, and its mean RGB
            b001 = next((b for t, pg, b, *_ in lines if t == "B001" and pg == 1), None)
            rows, cols = case["grid"]
            y0, x0 = b001 + 2.64 + 8.0, 72.024
            w, h = TSHD_W / 20, TSHD_H / 20
            cells = {}
            for r in range(rows):
                for c in range(cols):
                    cx, cy = x0 + w * c + w / 2, y0 + h * r + h / 2
                    top = None
                    for x in drawings[0][1]:
                        if x[4] is not None and x[0] <= cx <= x[2] and x[1] <= cy <= x[3] and x[2] - x[0] < 500:
                            top = hex_of(x[4])
                    rgb = region_rgb(d[0], (x0 + w * c + 12, y0 + h * r + 8, x0 + w * (c + 1) - 12, y0 + h * (r + 1) - 8))
                    cells[f"r{r + 1}c{c + 1}"] = [top, rgb]
            ink["cells"] = cells
        if case["family"] == "PAGE":
            ink["regions"] = {f"p{pno}/{k}": region_rgb(page, rect) for pno, page in enumerate(d, start=1) for k, rect in PAGE_REGIONS7.items()}
    return pages, lines, drawings, ink


def blank_probe7(word, directory):
    """What Word writes for a new blank document (Documents.Add, SaveAs2 as .docx) and for a 2 x 2 table Tables.Add inserts."""
    out = {"normal_template": word.NormalTemplate.Name, "print_background_option": bool(word.Options.PrintBackground)}
    for name, with_table in (("blank", False), ("table", True)):
        path = os.path.join(directory, f"probe_{name}.docx")
        if os.path.exists(path):
            os.remove(path)
        doc = word.Documents.Add()
        try:
            out[f"{name}_compatibility_mode_before_save"] = doc.CompatibilityMode
            if with_table:
                doc.Tables.Add(doc.Range(0, 0), 2, 2)
            doc.SaveAs2(FileName=path, FileFormat=16, AddToRecentFiles=False)
        finally:
            doc.Close(SaveChanges=0)
        with zipfile.ZipFile(path) as z:
            settings = z.read("word/settings.xml").decode("utf-8")
            styles = z.read("word/styles.xml").decode("utf-8")
            document = z.read("word/document.xml").decode("utf-8")
        compat = re.search(r"<w:compat>.*?</w:compat>|<w:compat/>", settings)
        out[f"{name}_compat"] = compat.group(0) if compat else None
        if not with_table:
            out["blank_settings_elements"] = re.findall(r"<(w1?[0-9]*:[A-Za-z]+)[ />]", re.sub(r"<w:compat>.*?</w:compat>|<w:rsids>.*?</w:rsids>", "", settings))
            out["blank_doc_defaults"] = (re.search(r"<w:docDefaults>.*?</w:docDefaults>", styles) or [None])[0]
            out["blank_table_normal"] = (re.search(r'<w:style w:type="table" w:default="1".*?</w:style>', styles) or [None])[0]
            out["blank_sectpr"] = (re.search(r"<w:sectPr.*?</w:sectPr>", document) or [None])[0]
        else:
            out["table_tblpr"] = (re.search(r"<w:tblPr>.*?</w:tblPr>", document) or [None])[0]
            out["table_style_def"] = (re.search(r'<w:style w:type="table" w:styleId="TableGrid".*?</w:style>', styles) or [None])[0]
        os.remove(path)
    return out


def measure7(directory, out, only=None):
    import datetime
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases7()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # a new instance of our own; other Word windows are not touched
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases), "date": str(datetime.date.today()),
            "generator": "tests/word-oracle/layout_model_cases.py measure7", "file": os.path.basename(out),
            "lines": "[token, page, baseline, x0 origin, x1 line bbox right, visible], read without TEXT_CLIP",
            "compat_mode": "Document.CompatibilityMode of the opened file",
            "ink": "TSHD cells: rNcM -> [hex of the last PDF fill rect over the cell centre, mean RGB inside the cell less 12/8 pt]; "
                   "PAGE regions: pN/name -> mean RGB at 72 dpi"}
    records = []
    try:
        if not only:
            meta["word_new_document"] = blank_probe7(word, directory)
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx7(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                mode = doc.CompatibilityMode
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": "export: " + str(e)[:300]})
                print(c["id"], "EXPORT FAILED", flush=True)
                continue
            finally:
                doc.Close(SaveChanges=0)
            pages, lines, drawings, ink = read_pdf7(pdf, c)
            records.append({"id": c["id"], "family": c["family"], "params": c["params"], "compat_mode": mode, "pages": pages,
                            "lines": lines, "drawings": drawings, "ink": ink})
            print(c["id"], mode, pages, len(lines), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    meta["errors"] = sum(1 for r in records if "error" in r)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def analyze7(path):
    meta, rows = load(path)
    print("meta", {k: v for k, v in meta.items() if k != "word_new_document"})
    for k, v in (meta.get("word_new_document") or {}).items():
        print("  new document", k, v)
    errors = [r for r in rows if "error" in r]
    print("errors", len(errors), [(r["id"], r["error"][:80]) for r in errors])
    ok = lambda fam: [r for r in rows if r["family"] == fam and "error" not in r]
    ys = lambda r, pg=1: {t: round(b, 2) for t, p, b, *_ in r["lines"] if p == pg}
    xs = lambda r: {t: (round(x0, 3), round(x1, 3)) for t, p, b, x0, x1, *_ in r["lines"] if p == 1}
    shade = [round(int(SHADE4[i:i + 2], 16) / 255, 3) for i in (0, 2, 4)]

    print("\n== COMPAT: Word CompatibilityMode; table x (cell rects, text x - B001 x); lines (steps); rows; empty paragraphs")
    for r in ok("COMPAT"):
        test, y, x = r["params"]["test"], ys(r), xs(r)
        head = f"  {r['id']:30s} mode {r['compat_mode']}"
        if test in ("lr00", "lr04", "lr12", "ind360", "mar216"):
            d1 = dict((pg, d) for pg, d in r["drawings"]).get(1, [])
            cells = sorted({(x_[0], x_[2]) for x_ in d1 if x_[4] == shade and x_[3] - x_[1] > 10})
            vb = sorted({(x_[0], x_[2]) for x_ in d1 if x_[4] == [0.0, 0.0, 0.0] and x_[2] - x_[0] < 10})
            rel = {t: round(v[0] - x["B001"][0], 3) for t, v in x.items() if t.startswith("R")}
            right = {t: round(v[1] - x["B001"][0], 3) for t, v in x.items() if t.startswith("R") and "right" in t or t == "R02C1"}
            print(f"{head} cells {cells} vborders {vb} x-B001 {rel} R02 x1 {x.get('R02C1', (None, None))[1]} R03 x1 {x.get('R03C1', (None, None))[1]}")
        elif test == "lines":
            steps = {}
            for tok in "LCMAPX":
                seq = [y.get(f"{tok}{k:03d}") for k in range(1, 6)]
                steps[tok] = [seq[0]] + [round(b - a, 2) for a, b in zip(seq, seq[1:]) if a is not None and b is not None]
            print(f"{head} {steps} AFTER {y.get('AFTER')}")
        elif test == "trow":
            seq = [y.get(f"R{k:02d}C1") for k in range(1, 6)] + [y.get("AFTER")]
            print(f"{head} B001 {y.get('B001')} R01 {seq[0]} steps {[round(b - a, 2) for a, b in zip(seq, seq[1:])]}")
        elif test == "emp":
            seq = [y.get(t) for t in ("B001", "B002", "B003", "AFTER")]
            print(f"{head} {seq} steps {[round(b - a, 2) for a, b in zip(seq, seq[1:])]}")

    print("\n== TSHD: per row, the winning fill of each cell (name from TSHD_COLORS) and its mean RGB")
    names = {v: k for k, v in TSHD_COLORS.items()}
    names.update({"00FFFF": "derived/solid 00FFFF", "404040": "direct 404040", "FFFFFF": "FFFFFF", "A0A0A0": "tbl A0A0A0", "808080": "808080"})
    for r in ok("TSHD"):
        cells = r["ink"]["cells"]
        print(f"  {r['id']}")
        for row in range(1, 7):
            items = []
            for col in range(1, 5):
                top, rgb = cells[f"r{row}c{col}"]
                items.append(f"{names.get(top, top) or '-':>10s} {tuple(int(v) for v in rgb)}")
            print("     " + " | ".join(items))

    print("\n== PAGE: drawings on page 1 (index, rect, fill hex), regions mean RGB, text lines")
    for r in ok("PAGE"):
        d = {pg: dd for pg, dd in r["drawings"]}
        p1 = [(i, x_[:4], hex_of(x_[4])) for i, x_ in enumerate(d.get(1, []))]
        p2 = [(i, x_[:4], hex_of(x_[4])) for i, x_ in enumerate(d.get(2, []))]
        print(f"  {r['id']:18s} mode {r['compat_mode']} pages {r['pages']} p1 {p1}\n      p2 {p2}\n      regions {r['ink']['regions']}"
              f"\n      lines {[(t, p, round(b, 2)) for t, p, b, *_ in r['lines']]}")


# ---------------------------------------------------------------- 8th round: lists (U25), hidden marks (U30-U33), text boxes
# (T5, VML), table style text and edge cases (U34-U37, U39, U40), page fills (U38)
WORDS8 = " ".join(f"T{k:03d}" for k in range(1, 41))
LVL8 = {"left": 720, "hanging": 360}
RPR_TNR12 = f'<w:rPr>{fonts_xml("tnr")}<w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr>'
TAB8 = f"<w:r>{RPR_TNR12}<w:tab/></w:r>"
BR8 = f"<w:r>{RPR_TNR12}<w:br/></w:r>"


def numbering8(ind=None, suff=None, jc="left", start=1, text="%1."):
    """One decimal level (numId 1): w:lvl/w:pPr/w:ind `ind` (twips, default left 720 hanging 360), w:suff, w:lvlJc, TNR 12."""
    attrs = "".join(f' w:{k}="{v}"' for k, v in (LVL8 if ind is None else ind).items())
    lvl = (f'<w:lvl w:ilvl="0"><w:start w:val="{start}"/><w:numFmt w:val="decimal"/>' + (f'<w:suff w:val="{suff}"/>' if suff else "")
           + f'<w:lvlText w:val="{text}"/><w:lvlJc w:val="{jc}"/><w:pPr><w:ind{attrs}/></w:pPr>{RPR_TNR12}</w:lvl>')
    return (XML_HEAD + f'<w:numbering {W_NS}><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="singleLevel"/>{lvl}'
            '</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>')


def r8(text, pre="", size=12, post=""):
    """A TNR run: `pre` goes before w:sz in the w:rPr (w:b, w:vanish, w:position), `post` after w:szCs (w:vertAlign)."""
    return (f'<w:r><w:rPr>{fonts_xml("tnr")}{pre}<w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/>{post}</w:rPr>'
            f'<w:t xml:space="preserve">{escape(text)}</w:t></w:r>')


def mark8(size=12, pre="", post=""):
    """A paragraph mark's w:rPr (TNR): `pre` before w:sz (w:vanish, w:webHidden, w:position), `post` after w:szCs (w:vertAlign,
    w:specVanish)."""
    return f'<w:rPr>{fonts_xml("tnr")}{pre}<w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/>{post}</w:rPr>'


def p8(runs="", ind=None, num=False, tabs=None, jc=None, before=0, after=0, line=240, rule="auto", mark=None):
    """A paragraph with w:numPr (numId 1), w:tabs [(val, pos)], w:spacing, w:ind (twips), w:jc and a mark (TNR 12 by default)."""
    attrs = "".join(f' w:{k}="{v}"' for k, v in (ind or {}).items())
    tabs_x = "".join(f'<w:tab w:val="{v}" w:pos="{p}"/>' for v, p in (tabs or []))
    ppr = (('<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>' if num else "") + (f"<w:tabs>{tabs_x}</w:tabs>" if tabs_x else "")
           + f'<w:spacing w:before="{before}" w:after="{after}" w:line="{line}" w:lineRule="{rule}"/>'
           + (f"<w:ind{attrs}/>" if attrs else "") + (f'<w:jc w:val="{jc}"/>' if jc else "") + (mark8() if mark is None else mark))
    return f"<w:p><w:pPr>{ppr}</w:pPr>{runs}</w:p>"


def settings8(extra="", notes=False):
    fp = ('<w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr>' if notes else "")
    return (XML_HEAD + f'<w:settings {W_NS}>{extra}<w:defaultTabStop w:val="720"/>{fp}<w:compat><w:compatSetting '
            'w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>')


def theme8(accent1="FF8000", accent2="00FF00"):
    acc = "".join(f"<a:accent{k}><a:srgbClr val=\"{v}\"/></a:accent{k}>" for k, v in
                  ((1, accent1), (2, accent2), (3, "A5A5A5"), (4, "FFC000"), (5, "5B9BD5"), (6, "70AD47")))
    solid = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    return (XML_HEAD + '<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="T8"><a:themeElements>'
            '<a:clrScheme name="T8"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" '
            'lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2>' + acc
            + '<a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme>'
            '<a:fontScheme name="T8"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>'
            '<a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme>'
            f'<a:fmtScheme name="T8"><a:fillStyleLst>{solid * 3}</a:fillStyleLst><a:lnStyleLst>'
            + f'<a:ln w="6350">{solid}</a:ln>' * 3 + '</a:lnStyleLst><a:effectStyleLst>' + '<a:effectStyle><a:effectLst/></a:effectStyle>' * 3
            + f'</a:effectStyleLst><a:bgFillStyleLst>{solid * 3}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>')


def write_docx8(path, c):
    """A package with styles, settings (compatibility mode 15), and optional numbering, default header and footer, footnote
    (`footnote`: the content of note 1), theme, picture (rIdImg1) parts and w:background (`doc_pre`)."""
    rels = [f'<Relationship Id="rId1" Type="{REL}/styles" Target="styles.xml"/>',
            f'<Relationship Id="rId2" Type="{REL}/settings" Target="settings.xml"/>']
    types = ['<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>',
             '<Default Extension="xml" ContentType="application/xml"/>',
             f'<Override PartName="/word/document.xml" ContentType="{CT}.document.main+xml"/>',
             f'<Override PartName="/word/styles.xml" ContentType="{CT}.styles+xml"/>',
             f'<Override PartName="/word/settings.xml" ContentType="{CT}.settings+xml"/>']
    parts = {"word/styles.xml": c.get("styles_xml") or styles_xml("tnr", 12, c.get("styles_extra", "")),
             "word/settings.xml": settings8(c.get("settings_extra", ""), bool(c.get("footnote")))}
    if c.get("numbering"):
        parts["word/numbering.xml"] = c["numbering"]
        rels.append(f'<Relationship Id="rIdN" Type="{REL}/numbering" Target="numbering.xml"/>')
        types.append(f'<Override PartName="/word/numbering.xml" ContentType="{CT}.numbering+xml"/>')
    refs = ""
    for kind, tag, rid in (("header", "hdr", "rIdH"), ("footer", "ftr", "rIdF")):
        if c.get(kind):
            parts[f"word/{kind}1.xml"] = XML_HEAD + f"<w:{tag} {NS5}>{c[kind]}</w:{tag}>"
            rels.append(f'<Relationship Id="{rid}" Type="{REL}/{kind}" Target="{kind}1.xml"/>')
            types.append(f'<Override PartName="/word/{kind}1.xml" ContentType="{CT}.{kind}+xml"/>')
            refs += f'<w:{kind}Reference w:type="default" r:id="{rid}"/>'
    if c.get("footnote"):
        sp = '<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
        parts["word/footnotes.xml"] = (XML_HEAD + f'<w:footnotes {NS5}><w:footnote w:type="separator" w:id="-1"><w:p>{sp}<w:r><w:separator/>'
                                       f'</w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p>{sp}<w:r>'
                                       f'<w:continuationSeparator/></w:r></w:p></w:footnote><w:footnote w:id="1">{c["footnote"]}</w:footnote></w:footnotes>')
        rels.append(f'<Relationship Id="rIdFn" Type="{REL}/footnotes" Target="footnotes.xml"/>')
        types.append(f'<Override PartName="/word/footnotes.xml" ContentType="{CT}.footnotes+xml"/>')
    if c.get("theme"):
        parts["word/theme/theme1.xml"] = c["theme"]
        rels.append(f'<Relationship Id="rIdT" Type="{REL}/theme" Target="theme/theme1.xml"/>')
        types.append('<Override PartName="/word/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>')
    if c.get("picture"):
        rels.append(f'<Relationship Id="rIdImg1" Type="{REL}/image" Target="media/image1.png"/>')
        types.append('<Default Extension="png" ContentType="image/png"/>')
        parts["word/media/image1.png"] = png_bytes(value=c.get("png_value", 0x20))
    sect = (f'<w:sectPr>{refs}<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" '
            'w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>')
    parts["word/document.xml"] = XML_HEAD + f'<w:document {NS5}>{c.get("doc_pre", "")}<w:body>{c["body"]}{sect}</w:body></w:document>'
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", XML_HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' + "".join(types) + "</Types>")
        z.writestr("_rels/.rels", XML_HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + "".join(rels) + "</Relationships>")
        for name, data in parts.items():
            z.writestr(name, data)


def case8(cid, family, params, body, **extra):
    c = {"id": cid, "family": family, "params": params, "body": body}
    c.update(extra)
    return c


B001_8 = para(["B001 before"], "tnr", 12, after=160)
AFTER8 = para(["AFTER line"], "tnr", 12)

# LST: [level w:ind, paragraph w:ind, numbering8 kwargs, p8 kwargs]
LST8 = {
    "ref": [None, None, {}, {}],
    "pL-720": [None, {"left": -720}, {}, {}],
    "pL-540H0": [None, {"left": -540, "hanging": 0}, {}, {}],
    "pL0H720": [None, {"left": 0, "hanging": 720}, {}, {}],
    "pL-360H360": [None, {"left": -360, "hanging": 360}, {}, {}],
    "pL-720H720": [None, {"left": -720, "hanging": 720}, {}, {}],
    "pL720F360": [None, {"left": 720, "firstLine": 360}, {}, {}],
    "lvlL-720H360": [{"left": -720, "hanging": 360}, None, {}, {}],
    "lvlL360H720": [{"left": 360, "hanging": 720}, None, {}, {}],
    "start100/pL-720H180": [None, {"left": -720, "hanging": 180}, {"start": 100}, {}],
    "suffSpace/pL-720": [None, {"left": -720}, {"suff": "space"}, {}],
    "suffNothing/pL-720": [None, {"left": -720}, {"suff": "nothing"}, {}],
    "jcRight/pL-720": [None, {"left": -720}, {"jc": "right"}, {}],
    "jcCenter/pL-720": [None, {"left": -720}, {"jc": "center"}, {}],
    "pR-720both": [None, {"right": -720}, {}, {"jc": "both"}],
    "tab-810/pL-720": [None, {"left": -720}, {}, {"tabs": [("left", -810)]}],
}


def fam_lst8():
    """LST: a numbered paragraph (decimal "%1.", level left 720 hanging 360, tab after the number) whose level or paragraph
    w:ind is negative or overrides the level, in the body, in column 1 of a 3000 + 6000 twip table, and in a header, footer,
    footnote and text box (with a plain left -720 paragraph); and plain paragraphs whose tab follows a negative indent."""
    out = []
    for name, (lvl, ind, nkw, pkw) in LST8.items():
        test = p8(r8(WORDS8), ind=ind, num=True, **pkw)
        out.append(case8(f"lst/body/{name}", "LST", {"where": "body", "level": lvl, "ind": ind, **nkw, **pkw},
                         B001_8 + test + AFTER8, numbering=numbering8(lvl, **nkw), inkcols="T"))
    for name in ("ref", "pL-720", "pL0H720", "pL-720H720"):
        lvl, ind, nkw, pkw = LST8[name]
        test = p8(r8(WORDS8), ind=ind, num=True)
        other = {"paras": [para(["R01C2 other cell"], "tnr", 12)], "shade": SHADE4}
        t = table4([{"cells": [{"paras": [test], "shade": SHADE4}, other]}], [3000, 6000])
        out.append(case8(f"lst/cell1/{name}", "LST", {"where": "cell1", "ind": ind}, B001_8 + t + AFTER8, numbering=numbering8(lvl), inkcols="T"))
    words16 = lambda p: " ".join(f"{p}{k:03d}" for k in range(1, 17))
    content = ind_para(left=-720, text=words16("I")) + p8(r8(words16("T")), ind={"left": -720}, num=True)
    note_first = p8(f'<w:r><w:rPr>{fonts_xml("tnr")}<w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>' + r8("N001 note"))
    ref = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
    num = numbering8()
    out.append(case8("lst/header/pL-720", "LST", {"where": "header"}, para(["B001 body"], "tnr", 12), header=content, numbering=num, inkcols="IT"))
    out.append(case8("lst/footer/pL-720", "LST", {"where": "footer"}, para(["B001 body"], "tnr", 12), footer=content, numbering=num, inkcols="IT"))
    out.append(case8("lst/footnote/pL-720", "LST", {"where": "footnote"}, p8(r8("B001 body") + ref), footnote=note_first + content,
                     numbering=num, inkcols="IT"))
    out.append(case8("lst/textbox/pL-720", "LST", {"where": "textbox 72,300 300x250 0.75 pt"},
                     p8(r8("B001 anchor") + text_box8(content, 72, 300, 300, 250)), numbering=num, inkcols="IT"))
    for name, ind, tabs in (("L-540", {"left": -540}, None), ("L-540c-270", {"left": -540}, [("left", -270)]),
                            ("L0H720", {"left": 0, "hanging": 720}, None)):
        test = p8(r8("A") + TAB8 + r8("T002 end"), ind=ind, tabs=tabs)
        out.append(case8(f"lst/tab/{name}", "LST", {"where": "body", "ind": ind, "tabs": tabs}, B001_8 + test + AFTER8))
    return out


def fam_van8():
    """VAN: hidden paragraph marks (w:vanish, w:webHidden, w:specVanish) on empty and text paragraphs, in cells, at the end of the
    document and of a header; lowered and script marks (U31), an anchor-only paragraph (U32), an empty line after w:br and a
    tab-only line (U33). Documents as 6th round EMP (styles6, B001 and AFTER TNR 12)."""
    out = []
    van = "<w:vanish/>"
    tests = [
        ("ref", ""),
        ("vanish", p8(mark=mark8(pre=van))),
        ("webhidden", p8(mark=mark8(pre="<w:webHidden/>"))),
        ("specvanish", p8(mark=mark8(post="<w:specVanish/>"))),
        ("vanish_spec", p8(mark=mark8(pre=van, post="<w:specVanish/>"))),
        ("vanish_space", p8(mark=mark8(pre=van), before=240, after=240)),
        ("text_vanishmark", p8(r8("T001 text"), mark=mark8(pre=van))),
        ("text_vanishmark_after", p8(r8("T001 text"), mark=mark8(pre=van), after=240)),
        ("hiddenrun", p8(r8("T001 text", pre=van))),
        ("hiddenrun_vanishmark", p8(r8("T001 text", pre=van), mark=mark8(pre=van))),
        ("hiddenrun_mark24", p8(r8("T001 text", pre=van), mark=mark8(24))),
        ("pos-6", p8(mark=mark8(pre='<w:position w:val="-12"/>'))),
        ("sup", p8(mark=mark8(post='<w:vertAlign w:val="superscript"/>'))),
        ("sub", p8(mark=mark8(post='<w:vertAlign w:val="subscript"/>'))),
        ("sup24", p8(mark=mark8(24, post='<w:vertAlign w:val="superscript"/>'))),
        ("anchor_only24", p8(anchored_picture(300, 400, 50, 50), mark=mark8(24))),
        ("br_end", p8(r8("T001 text") + BR8)),
        ("br_end_mark24", p8(r8("T001 text") + BR8, mark=mark8(24))),
        ("tab_only_mark24", p8(TAB8, mark=mark8(24))),
    ]
    for name, test in tests:
        out.append(case8(f"van/{name}", "VAN", {"test": name}, framed6(test), styles_xml=styles6(), picture=name.startswith("anchor")))
    body = p6("B001 before") + p8(r8("T001 text"), mark=mark8(pre=van)) + p8(r8("AFTER line"), jc="right")
    out.append(case8("van/text_vanishmark_nextright", "VAN", {"test": "text_vanishmark, next paragraph right aligned"}, body, styles_xml=styles6()))
    for name, paras in (("ref2", [p6("R02C1 text"), "<w:p/>"]), ("vanish_only", [p8(mark=mark8(pre=van))]),
                        ("text_vanish", [p6("R02C1 text"), p8(mark=mark8(pre=van))]), ("vanish_text", [p8(mark=mark8(pre=van)), p6("R02C1 text")])):
        out.append(case8(f"van/cell/{name}", "VAN", {"test": f"cell {name}"}, framed6(cell_table6(paras)), styles_xml=styles6()))
    fill = "".join(p8(r8(f"F{k:03d} f"), line=240, rule="exact") for k in range(1, 59))
    for name, last in (("plain", "<w:p/>"), ("vanish", p8(mark=mark8(pre=van)))):
        out.append(case8(f"van/end/{name}", "VAN", {"test": f"58 exact 12 pt lines, then the last paragraph {name}"}, fill + last, styles_xml=styles6()))
    for name, last in (("plain", p8()), ("vanish", p8(mark=mark8(pre=van)))):
        out.append(case8(f"van/hdr/{name}", "VAN", {"test": f"header exact 30 pt row, last paragraph {name}"}, p6("B001 body") + p6("B002 body"),
                         styles_xml=styles6(), header=one_row5("exact", 30) + last))
    return out


def text_box8(content, x, y, w, h, ln="solid:9525", ins=None, anchor="t", autofit=False, rot=0, wrap="none", n=1):
    """A wps text box from the page's top left corner: a w:r with mc:AlternateContent (Choice Requires="wps") and its w:drawing.
    `ln`: "solid:W" (red, W EMU), "nofill:W", or None (no a:ln). `ins`: (l, t, r, b) EMU or None (the defaults)."""
    cx, cy, px, py = (int(v * PT) for v in (w, h, x, y))
    fit = "<a:spAutoFit/>" if autofit else "<a:noAutofit/>"
    line = ""
    if ln:
        kind, width = ln.split(":")
        line = f'<a:ln w="{width}">' + ('<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>' if kind == "solid" else "<a:noFill/>") + "</a:ln>"
    insets = "" if ins is None else "".join(f' {k}="{v}"' for k, v in zip(("lIns", "tIns", "rIns", "bIns"), ins))
    wrap_x = {"none": "<wp:wrapNone/>", "topbottom": "<wp:wrapTopAndBottom/>"}[wrap]
    drawing = ('<w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="2" behindDoc="0" locked="0" '
               'layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
               f'<wp:positionH relativeFrom="page"><wp:posOffset>{px}</wp:posOffset></wp:positionH>'
               f'<wp:positionV relativeFrom="page"><wp:posOffset>{py}</wp:posOffset></wp:positionV>'
               f'<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>{wrap_x}'
               f'<wp:docPr id="{n}" name="Text Box {n}"/><wp:cNvGraphicFramePr/>'
               '<a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp>'
               f'<wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm{f" rot={chr(34)}{rot}{chr(34)}" if rot else ""}><a:off x="0" y="0"/>'
               f'<a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/>{line}</wps:spPr>'
               f'<wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx>'
               f'<wps:bodyPr rot="0" vert="horz" wrap="square"{insets} anchor="{anchor}" anchorCtr="0">'
               f'{fit}</wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing>')
    return f'<w:r><mc:AlternateContent><mc:Choice Requires="wps">{drawing}</mc:Choice></mc:AlternateContent></w:r>'


def vml_shape8(content, x, y, w, h, weight=".75pt", stroked=True, inset=None, anchor=None, fit=False, kind="rect", rotation=0):
    """A VML text box (w:pict content): v:rect, or v:shape of type #_x0000_t202 (`kind` "t202"), with a v:textbox."""
    style = (f"position:absolute;margin-left:{x}pt;margin-top:{y}pt;width:{w}pt;height:{h}pt;z-index:2;"
             "mso-position-horizontal-relative:page;mso-position-vertical-relative:page"
             + (f";rotation:{rotation}" if rotation else "") + (f";v-text-anchor:{anchor}" if anchor else ""))
    stroke = f'strokecolor="red" strokeweight="{weight}"' if stroked else 'stroked="f"'
    tb = (("<v:textbox" + (' style="mso-fit-shape-to-text:t"' if fit else "") + (f' inset="{inset}"' if inset is not None else ""))
          + f"><w:txbxContent>{content}</w:txbxContent></v:textbox>")
    if kind == "rect":
        return f'<v:rect id="vbox1" style="{style}" {stroke} filled="f">{tb}</v:rect>'
    return ('<v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe">'
            '<v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>'
            f'<v:shape id="vbox1" type="#_x0000_t202" style="{style}" {stroke} filled="f">{tb}</v:shape>')


def tbx_content8(n):
    """S001 (left), S002 (right aligned), S003 .. S00n: TNR 12 single lines."""
    return p8(r8("S001 left line")) + p8(r8("S002 right"), jc="right") + "".join(p8(r8(f"S{k:03d} line")) for k in range(3, n + 1))


def fam_tbx8():
    """TBX8: wps text boxes at (72, 300): outline none / no fill / 3 pt / 6 pt, insets 0 / 0.5 in / mixed, anchor b / ctr, rotated
    90 degrees, each with three lines in a 300 x 250 box and eight lines in a 300 x 60 box; spAutoFit shrinking and its last
    paragraph's space after; body text wrapped top and bottom around a box that grows."""
    out = []
    variants = {"ln075": {}, "noln": {"ln": None}, "nofill6": {"ln": "nofill:76200"}, "ln3": {"ln": "solid:38100"},
                "ln6": {"ln": "solid:76200"}, "ins0": {"ins": (0, 0, 0, 0)}, "ins05": {"ins": (457200,) * 4},
                "insmix": {"ins": (0, 457200, 228600, 0)}, "anchor_b": {"anchor": "b"}, "anchor_ctr": {"anchor": "ctr"},
                "rot90": {"rot": 5400000}}
    for name, kw in variants.items():
        for size, h, n in (("small", 250, 3), ("over", 60, 8)):
            box = text_box8(tbx_content8(n), 72, 300, 300, h, **kw)
            out.append(case8(f"tbx8/{name}/{size}", "TBX8", {"variant": name, "box": f"300x{h}", "lines": n, **{k: str(v) for k, v in kw.items()}},
                             p8(r8("B001 anchor") + box), ink=[[60, 240, 384, 620]], inkcols8=[[0, 240, 595, 620]]))
    for name, h, n, after in (("shrink", 250, 3, 0), ("shrink_after12", 250, 3, 240), ("grow_after12", 40, 8, 240)):
        content = tbx_content8(n)
        if after:
            last = p8(r8(f"S{n:03d} line"))
            content = content[: len(content) - len(last)] + p8(r8(f"S{n:03d} line"), after=after)
        box = text_box8(content, 72, 300, 300, h, autofit=True)
        out.append(case8(f"tbx8/fit/{name}", "TBX8", {"variant": "spAutoFit", "box": f"300x{h}", "lines": n, "last_after": after},
                         p8(r8("B001 anchor") + box), ink=[[60, 240, 384, 620]]))
    filler = "".join(p8(r8(f"B{k:03d} body line")) for k in range(2, 41))
    for name, fit in (("fixed", False), ("fit", True)):
        box = text_box8(tbx_content8(8), 72, 200, 300, 40, autofit=fit, wrap="topbottom")
        out.append(case8(f"tbx8/wrap/{name}", "TBX8", {"variant": "wrapTopAndBottom", "box": "300x40 at y 200", "lines": 8, "autofit": fit},
                         p8(r8("B001 anchor") + box) + filler, ink=[[60, 180, 384, 420]]))
    return out


def fam_vml8():
    """VML8: VML text boxes (w:pict v:rect or v:shape #_x0000_t202 with v:textbox) at (72, 300): default and other insets, stroke
    weights, no stroke, mso-fit-shape-to-text, v-text-anchor, rotation; and mc:AlternateContent whose Choice (wps at y 500) Word
    does not or does understand, with the VML box at y 300 as the Fallback."""
    out = []
    pict = lambda **kw: "<w:r><w:pict>" + vml_shape8(**kw) + "</w:pict></w:r>"
    cases = [("default/small", dict(h=250, n=3)), ("default/over", dict(h=60, n=8)), ("ins0/over", dict(h=60, n=8, inset="0,0,0,0")),
             ("ins05/over", dict(h=60, n=8, inset="36pt,36pt,36pt,36pt")), ("w3/over", dict(h=60, n=8, weight="3pt")),
             ("w6/over", dict(h=60, n=8, weight="6pt")), ("nostroke/over", dict(h=60, n=8, stroked=False)),
             ("fit/over", dict(h=60, n=8, fit=True)), ("t202/small", dict(h=250, n=3, kind="t202")), ("t202/over", dict(h=60, n=8, kind="t202")),
             ("anchor_bottom/small", dict(h=250, n=3, anchor="bottom")), ("anchor_middle/small", dict(h=250, n=3, anchor="middle")),
             ("rot90/small", dict(h=250, n=3, rotation=90))]
    for name, kw in cases:
        h, n = kw.pop("h"), kw.pop("n")
        body = p8(r8("B001 anchor") + pict(content=tbx_content8(n), x=72, y=300, w=300, h=h, **kw))
        out.append(case8(f"vml8/{name}", "VML8", {"box": f"300x{h}", "lines": n, **{k: str(v) for k, v in kw.items()}}, body,
                         ink=[[60, 240, 384, 620]], inkcols8=[[0, 240, 595, 620]]))
    for name, req in (("fallback", "zz"), ("choice", "wps")):
        wps = text_box8(tbx_content8(8), 72, 500, 300, 60)
        drawing = wps[wps.index("<w:drawing>"): wps.index("</mc:Choice>")]
        run_x = (f'<w:r><mc:AlternateContent xmlns:zz="urn:example:designllm:unknown"><mc:Choice Requires="{req}">{drawing}</mc:Choice>'
                 f'<mc:Fallback><w:pict>{vml_shape8(tbx_content8(8), 72, 300, 300, 60)}</w:pict></mc:Fallback></mc:AlternateContent></w:r>')
        out.append(case8(f"vml8/mc/{name}", "VML8", {"choice": f"wps at y 500 Requires={req}", "fallback": "VML at y 300"},
                         p8(r8("B001 anchor") + run_x), ink=[[60, 240, 384, 620]]))
    return out


PAGE8_REGIONS = {f"{xn}{yn}": (x, y, x + 20, y + 20) for xn, x in (("L", 20), ("C", 290), ("R", 555)) for yn, y in (("t", 20), ("m", 410), ("b", 800))}
PAGE8_REGIONS.update({f"y{y:03d}": (280, y, 290, y + 10) for y in range(0, 840, 40)})  # a vertical profile at x 280..290


def fam_page8():
    """PAGE8: page fills the 7th round left out (U38): VML gradient, tile, frame (stretched picture), pattern fills, a named VML
    colour, filled="f", w:color with w:themeColor, w:themeShade, theme colours with and without a theme part."""
    out = []
    vbg = lambda attrs, inner="": (f'<w:background w:color="FFFF00"><v:background id="_x0000_s1025" o:bwmode="white" {attrs}>{inner}'
                                   '</v:background></w:background>')
    cases = [
        ("vml/gradient", vbg('fillcolor="#00ffff"', '<v:fill color2="#ff00ff" focus="100%" type="gradient"/>'), {}),
        ("vml/tile", vbg('fillcolor="#00ffff"', '<v:fill r:id="rIdImg1" o:title="t" type="tile"/>'), {"picture": True}),
        ("vml/frame", vbg('fillcolor="#00ffff"', '<v:fill r:id="rIdImg1" o:title="f" recolor="t" type="frame"/>'), {"picture": True}),
        ("vml/pattern", vbg('fillcolor="#00ffff"', '<v:fill r:id="rIdImg1" o:title="p" color2="#ff00ff" type="pattern"/>'), {"picture": True}),
        ("vml/named", '<w:background><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="yellow"/></w:background>', {}),
        ("vml/filledf", vbg('fillcolor="#00ffff" filled="f"'), {}),
        ("vml/named_color", vbg('fillcolor="yellow"').replace('w:color="FFFF00"', 'w:color="00FF00"'), {}),
        ("vml/hex_nocolor", '<w:background><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="#00ffff"/></w:background>', {}),
        ("color_theme", '<w:background w:color="FFFF00" w:themeColor="accent1"/>', {}),
        ("theme_shade", '<w:background w:themeColor="accent1" w:themeShade="80"/>', {}),
        ("themepart/accent1", '<w:background w:themeColor="accent1"/>', {"theme": theme8()}),
        ("themepart/accent2", '<w:background w:themeColor="accent2"/>', {"theme": theme8()}),
        ("notheme/accent2", '<w:background w:themeColor="accent2"/>', {}),
    ]
    for name, bg, extra in cases:
        out.append(case8(f"page8/{name}", "PAGE8", {"background": bg}, B001_8 + AFTER8, doc_pre=bg,
                         settings_extra="<w:displayBackgroundShape/>", regions=PAGE8_REGIONS, png_value=0x40, **extra))
    return out


TS8_TEXT = {"base": "111111", "wholeTable": "222222", "band1Horz": "330000", "band2Horz": "003300", "band1Vert": "000033",
            "band2Vert": "333300", "firstRow": "660000", "lastRow": "006600", "firstCol": "000066", "lastCol": "660066",
            "nwCell": "990000", "neCell": "009900", "swCell": "000099", "seCell": "999900"}


def layer8(name, shd=True, text=True):
    """(w:shd, w:rPr inner, w:pPr inner) of a TS8 layer: shading TSHD_COLORS, text colour TS8_TEXT, firstRow bold, lastRow italic,
    firstCol right aligned, lastCol centred."""
    rpr = {"firstRow": "<w:b/>", "lastRow": "<w:i/>"}.get(name, "") + f'<w:color w:val="{TS8_TEXT[name]}"/>'
    ppr = {"firstCol": '<w:jc w:val="right"/>', "lastCol": '<w:jc w:val="center"/>'}.get(name, "")
    return (shd7(TSHD_COLORS[name]) if shd else "", rpr if text else "", ppr if text else "")


def tstyle8(sid, layers, rowband=None, colband=None, based_on="TableNormal", name=None, default=False, tblpr_extra=""):
    """A table style. `layers` maps "base" and w:tblStylePr types to (shd xml, rPr inner, pPr inner)."""
    bands = (f'<w:tblStyleRowBandSize w:val="{rowband}"/>' if rowband else "") + (f'<w:tblStyleColBandSize w:val="{colband}"/>' if colband else "")
    s = (f'<w:style w:type="table"{" w:default=" + chr(34) + "1" + chr(34) if default else ""} w:styleId="{sid}"><w:name w:val="{name or sid}"/>'
         + (f'<w:basedOn w:val="{based_on}"/>' if based_on else ""))
    shd, rpr, ppr = layers.get("base", ("", "", ""))
    s += (f"<w:pPr>{ppr}</w:pPr>" if ppr else "") + (f"<w:rPr>{rpr}</w:rPr>" if rpr else "") + f"<w:tblPr>{bands}{tblpr_extra}</w:tblPr>"
    s += f"<w:tcPr>{shd}</w:tcPr>" if shd else ""
    for kind, (shd, rpr, ppr) in layers.items():
        if kind != "base":
            s += (f'<w:tblStylePr w:type="{kind}">' + (f"<w:pPr>{ppr}</w:pPr>" if ppr else "") + (f"<w:rPr>{rpr}</w:rPr>" if rpr else "")
                  + (f"<w:tcPr>{shd}</w:tcPr>" if shd else "") + "</w:tblStylePr>")
    return s + "</w:style>"


ALL8 = {k: layer8(k) for k in TS8_TEXT}
BANDS8 = ("band1Horz", "band2Horz", "band1Vert", "band2Vert")
EDGES8 = ("firstRow", "lastRow", "firstCol", "lastCol")
CORNERS8 = ("nwCell", "neCell", "swCell", "seCell")
NIL = '<w:shd w:val="nil"/>'
TS8_STYLES = (
    tstyle8("AllC", ALL8)
    + tstyle8("AllC1", ALL8, 1, 1)
    + tstyle8("NoCornerC", {k: v for k, v in ALL8.items() if k not in CORNERS8 and k != "wholeTable"})
    + tstyle8("Bands1C", {k: ALL8[k] for k in BANDS8}, 1, 1)
    + tstyle8("HBands1C", {k: ALL8[k] for k in ("band1Horz", "band2Horz")}, 1, 1)
    + tstyle8("NoBandSizeC", {k: ALL8[k] for k in BANDS8})
    + tstyle8("WholeC", {k: ALL8[k] for k in ("base", "wholeTable")})
    + tstyle8("Band2C", {k: ALL8[k] for k in BANDS8 + ("firstRow", "firstCol")}, 2, 2)
    + tstyle8("DerivedC", {"firstRow": (shd7("00FFFF"), '<w:b/><w:color w:val="00AAAA"/>', "")}, based_on="AllC")
    + tstyle8("BandsLastC", {**{k: ALL8[k] for k in BANDS8}, **{k: layer8(k, shd=False) for k in EDGES8}}, 1, 1)
    + tstyle8("NilBandC", {"base": ALL8["base"], "band1Horz": (NIL, "", ""), "band2Horz": ALL8["band2Horz"]}, 1, 1)
    + tstyle8("NilFirstC", {"base": ALL8["base"], "firstRow": (NIL, "", "")})
    + tstyle8("DerivedNilC", {"firstRow": (NIL, "", "")}, based_on="AllC"))


def ts_table8(style, look, rows=6, cols=4, layout=None, direct=None, text=True, borders=True):
    """`rows` x `cols` grid of TSHD_W twip columns and exact TSHD_H rows. `layout` maps a row (from 1) to its cells
    [(gridSpan, vMerge None / "restart" / "cont")]. A cell's text is the token R{row}C{first grid column} (none when `text` is
    False or the cell continues a vertical merge). `direct` maps (row, grid column) to a raw w:shd. `borders` False writes no
    w:tblBorders (the style's borders apply)."""
    pr = ("<w:tblPr>" + (f'<w:tblStyle w:val="{style}"/>' if style else "") + f'<w:tblW w:w="{TSHD_W * cols}" w:type="dxa"/>'
          '<w:tblInd w:w="0" w:type="dxa"/>' + (borders3("tblBorders", hedges(None, None, None)) if borders else "")
          + '<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
          '<w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>' + TSHD_LOOKS[look] + "</w:tblPr>")
    grid = "".join(f'<w:gridCol w:w="{TSHD_W}"/>' for _ in range(cols))
    body = ""
    for r in range(1, rows + 1):
        tcs, c = "", 1
        for span, vm in (layout or {}).get(r, [(1, None)] * cols):
            pr_c = (f'<w:tcW w:w="{TSHD_W * span}" w:type="dxa"/>' + (f'<w:gridSpan w:val="{span}"/>' if span > 1 else "")
                    + ({"restart": '<w:vMerge w:val="restart"/>', "cont": "<w:vMerge/>"}.get(vm, "")) + (direct or {}).get((r, c), ""))
            content = para([f"R{r:02d}C{c}"], "tnr", 12) if text and vm != "cont" else "<w:p/>"
            tcs += f"<w:tc><w:tcPr>{pr_c}</w:tcPr>{content}</w:tc>"
            c += span
        body += f'<w:tr><w:trPr><w:trHeight w:val="{TSHD_H}" w:hRule="exact"/></w:trPr>{tcs}</w:tr>'
    return f"<w:tbl>{pr}<w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"


def normal_styles8(normal_id="TableNormal", normal_name="Normal Table", inner="", extra="", default=True):
    """styles_xml whose default table style has the id `normal_id`, the name `normal_name` and `inner` after its w:tblPr."""
    base = styles_xml("tnr", 12, extra)
    old = ('<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/>'
           '<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar>')
    rpr, inner = (inner.split("|", 1) if "|" in inner else ("", inner))
    new = (f'<w:style w:type="table"{" w:default=" + chr(34) + "1" + chr(34) if default else ""} w:styleId="{normal_id}"><w:name w:val="{normal_name}"/>'
           + (f"<w:rPr>{rpr}</w:rPr>" if rpr else "") + "<w:tblPr><w:tblInd w:w=\"0\" w:type=\"dxa\"/>" + "{BORDERS}<w:tblCellMar>")
    base = base.replace(old, new, 1)
    borders, inner = (inner.split("#", 1) if "#" in inner else ("", inner))
    base = base.replace("{BORDERS}", borders, 1)
    return base.replace("</w:tblCellMar></w:tblPr></w:style>", "</w:tblCellMar></w:tblPr>" + inner + "</w:style>", 1)


PATTERNS8 = [["pct5", "pct10", "pct12", "pct15"], ["pct20", "pct25", "pct30", "pct35"], ["pct37", "pct40", "pct45", "pct55"],
             ["pct60", "pct62", "pct65", "pct70"], ["pct75", "pct80", "pct85", "pct87"], ["pct90", "pct95", "horzStripe", "diagCross"]]
PATTERNS8B = [["vertStripe", "reverseDiagStripe", "horzCross", "diagStripe"], ["thinHorzStripe", "thinVertStripe", "thinDiagStripe", "thinReverseDiagStripe"],
              ["thinHorzCross", "thinDiagCross", "solid", "clear"], ["pct50", "pct25", "pct75", "nil"]]


def fam_ts8():
    """TS8: table style text (colour, bold, italic, alignment) and shading under tblLook forms (U35), band numbering with the last
    row and column (U36), overlapping first/last row/column in 1-row and 1-column tables and more w:shd patterns (U34), "Normal
    Table" by id or name (U37), conditional w:shd nil (U39), merged cells (U40)."""
    out = []

    def add(name, style, look, styles=None, grid=(6, 4), **kw):
        params = {"style": style, "look": look, **{k: str(v) for k, v in kw.items()}}
        out.append(case8(f"ts8/{name}", "TS8", params, B001_8 + ts_table8(style, look, rows=grid[0], cols=grid[1], **kw) + AFTER8,
                         styles_extra=TS8_STYLES if styles is None else "", styles_xml=styles, grid=grid))
    for look in ("all", "v04A0", "absent", "attr_fr1", "attr_fr0", "conflict", "lastonly", "v0000"):
        add(f"allc/{look}", "AllC", look)
    add("nocorner/all", "NoCornerC", "all")
    add("bands1/v0000", "Bands1C", "v0000")
    add("nobandsize/v0000", "NoBandSizeC", "v0000")
    add("whole/all", "WholeC", "all")
    add("band2/frfc_bands", "Band2C", "frfc_bands")
    add("derived/all", "DerivedC", "all")
    add("bands1/lastonly", "Bands1C", "lastonly")
    add("bandslast/lastonly", "BandsLastC", "lastonly")
    add("bands1/all", "Bands1C", "all")
    for look in ("all", "lastonly"):
        add(f"one_row/{look}", "AllC", look, grid=(1, 4))
        add(f"one_col/{look}", "AllC", look, grid=(6, 1))
    add("one_cell/all", "AllC", "all", grid=(1, 1))
    for name, pats, color, fill in (("patterns/black_white", PATTERNS8, "000000", "FFFFFF"), ("patterns/red_blue", PATTERNS8, "FF0000", "0000FF"),
                                    ("patterns/more", PATTERNS8B, "000000", "FFFFFF")):
        direct = {(r + 1, c + 1): (NIL if v == "nil" else f'<w:shd w:val="{v}" w:color="{color}" w:fill="{fill}"/>')
                  for r, row in enumerate(pats) for c, v in enumerate(row)}
        add(name, None, "v04A0", grid=(len(pats), 4), direct=direct, text=False)
    shade_d9, first_ff = shd7(TSHD_COLORS["base"]), shd7(TSHD_COLORS["firstRow"])
    nt_inner = (f'<w:color w:val="006600"/>|<w:tcPr>{shade_d9}</w:tcPr><w:tblStylePr w:type="firstRow"><w:rPr><w:b/><w:color w:val="660000"/>'
                f'</w:rPr><w:tcPr>{first_ff}</w:tcPr></w:tblStylePr>')
    blue = borders3("tblBorders", {k: ("single", 8, "0000FF") for k in EDGE_ORDER})
    add("nt/a1", None, "v04A0", styles=normal_styles8("a1", "Normal Table", nt_inner))
    add("nt/renamed", None, "v04A0", styles=normal_styles8("TableNormal", "Plain Base", nt_inner))
    other = tstyle8("Shady", {"base": (shade_d9, '<w:color w:val="006600"/>', ""), "firstRow": (first_ff, '<w:b/><w:color w:val="660000"/>', "")},
                    name="Normal Table")
    add("nt/othername", "Shady", "v04A0", styles=normal_styles8("TableNormal", "Plain Base", "", extra=other))
    add("nt/borders", None, "v04A0", styles=normal_styles8("TableNormal", "Normal Table", nt_inner.replace("|", "|" + blue + "#", 1)), borders=False)
    add("nt/borders_explicit", "TableNormal", "v04A0", styles=normal_styles8("TableNormal", "Normal Table", nt_inner.replace("|", "|" + blue + "#", 1)),
        borders=False)
    child = tstyle8("Child", {"firstRow": (shd7("00FFFF"), '<w:b/><w:color w:val="00AAAA"/>', "")})
    add("nt/child", "Child", "v04A0", styles=normal_styles8("TableNormal", "Normal Table", nt_inner, extra=child))
    add("nil/band", "NilBandC", "hb_only")
    add("nil/firstrow", "NilFirstC", "fr_bands")
    add("nil/derived", "DerivedNilC", "all")
    span = {1: [(2, None), (1, None), (1, None)], 3: [(1, None), (1, None), (2, None)], 4: [(1, None), (2, None), (1, None)], 6: [(4, None)]}
    vm = {1: [(1, None)] * 3 + [(1, "restart")], 2: [(1, "restart"), (1, None), (1, None), (1, "cont")],
          3: [(1, "cont"), (1, None), (1, None), (1, "cont")], **{r: [(1, "cont")] + [(1, None)] * 3 for r in (4, 5, 6)}}
    vm2 = {2: [(1, None), (1, "restart"), (1, None), (1, None)], **{r: [(1, None), (1, "cont"), (1, None), (1, None)] for r in (3, 4)}}
    add("merge/span/all", "AllC", "all", layout=span)
    add("merge/span/bands", "AllC1", "all", layout=span)
    add("merge/vmerge/all", "AllC", "all", layout=vm)
    add("merge/vmerge/bands", "AllC1", "all", layout=vm2)
    span2 = {2: [(2, None), (1, None), (1, None)], 4: [(1, None), (1, None), (2, None)]}
    add("merge/span/bands_grid", "AllC1", "all", layout=span2)
    add("merge/vmerge/hbands", "HBands1C", "hb_only", layout=vm2)
    return out


def all_cases8():
    return fam_lst8() + fam_van8() + fam_tbx8() + fam_vml8() + fam_page8() + fam_ts8()


def read_text8(pdf):
    """Every PDF text line, read from "rawdict" without TEXT_CLIP: {p, dir, w: [[word, x, y, end, color, flags]], font, color,
    flags, vis}. `color` and `flags` (PyMuPDF span flags: 16 bold, 2 italic) of a word are those of its first character's span.
    A word is a run of non-space characters without a gap over 1 pt along the line; x, y are its first character's origin and
    `end` the line coordinate (x, or y for vertical lines) of its last character's box end. `vis` is 1 when the line's first
    word is also found with TEXT_CLIP on. Characters left of x 0 are not reported by PyMuPDF."""
    import pymupdf
    clip_flag = getattr(pymupdf, "TEXT_CLIP", 64)
    out = []
    with pymupdf.open(pdf) as d:
        for pno, page in enumerate(d, start=1):
            found = {}
            for flags in (pymupdf.TEXTFLAGS_RAWDICT & ~clip_flag, pymupdf.TEXTFLAGS_RAWDICT | clip_flag):
                lines = []
                for block in page.get_text("rawdict", flags=flags)["blocks"]:
                    for line in block.get("lines", []):
                        dx, dy = line.get("dir", (1, 0))
                        words, cur, prev_end, span0 = [], None, None, None
                        for s in line.get("spans", []):
                            for ch in s.get("chars", []):
                                c = ch["c"]
                                if c.isspace():
                                    cur = None
                                    continue
                                ox, oy = ch["origin"]
                                t = ox * dx + oy * dy
                                b = ch["bbox"]
                                end = max(b[0] * dx + b[1] * dy, b[2] * dx + b[3] * dy, b[0] * dx + b[3] * dy, b[2] * dx + b[1] * dy)
                                if cur is None or (prev_end is not None and t - prev_end > 1.0):
                                    cur = [c, round(ox, 3), round(oy, 3), round(end, 3), f'{s["color"]:06X}', s["flags"]]
                                    words.append(cur)
                                else:
                                    cur[0] += c
                                    cur[3] = round(end, 3)
                                prev_end = end
                                span0 = span0 or s
                        if words:
                            lines.append({"p": pno, "dir": [round(dx, 3), round(dy, 3)], "w": words, "font": span0["font"],
                                          "color": f'{span0["color"]:06X}', "flags": span0["flags"]})
                found[flags & clip_flag] = lines
            vis = {(x["w"][0][0], round(x["w"][0][2], 1), round(x["w"][0][1], 1)) for x in found[clip_flag]}
            for x in found[0]:
                x["vis"] = 1 if (x["w"][0][0], round(x["w"][0][2], 1), round(x["w"][0][1], 1)) in vis else 0
                out.append(x)
        pages = d.page_count
    return pages, out


def drawings8(page):
    """[x0, y0, x1, y1, fill hex or None, stroke hex or None, stroke width] of every drawing with an area, in drawing order."""
    out = []
    for dr in page.get_drawings():
        r = dr["rect"]
        if r.width <= 0 and r.height <= 0:
            continue
        fill, col = dr.get("fill"), dr.get("color")
        out.append([round(r.x0, 3), round(r.y0, 3), round(r.x1, 3), round(r.y1, 3), hex_of(fill), hex_of(col),
                    None if dr.get("width") is None else round(dr["width"], 3)])
    return out


def read_pdf8(pdf, case):
    import pymupdf
    pages, lines = read_text8(pdf)
    out = {"pages": pages, "lines": lines, "drawings": [], "clips": [], "ink": {}}
    with pymupdf.open(pdf) as d:
        for pno, page in enumerate(d, start=1):
            out["drawings"].append([pno, drawings8(page)])
            sc = []
            for item in page.get_drawings(extended=True):
                if item.get("type") == "clip" and item.get("scissor") is not None:
                    r = item["scissor"]
                    v = [round(r.x0, 3), round(r.y0, 3), round(r.x1, 3), round(r.y1, 3)]
                    if v not in sc:
                        sc.append(v)
            out["clips"].append([pno, sc])
            imgs = [[round(v, 2) for v in im["bbox"]] for im in page.get_image_info()]
            if imgs:
                out["ink"].setdefault("images", []).append([pno, imgs])
        page = d[0]
        for rect in case.get("ink", []):
            out["ink"].setdefault("rows", []).append([rect, ink_rows(page, pymupdf.Rect(*rect))])
        for rect in case.get("inkcols8", []):
            out["ink"].setdefault("cols", []).append([rect, ink_cols(page, pymupdf.Rect(*rect))])
        if case.get("inkcols"):  # ink columns across the page at the first two lines of each listed token letter
            for letter in case["inkcols"]:
                for pno, pg in enumerate(d, start=1):
                    mine = [x for x in lines if x["p"] == pno and x["dir"] == [1.0, 0.0]
                            and any(w[0].startswith(letter) and w[0][1:4].isdigit() for w in x["w"])][:2]
                    for x in mine:
                        y = next(w[2] for w in x["w"] if w[0].startswith(letter) and w[0][1:4].isdigit())
                        out["ink"].setdefault("line_cols", []).append([letter, pno, y, ink_cols(pg, pymupdf.Rect(0, y - 9.5, pg.rect.width, y + 2.5))])
        if case.get("regions"):
            out["ink"]["regions"] = {k: region_rgb(page, r) for k, r in case["regions"].items()}
        if case.get("grid"):  # per grid cell: the last fill rect over its centre and the mean RGB of its inside
            b001 = next((x["w"][0][2] for x in lines if x["p"] == 1 and x["w"][0][0] == "B001"), None)
            rows, cols = case["grid"]
            y0, x0, w, h = b001 + 2.64 + 8.0, 72.024, TSHD_W / 20, TSHD_H / 20
            cells = {}
            for r in range(rows):
                for c in range(cols):
                    cx, cy = x0 + w * c + w / 2, y0 + h * r + h / 2
                    top = None
                    for x in out["drawings"][0][1]:
                        if x[4] is not None and x[0] <= cx <= x[2] and x[1] <= cy <= x[3] and x[2] - x[0] < 500:
                            top = x[4]
                    rgb = region_rgb(page, (x0 + w * c + 12, y0 + h * r + 8, x0 + w * (c + 1) - 12, y0 + h * (r + 1) - 8))
                    cells[f"r{r + 1}c{c + 1}"] = [top, rgb]
            out["ink"]["cells"] = cells
            out["ink"]["table_top"] = round(y0, 3)
    return out


def measure8(directory, out, only=None):
    import datetime
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases8()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # a new instance of our own; other Word windows are not touched
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases), "date": str(datetime.date.today()),
            "generator": "tests/word-oracle/layout_model_cases.py measure8", "file": os.path.basename(out),
            "options": {"PrintHiddenText": bool(word.Options.PrintHiddenText), "PrintBackground": bool(word.Options.PrintBackground),
                        "PrintDrawingObjects": bool(word.Options.PrintDrawingObjects)},
            "lines": "{p, dir, w: [[word, origin x, origin y, end along the line, colour hex, span flags]], font, color, flags, vis} from rawdict without "
                     "TEXT_CLIP; vis = also found with TEXT_CLIP",
            "drawings": "per page [x0, y0, x1, y1, fill hex, stroke hex, stroke width] in drawing order; clips: per page scissor rects",
            "ink": "rows: [rect, dark pixel row runs] (288 dpi, < 110/255); cols: [rect, dark column runs]; line_cols: [letter, page, "
                   "baseline, dark column runs across the page at that line]; regions: mean RGB (72 dpi); cells: rNcM -> [hex of the "
                   "last fill rect over the cell centre, mean RGB inside less 12/8 pt]; images: per page image bboxes"}
    records = []
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx8(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": "export: " + str(e)[:300]})
                print(c["id"], "EXPORT FAILED", flush=True)
                continue
            finally:
                doc.Close(SaveChanges=0)
            rec = {"id": c["id"], "family": c["family"], "params": c["params"]}
            rec.update(read_pdf8(pdf, c))
            records.append(rec)
            print(c["id"], rec["pages"], len(rec["lines"]), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    meta["errors"] = sum(1 for r in records if "error" in r)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def _words8(r, page=1):
    """token -> (x, y, end, line vis, line) for the first occurrence of each word on `page`."""
    out = {}
    for x in r["lines"]:
        if x["p"] != page:
            continue
        for w in x["w"]:
            out.setdefault(w[0], (w[1], w[2], w[3], x["vis"], x))
    return out


def analyze8(path):
    meta, rows = load(path)
    print("meta", meta)
    errors = [r for r in rows if "error" in r]
    print("errors", len(errors), [(r["id"], r["error"][:80]) for r in errors])
    ok = lambda fam: [r for r in rows if r["family"] == fam and "error" not in r]

    print("\n== LST: test lines (first three words: text x end), line visibility; x relative to B001 / body margin 72.024")
    for r in ok("LST"):
        print(f"  {r['id']}  pages {r['pages']}")
        for x in r["lines"]:
            ws = x["w"]
            if any(w[0][0] in "TIAN" and w[0][1:4].isdigit() for w in ws) or (ws[0][0][:1].isdigit()):
                print(f"     p{x['p']} y {ws[0][2]:8.2f} vis {x['vis']} " + "  ".join(f"{w[0]}@{w[1]:.3f}-{w[3]:.3f}" for w in ws[:3])
                      + f"  ... last {ws[-1][0]}@{ws[-1][1]:.2f}-{ws[-1][3]:.2f}")
        for item in r["ink"].get("line_cols", []):
            print(f"     ink {item[0]} p{item[1]} y {item[2]:.2f}: {item[3][:3]} .. {item[3][-1:]}")
        clips = [c for c in r["clips"] if c[1]]
        if clips:
            print(f"     clips {clips}")

    print("\n== VAN: B001, test tokens, AFTER (page, y); distance AFTER - B001; R rows; pages")
    for r in ok("VAN"):
        w = _words8(r)
        ys = {t: (v[1], v[0]) for t, v in w.items() if t[:1] in "BTARH" and t[1:].replace("C", "").isdigit() or t == "AFTER"}
        d = round(w["AFTER"][1] - w["B001"][1], 2) if "AFTER" in w and "B001" in w else None
        print(f"  {r['id']:34s} pages {r['pages']} AFTER-B001 {d} " + " ".join(f"{t}({y:.2f},x{x:.2f})" for t, (y, x) in sorted(ys.items())))
        if r["id"].startswith("van/end"):
            last = [x for x in r["lines"]][-1]
            print(f"      last line p{last['p']} {last['w'][0][:3]}")

    for fam in ("TBX8", "VML8"):
        print(f"\n== {fam}: S lines (x, y, end, vis), outline rects (stroke), clips, ink rows / cols")
        for r in ok(fam):
            w = _words8(r)
            s = " ".join(f"{t}({v[0]:.3f},{v[1]:.3f},e{v[2]:.3f},{'v' if v[3] else 'h'}{',dir' + str(v[4]['dir']) if v[4]['dir'] != [1.0, 0.0] else ''})"
                         for t, v in sorted(w.items()) if t.startswith("S0") or t == "B001")
            strokes = [x for pg, dd in r["drawings"] for x in dd if x[5] is not None]
            print(f"  {r['id']}  pages {r['pages']}\n     {s}\n     strokes {strokes[:6]}\n     clips {[c for c in r['clips'] if c[1]]}")
            for item in r["ink"].get("rows", []):
                print(f"     ink rows {item[1]}")
            for item in r["ink"].get("cols", []):
                print(f"     ink cols {item[1]}")
            if fam == "TBX8" and r["id"].startswith("tbx8/wrap"):
                print("     body " + " ".join(f"{t}:{v[1]:.2f}" for t, v in sorted(w.items()) if t.startswith("B0")))

    print("\n== PAGE8: first fills, images, regions (mean RGB)")
    for r in ok("PAGE8"):
        d = {pg: dd for pg, dd in r["drawings"]}
        print(f"  {r['id']:22s} fills {[(x[:4], x[4]) for x in d.get(1, [])[:4]]} n={len(d.get(1, []))}\n     images {r['ink'].get('images')}"
              f"\n     regions {r['ink']['regions']}")

    print("\n== TS8: per row, cell: fill (TSHD name) / text colour (TS8 name) [b/i] x-offset in the cell")
    fill_names = {v: k for k, v in TSHD_COLORS.items()}
    fill_names.update({"00FFFF": "drv", "A0A0A0": "tbl"})
    for r in ok("TS8"):
        text_names = {v: k for k, v in TS8_TEXT.items()}
        text_names.update({"00AAAA": "drv", "000000": "auto"})
        if r["id"].startswith("ts8/nt/"):
            text_names.update({"006600": "NT", "660000": "NTfr"})
        cells = r["ink"]["cells"]
        rows_n, cols_n = r["params"].get("grid", None) or (max(int(k[1:k.index("c")]) for k in cells), max(int(k[k.index("c") + 1:]) for k in cells))
        w = _words8(r)
        print(f"  {r['id']}  table top {r['ink']['table_top']}")
        for row in range(1, rows_n + 1):
            items = []
            for col in range(1, cols_n + 1):
                top, rgb = cells[f"r{row}c{col}"]
                tok = w.get(f"R{row:02d}C{col}")
                txt = ""
                if tok:
                    word = next(w_ for w_ in tok[4]["w"] if w_[0] == f"R{row:02d}C{col}")
                    bi = ("b" if word[5] & 16 else "") + ("i" if word[5] & 2 else "")
                    txt = f"/{text_names.get(word[4], word[4])}{('[' + bi + ']') if bi else ''}@{tok[0] - (72.024 + (col - 1) * TSHD_W / 20):.1f}"
                fill = fill_names.get(top, top) or "-"
                items.append(f"{fill}{txt}" + ("" if tok or top else f" {tuple(int(v) for v in rgb)}") + (f" {tuple(int(v) for v in rgb)}" if r["id"].startswith("ts8/patterns") else ""))
            print("     " + " | ".join(items))
        strokes = [x for pg, dd in r["drawings"] for x in dd if x[5] is not None][:3]
        if strokes:
            print(f"     strokes {strokes}")


# ---------------------------------------------------------------- 9th round: paragraphs joined through a hidden mark (U44), theme
# colour transforms (U46), the space after a list number (U41), default tab stops left of the margin (U42)
OFFICE_THEME9 = {"dk1": "000000", "lt1": "FFFFFF", "dk2": "44546A", "lt2": "E7E6E6", "accent1": "4472C4", "accent2": "ED7D31",
                 "accent3": "A5A5A5", "accent4": "FFC000", "accent5": "5B9BD5", "accent6": "70AD47", "hlink": "0563C1", "folHlink": "954F72"}
CUSTOM_THEME9 = {"dk1": "FF0000", "lt1": "00FF00", "dk2": "0000FF", "lt2": "808080", "accent1": "7F7F7F", "accent2": "123456",
                 "accent3": "C0C0C0", "accent4": "3C8D2F", "accent5": "E6B8B7", "accent6": "010203", "hlink": "FEFDFC", "folHlink": "FFFF00"}
# w:themeColor / w:themeFill value -> the a:clrScheme slot
SLOTS9 = [("dark1", "dk1"), ("light1", "lt1"), ("dark2", "dk2"), ("light2", "lt2"), ("accent1", "accent1"), ("accent2", "accent2"),
          ("accent3", "accent3"), ("accent4", "accent4"), ("accent5", "accent5"), ("accent6", "accent6"), ("hyperlink", "hlink"),
          ("followedHyperlink", "folHlink"), ("text1", "dk1"), ("background1", "lt1"), ("text2", "dk2"), ("background2", "lt2")]
VALUES9 = ["00", "0D", "1A", "33", "40", "4D", "66", "80", "99", "A6", "BF", "CC", "D9", "E6", "F2", "FF"]
GRID9_W, GRID9_H = 560, 240  # cell width and exact row height (twips): 28 x 12 pt


def theme9(colors):
    """A theme part whose a:clrScheme has the given slots (every slot an a:srgbClr)."""
    names = ("dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink")
    scheme = "".join(f'<a:{n}><a:srgbClr val="{colors[n]}"/></a:{n}>' for n in names)
    solid = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    return (XML_HEAD + '<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="T9"><a:themeElements>'
            f'<a:clrScheme name="T9">{scheme}</a:clrScheme>'
            '<a:fontScheme name="T9"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>'
            '<a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme>'
            f'<a:fmtScheme name="T9"><a:fillStyleLst>{solid * 3}</a:fillStyleLst><a:lnStyleLst>'
            + f'<a:ln w="6350">{solid}</a:ln>' * 3 + '</a:lnStyleLst><a:effectStyleLst>' + '<a:effectStyle><a:effectLst/></a:effectStyle>' * 3
            + f'</a:effectStyleLst><a:bgFillStyleLst>{solid * 3}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>')


def p9(runs="", pre="", **kw):
    """p8 with `pre` (w:keepNext, w:pageBreakBefore) at the start of the w:pPr, where the schema puts them."""
    x = p8(runs, **kw)
    return x.replace("<w:pPr>", "<w:pPr>" + pre, 1) if pre else x


def grid9(rows, cols, cell_shd):
    """A table of `rows` x `cols` empty cells (GRID9_W twips, exact GRID9_H rows), no borders, whose cell (r, c) has the w:shd
    `cell_shd(r, c)` (0-based)."""
    pr = (f'<w:tblPr><w:tblW w:w="{GRID9_W * cols}" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>' + borders3("tblBorders", hedges(None, None, None))
          + '<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="0" w:type="dxa"/>'
          '<w:bottom w:w="0" w:type="dxa"/><w:right w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr>')
    grid = "".join(f'<w:gridCol w:w="{GRID9_W}"/>' for _ in range(cols))
    tiny = '<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="40" w:lineRule="exact"/></w:pPr></w:p>'
    body = ""
    for r in range(rows):
        tcs = "".join(f'<w:tc><w:tcPr><w:tcW w:w="{GRID9_W}" w:type="dxa"/>{cell_shd(r, c)}</w:tcPr>{tiny}</w:tc>' for c in range(cols))
        body += f'<w:tr><w:trPr><w:trHeight w:val="{GRID9_H}" w:hRule="exact"/></w:trPr>{tcs}</w:tr>'
    return f"<w:tbl>{pr}<w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"


def color_run9(text, color_attrs, size=8):
    return (f'<w:r><w:rPr>{fonts_xml("tnr")}<w:color {color_attrs}/><w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/></w:rPr>'
            f'<w:t xml:space="preserve">{escape(text)}</w:t></w:r>')


def fam_thm9():
    """THM: w:themeShade / w:themeTint on w:shd (w:themeFill with w:themeFillShade / w:themeFillTint), w:color and w:background,
    16 values x 16 theme colour names, with Word's built-in theme (no theme part), the same theme as a part, and a custom theme."""
    out = []
    sets = (("office_nopart", None), ("office_part", OFFICE_THEME9), ("custom", CUSTOM_THEME9))
    for tname, colors in sets:
        def shd(r, c):
            slot, kind = SLOTS9[r // 2][0], ("Shade", "Tint")[r % 2]
            return f'<w:shd w:val="clear" w:color="auto" w:themeFill="{slot}" w:themeFill{kind}="{VALUES9[c]}"/>'
        body = grid9(len(SLOTS9) * 2, len(VALUES9), shd) + para(["AFTER grid"], "tnr", 12)
        out.append(case8(f"thm/shd/{tname}", "THM", {"theme": tname, "rows": "slot x (shade, tint)", "cols": VALUES9}, body,
                         theme=theme9(colors) if colors else None, shdgrid=[len(SLOTS9) * 2, len(VALUES9)]))
    for tname, colors in (sets[0], sets[2]):
        lines = ""
        for si, (slot, _) in enumerate(SLOTS9):
            for kind, letter in (("Shade", "S"), ("Tint", "T")):
                runs = "".join(color_run9(f"{letter}{si:02d}{vi:02d}" + ("" if vi == len(VALUES9) - 1 else " "),
                                          f'w:val="FF00FF" w:themeColor="{slot}" w:theme{kind}="{v}"') for vi, v in enumerate(VALUES9))
                lines += f'<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>{runs}</w:p>'
        out.append(case8(f"thm/color/{tname}", "THM", {"theme": tname, "tokens": "{S|T}{slot index}{value index}, w:val FF00FF"},
                         lines, theme=theme9(colors) if colors else None))
    # which value wins: w:fill / w:val against the theme attributes
    pre_shd = lambda attrs: f'<w:shd w:val="clear" w:color="auto" {attrs}/>'
    prec = [pre_shd('w:fill="FF00FF" w:themeFill="accent1"'), pre_shd('w:fill="FF00FF" w:themeFill="accent1" w:themeFillShade="80"'),
            pre_shd('w:fill="FF00FF" w:themeFillShade="80"'), pre_shd('w:fill="4472C4" w:themeFillShade="80"'),
            pre_shd('w:fill="4472C4" w:themeFillTint="66"'), pre_shd('w:themeFill="accent1" w:themeFillShade="80" w:themeFillTint="66"'),
            '<w:shd w:val="pct50" w:color="000000" w:themeColor="accent1" w:themeShade="80" w:fill="FFFFFF"/>',
            pre_shd('w:themeFill="accent1" w:themeFillShade="80" w:themeFillTint="FF"')]
    body = grid9(1, len(prec), lambda r, c: prec[c])
    texts = [('w:val="FF00FF" w:themeColor="accent1"', "P01"), ('w:val="FF00FF" w:themeShade="80"', "P02"),
             ('w:val="4472C4" w:themeShade="80"', "P03"), ('w:val="4472C4" w:themeTint="66"', "P04"),
             ('w:val="FF00FF" w:themeColor="accent1" w:themeShade="80" w:themeTint="66"', "P05"), ('w:val="auto" w:themeColor="accent1" w:themeShade="80"', "P06")]
    body += ('<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
             + "".join(color_run9(t + " ", a, 12) for a, t in texts) + "</w:p>")
    out.append(case8("thm/precedence", "THM", {"cells": prec, "texts": texts}, body, shdgrid=[1, len(prec)]))
    bgs = [("accent1/shade80", 'w:themeColor="accent1" w:themeShade="80"', None),
           ("accent1/tint66", 'w:themeColor="accent1" w:themeTint="66"', None),
           ("accent2/shadeBF", 'w:themeColor="accent2" w:themeShade="BF"', None),
           ("accent2/tint33", 'w:themeColor="accent2" w:themeTint="33"', None),
           ("dark2/tint99", 'w:themeColor="dark2" w:themeTint="99"', None),
           ("light2/shadeE6", 'w:themeColor="light2" w:themeShade="E6"', None),
           ("accent4/tintCC", 'w:themeColor="accent4" w:themeTint="CC"', None),
           ("custom_accent2/tint80", 'w:themeColor="accent2" w:themeTint="80"', CUSTOM_THEME9),
           ("color_shade80", 'w:color="4472C4" w:themeShade="80"', None)]
    for name, attrs, colors in bgs:
        bg = f"<w:background {attrs}/>"
        out.append(case8(f"thm/bg/{name}", "THM", {"background": bg}, B001_8 + AFTER8, doc_pre=bg, settings_extra="<w:displayBackgroundShape/>",
                         regions={"Lt": (20, 20, 40, 40), "Cm": (290, 410, 310, 430)}, theme=theme9(colors) if colors else None))
    return out


LONG_T = " ".join(f"T{k:03d}" for k in range(1, 21))
LONG_U = " ".join(f"U{k:03d}" for k in range(1, 41))
SHORT_T, SHORT_U = "T001 T002 T003", "U001 U002 U003"
VAN9 = mark8(pre="<w:vanish/>")


def fam_join9():
    """JOIN: a text paragraph P1 (T words) whose mark has w:vanish, followed by P2 (U words), between B001 (8 pt after) and AFTER.
    Each case gives a property to P1 or to P2 (or both, different values) to see which paragraph's property the joined line uses:
    spacing before / after, w:ind, w:jc, line spacing, tab stops, w:pageBreakBefore, w:keepNext; chains of three; font sizes;
    a table, a cell, numbering, a header and the document end."""
    out = []
    J = lambda cid, params, body, **kw: out.append(case8(f"join/{cid}", "JOIN", params, body, **kw))
    frame = lambda *paras: B001_8 + "".join(paras) + AFTER8
    J("ref", {"p1": "no vanish"}, frame(p9(r8(SHORT_T)), p9(r8(SHORT_U))))
    J("base", {}, frame(p9(r8(SHORT_T), mark=VAN9), p9(r8(SHORT_U))))
    J("base_trailing_space", {"p1": "text ends with a space"}, frame(p9(r8(SHORT_T + " "), mark=VAN9), p9(r8(SHORT_U))))
    J("before/p1", {"p1": "before 12"}, frame(p9(r8(SHORT_T), mark=VAN9, before=240), p9(r8(SHORT_U))))
    J("before/p2", {"p2": "before 12"}, frame(p9(r8(SHORT_T), mark=VAN9), p9(r8(SHORT_U), before=240)))
    J("before/both", {"p1": "before 6", "p2": "before 18"}, frame(p9(r8(SHORT_T), mark=VAN9, before=120), p9(r8(SHORT_U), before=360)))
    J("after/p1", {"p1": "after 12"}, frame(p9(r8(SHORT_T), mark=VAN9, after=240), p9(r8(SHORT_U))))
    J("after/p2", {"p2": "after 12"}, frame(p9(r8(SHORT_T), mark=VAN9), p9(r8(SHORT_U), after=240)))
    J("after/ref_p2", {"p1": "no vanish", "p2": "after 12"}, frame(p9(r8(SHORT_T)), p9(r8(SHORT_U), after=240)))
    J("before/ref_p1", {"p1": "no vanish, before 12"}, frame(p9(r8(SHORT_T), before=240), p9(r8(SHORT_U))))
    J("before/ref_p2", {"p1": "no vanish", "p2": "before 12"}, frame(p9(r8(SHORT_T)), p9(r8(SHORT_U), before=240)))
    for who in ("p1", "p2"):
        for name, ind in (("L720", {"left": 720}), ("F720", {"firstLine": 720}), ("L1440H720", {"left": 1440, "hanging": 720}),
                          ("R1440", {"right": 1440})):
            a = p9(r8(LONG_T), mark=VAN9, ind=ind if who == "p1" else None)
            b = p9(r8(LONG_U), ind=ind if who == "p2" else None)
            J(f"ind/{who}/{name}", {who: ind, "text": "P1 20 words, P2 40 words"}, frame(a, b))
    for name, j1, j2 in (("p1center", "center", None), ("p2center", None, "center"), ("p1right_p2left", "right", "left"),
                         ("p1both_p2right", "both", "right")):
        J(f"jc/{name}", {"p1": j1, "p2": j2}, frame(p9(r8(LONG_T), mark=VAN9, jc=j1), p9(r8(LONG_U), jc=j2)))
    for name, a, b in (("p1exact24", dict(line=480, rule="exact"), {}), ("p2exact24", {}, dict(line=480, rule="exact")),
                       ("p1double", dict(line=480, rule="auto"), {})):
        J(f"line/{name}", {"p1": a, "p2": b}, frame(p9(r8(LONG_T), mark=VAN9, **a), p9(r8(LONG_U), **b)))
    for name, t1, t2 in (("p1stop", [("left", 5040)], None), ("p2stop", None, [("left", 5040)]), ("both", [("left", 2880)], [("left", 5040)])):
        a = p9(r8("T001") + TAB8 + r8("T002"), mark=VAN9, tabs=t1)
        b = p9(r8("U001") + TAB8 + r8("U002"), tabs=t2)
        J(f"tab/{name}", {"p1": t1, "p2": t2, "text": "T001<tab>T002 | U001<tab>U002"}, frame(a, b))
    J("pbb/p1", {"p1": "pageBreakBefore"}, frame(p9(r8(SHORT_T), pre="<w:pageBreakBefore/>", mark=VAN9), p9(r8(SHORT_U))))
    J("pbb/p2", {"p2": "pageBreakBefore"}, frame(p9(r8(SHORT_T), mark=VAN9), p9(r8(SHORT_U), pre="<w:pageBreakBefore/>")))
    fill = "".join(p9(r8(f"F{k:03d} f"), line=240, rule="exact") for k in range(1, 58))
    for name, k1, k2 in (("none", "", ""), ("p1", "<w:keepNext/>", ""), ("p2", "", "<w:keepNext/>")):
        body = (fill + p9(r8(SHORT_T), pre=k1, mark=VAN9, line=240, rule="exact") + p9(r8(SHORT_U), pre=k2, line=240, rule="exact")
                + p9(r8("AFTER line"), line=240, rule="exact"))
        J(f"keep/{name}", {"keepNext": name, "fill": "57 exact 12 pt lines, joined line 58, AFTER 59"}, body)
    ind3 = [{"left": 720}, {"left": 1440}, {"left": 2160}]
    J("chain3/ind", {"ind": ind3}, frame(p9(r8(LONG_T), mark=VAN9, ind=ind3[0]), p9(r8(LONG_U), mark=VAN9, ind=ind3[1]),
                                         p9(r8(" ".join(f"V{k:03d}" for k in range(1, 41))), ind=ind3[2])))
    J("chain3/space", {"before": [120, 240, 360], "after": [120, 240, 360]},
      frame(p9(r8(SHORT_T), mark=VAN9, before=120, after=120), p9(r8(SHORT_U), mark=VAN9, before=240, after=240),
            p9(r8("V001 V002"), before=360, after=360)))
    J("chain3/jc", {"jc": ["right", "center", None]}, frame(p9(r8(SHORT_T), mark=VAN9, jc="right"), p9(r8(SHORT_U), mark=VAN9, jc="center"),
                                                            p9(r8("V001 V002"))))
    J("size/p1_24", {"p1": "text 24 pt"}, frame(p9(r8(SHORT_T, size=24), mark=VAN9), p9(r8(SHORT_U))))
    J("size/p2_24", {"p2": "text 24 pt"}, frame(p9(r8(SHORT_T), mark=VAN9), p9(r8(SHORT_U, size=24))))
    J("size/p1mark24", {"p1": "hidden mark 24 pt"}, frame(p9(r8(SHORT_T), mark=mark8(24, pre="<w:vanish/>")), p9(r8(SHORT_U))))
    J("size/p2mark24", {"p2": "mark 24 pt"}, frame(p9(r8(SHORT_T), mark=VAN9), p9(r8(SHORT_U), mark=mark8(24))))
    J("empty_next", {"p2": "empty paragraph"}, frame(p9(r8(SHORT_T), mark=VAN9), p9()))
    tbl = table4([{"cells": [{"paras": [para(["R01C1 cell"], "tnr", 12)], "shade": SHADE4}]}], [9000])
    J("table_next", {"next": "a table"}, frame(p9(r8(SHORT_T), mark=VAN9), tbl))
    cell_join = table4([{"cells": [{"paras": [p9(r8(SHORT_T), mark=VAN9), p9(r8(SHORT_U))], "shade": SHADE4}]},
                        {"cells": [{"paras": [para(["R02C1 cell"], "tnr", 12)]}]}], [9000])
    J("cell/join", {"cell": "P1 vanish + P2 in one cell"}, frame(cell_join))
    cell_end = table4([{"cells": [{"paras": [p9(r8(SHORT_T), mark=VAN9)], "shade": SHADE4}, {"paras": [para(["R01C2 cell"], "tnr", 12)]}]},
                       {"cells": [{"paras": [para(["R02C1 cell"], "tnr", 12)]}, {"paras": [para(["R02C2 cell"], "tnr", 12)]}]}], [4500, 4500])
    J("cell/end", {"cell": "P1 vanish is the cell's last paragraph"}, frame(cell_end))
    J("cell/before_table", {"cell": "P1 vanish, then a table"}, frame(p9(r8(SHORT_T), mark=VAN9, after=240), tbl))
    num = numbering8()
    for name, n1, n2 in (("both", True, True), ("p2", False, True), ("p1", True, False)):
        J(f"num/{name}", {"num": [n1, n2]}, frame(p9(r8(SHORT_T), mark=VAN9, num=n1), p9(r8(SHORT_U), num=n2)), numbering=num)
    J("num/both_long", {"num": [True, True], "text": "P1 20, P2 40 words"}, frame(p9(r8(LONG_T), mark=VAN9, num=True), p9(r8(LONG_U), num=True)),
      numbering=num)
    J("header", {"where": "header P1 vanish + P2"}, p6("B001 body") + p6("B002 body"),
      header=p9(r8("H001 T002"), mark=VAN9) + p9(r8("H101 U002")))
    J("doc_end", {"p1": "the last body paragraph, hidden mark"}, B001_8 + p9(r8(SHORT_T), mark=VAN9))
    return out


SUFF9 = [
    # name, level rPr fonts/size, paragraph text (font, size), lvlText, suff, jc, mark size
    ("tnr12", ("tnr", 12), ("tnr", 12), "%1.", "space", "left", 12),
    ("tnr12_tab", ("tnr", 12), ("tnr", 12), "%1.", "tab", "left", 12),
    ("tnr24", ("tnr", 24), ("tnr", 12), "%1.", "space", "left", 12),
    ("tnr8", ("tnr", 8), ("tnr", 12), "%1.", "space", "left", 12),
    ("tnr18", ("tnr", 18), ("tnr", 12), "%1.", "space", "left", 12),
    ("cal12", ("cal", 12), ("tnr", 12), "%1.", "space", "left", 12),
    ("ari12", ("ari", 12), ("tnr", 12), "%1.", "space", "left", 12),
    ("cou12", ("cou", 12), ("tnr", 12), "%1.", "space", "left", 12),
    ("mal12", ("mal", 12), ("tnr", 12), "%1.", "space", "left", 12),
    ("tnr12_textcal11", ("tnr", 12), ("cal", 11), "%1.", "space", "left", 12),
    ("tnr12_text24", ("tnr", 12), ("tnr", 24), "%1.", "space", "left", 12),
    ("tnr12_mark24", ("tnr", 12), ("tnr", 12), "%1.", "space", "left", 24),
    ("tnr12_nodot", ("tnr", 12), ("tnr", 12), "%1", "space", "left", 12),
    ("tnr12_jcright", ("tnr", 12), ("tnr", 12), "%1.", "space", "right", 12),
    ("tnr12_textspace", ("tnr", 12), ("tnr", 12), "%1. ", "nothing", "left", 12),
    ("cou12_textspace", ("cou", 12), ("tnr", 12), "%1. ", "nothing", "left", 12),
]
FONTS9 = {"tnr": "Times New Roman", "cal": "Calibri", "mal": "Malgun Gothic", "ari": "Arial", "cou": "Courier New"}


def fonts9(font):
    f = FONTS9[font]
    return f'<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{f}" w:cs="{f}"/>'


def rpr9(font, size):
    return f'<w:rPr>{fonts9(font)}<w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/></w:rPr>'


def fam_suff9():
    """SUFF: w:suff="space" after a list number by the number's font and size, the paragraph's text font and size, the mark size,
    lvlText without the dot, w:lvlJc right; and a space typed in w:lvlText with w:suff nothing. Level left 720 hanging 360."""
    out = []
    for name, (nf, ns), (tf, ts), text, suff, jc, msz in SUFF9:
        lvl = (f'<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:suff w:val="{suff}"/><w:lvlText w:val="{text}"/>'
               f'<w:lvlJc w:val="{jc}"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>{rpr9(nf, ns)}</w:lvl>')
        numbering = (XML_HEAD + f'<w:numbering {W_NS}><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="singleLevel"/>{lvl}'
                     '</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>')
        runs = (f'<w:r>{rpr9(tf, ts)}<w:t xml:space="preserve">T001 T002 T003</w:t></w:r>')
        test = p9(runs, num=True, mark=rpr9(tf, msz))
        out.append(case8(f"suff/{name}", "SUFF", {"number": [nf, ns], "text": [tf, ts], "lvlText": text, "suff": suff, "jc": jc, "mark": msz},
                         B001_8 + test + AFTER8, numbering=numbering, chars=True))
    return out


def fam_tabn9():
    """TABN: tab characters after text that starts left of the margin (negative w:ind left), several tabs, a 50 pt default tab
    stop, a negative user tab, a list number that ends left of the margin, a cell."""
    out = []
    t = lambda *parts: "".join((TAB8 if p == "\t" else r8(p)) for p in parts)
    cases = [("L-1440", {"left": -1440}, t("A", "\t", "B001"), None, ""),
             ("L-1080", {"left": -1080}, t("A", "\t", "B001"), None, ""),
             ("L-2160_tabs", {"left": -2160}, t("A", "\t", "B001", "\t", "C001", "\t", "D001", "\t", "E001"), None, ""),
             ("L-1440_def1000", {"left": -1440}, t("A", "\t", "B001", "\t", "C001", "\t", "D001"), None, '<w:defaultTabStop w:val="1000"/>'),
             ("L-1440_user-1080", {"left": -1440}, t("A", "\t", "B001", "\t", "C001"), [("left", -1080)], ""),
             ("L-1440_wide", {"left": -1440}, t("AAAAAAAAA", "\t", "B001"), None, "")]
    for name, ind, runs, tabs, sx in cases:
        body = B001_8 + p9(runs, ind=ind, tabs=tabs) + AFTER8
        c = case8(f"tabn/{name}", "TABN", {"ind": ind, "tabs": tabs, "settings": sx}, body, chars=True)
        if sx:
            c["settings_xml"] = sx
        out.append(c)
    for name, lvl in (("lvlL-1440H0", {"left": -1440, "hanging": 0}), ("lvlL-1080H0", {"left": -1080, "hanging": 0})):
        body = B001_8 + p9(r8("T001 T002"), num=True) + AFTER8
        out.append(case8(f"tabn/num/{name}", "TABN", {"level": lvl}, body, numbering=numbering8(lvl), chars=True))
    tb = table4([{"cells": [{"paras": [p9(t("A", "\t", "B001"), ind={"left": -1440})], "shade": SHADE4},
                            {"paras": [para(["R01C2 cell"], "tnr", 12)]}]}], [3000, 6000])
    out.append(case8("tabn/cell/L-1440", "TABN", {"where": "3000 twip first cell", "ind": {"left": -1440}}, B001_8 + tb + AFTER8, chars=True))
    return out


def all_cases9():
    return fam_thm9() + fam_join9() + fam_suff9() + fam_tabn9()


def write_docx9(path, c):
    """write_docx8, with a w:defaultTabStop override (`settings_xml` holds the replacement element)."""
    if c.get("settings_xml"):
        c = dict(c)
        c["settings_extra"] = c.get("settings_extra", "")
        tmp = path + ".tmp"
        write_docx8(tmp, c)
        with zipfile.ZipFile(tmp) as zin, zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as zout:
            for item in zin.infolist():
                data = zin.read(item.filename)
                if item.filename == "word/settings.xml":
                    data = data.decode("utf-8").replace('<w:defaultTabStop w:val="720"/>', c["settings_xml"]).encode("utf-8")
                zout.writestr(item, data)
        os.remove(tmp)
    else:
        write_docx8(path, c)


def pdf_fill_ops9(page):
    """The exact operands of every non-stroking colour operator (rg, sc, scn) in the page's content streams, in order."""
    import pymupdf  # noqa: F401
    data = page.read_contents().decode("latin-1")
    toks = re.findall(r"[-+]?\d*\.?\d+|/[A-Za-z0-9_.]+|[A-Za-z*'\"]+", data)
    out, stack = [], []
    for t in toks:
        if re.fullmatch(r"[-+]?\d*\.?\d+", t):
            stack.append(t)
            continue
        if t in ("rg", "sc", "scn") and len(stack) >= 3:
            out.append(" ".join(stack[-3:]))
        stack = []
    return out


def chars9(pdf):
    """Every character (spaces too) of every horizontal line on page 1: [[c, origin x, origin y, advance], ...] per line."""
    import pymupdf
    clip_flag = getattr(pymupdf, "TEXT_CLIP", 64)
    out = []
    with pymupdf.open(pdf) as d:
        page = d[0]
        for block in page.get_text("rawdict", flags=pymupdf.TEXTFLAGS_RAWDICT & ~clip_flag)["blocks"]:
            for line in block.get("lines", []):
                row = []
                for s in line.get("spans", []):
                    for ch in s.get("chars", []):
                        b = ch["bbox"]
                        row.append([ch["c"], round(ch["origin"][0], 3), round(ch["origin"][1], 3), round(b[2] - b[0], 3), s["font"], round(s["size"], 2)])
                if row:
                    out.append(row)
    return out


def read_pdf9(pdf, case):
    import pymupdf
    out = read_pdf8(pdf, case)
    with pymupdf.open(pdf) as d:
        page = d[0]
        if case.get("shdgrid"):  # per cell (row-major): the last fill rect over its centre, exact operands, and its rect
            rows, cols = case["shdgrid"]
            dr = page.get_drawings()
            rects = [x for x in dr if x.get("fill") is not None and x["rect"].width < 500]
            x0 = min(x["rect"].x0 for x in rects)
            y0 = min(x["rect"].y0 for x in rects)
            w, h = GRID9_W / 20, GRID9_H / 20
            cells = []
            for r in range(rows):
                row = []
                for c in range(cols):
                    cx, cy = x0 + w * c + w / 2, y0 + h * r + h / 2
                    top = None
                    for x in rects:
                        R = x["rect"]
                        if R.x0 <= cx <= R.x1 and R.y0 <= cy <= R.y1:
                            top = x
                    row.append(None if top is None else [hex_of(top["fill"]), [round(v, 6) for v in top["fill"]]])
                cells.append(row)
            out["ink"]["grid"] = {"x0": round(x0, 3), "y0": round(y0, 3), "cells": cells}
        out["ink"]["fill_ops"] = pdf_fill_ops9(page)[:600]
        if case.get("chars"):
            out["chars"] = chars9(pdf)
    return out


def measure9(directory, out, only=None):
    import datetime
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases9()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # a new instance of our own; other Word windows are not touched
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases), "date": str(datetime.date.today()),
            "generator": "tests/word-oracle/layout_model_cases.py measure9", "file": os.path.basename(out),
            "options": {"PrintHiddenText": bool(word.Options.PrintHiddenText), "PrintBackground": bool(word.Options.PrintBackground)},
            "lines": "as measure8 (rawdict without TEXT_CLIP; [[word, x, y, end, colour hex, span flags]])",
            "chars": "SUFF, TABN: page 1 lines as [[char (spaces too), origin x, origin y, advance, font, size]]",
            "ink": "as measure8; grid (THM shd): x0, y0 of the table and per cell [hex, fill floats] of the last fill over its centre; "
                   "fill_ops: operands of rg/sc/scn in the page 1 content stream (exact text)"}
    records = []
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx9(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": "export: " + str(e)[:300]})
                print(c["id"], "EXPORT FAILED", flush=True)
                continue
            finally:
                doc.Close(SaveChanges=0)
            rec = {"id": c["id"], "family": c["family"], "params": c["params"]}
            rec.update(read_pdf9(pdf, c))
            records.append(rec)
            print(c["id"], rec["pages"], len(rec["lines"]), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    meta["errors"] = sum(1 for r in records if "error" in r)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def theme_shade_tint9(base, kind, value, mode="floor"):
    """MS-OI29500 2.1.72 model: HSL (0..1), L' = L·v/255 (shade) or L·v/255 + 1 − v/255 (tint), back to RGB, each channel
    floor(x·255) ("floor") or round ("round")."""
    import colorsys
    import math
    r, g, b = (int(base[i:i + 2], 16) / 255 for i in (0, 2, 4))
    h, l, s = colorsys.rgb_to_hls(r, g, b)
    k = value / 255
    l2 = l * k if kind == "shade" else l * k + 1 - k
    return tuple(min(255, math.floor(c * 255 + (0.5 if mode == "round" else 1e-9))) for c in colorsys.hls_to_rgb(h, l2, s))


def thm_samples9(rows):
    """(source, case id, base hex, shade/tint, value, measured hex) for every THM grid cell and coloured token."""
    out = []
    for r in rows:
        theme = CUSTOM_THEME9 if "custom" in r["id"] else OFFICE_THEME9
        if r["id"].startswith("thm/shd/"):
            for ri, row in enumerate(r["ink"]["grid"]["cells"]):
                for ci, c in enumerate(row):
                    out.append(("shd", r["id"], theme[SLOTS9[ri // 2][1]], ("shade", "tint")[ri % 2], int(VALUES9[ci], 16), c[0]))
        if r["id"].startswith("thm/color/"):
            for x in r["lines"]:
                for w in x["w"]:
                    if len(w[0]) == 5 and w[0][0] in "ST" and w[0][1:].isdigit():
                        si, vi = int(w[0][1:3]), int(w[0][3:5])
                        out.append(("color", r["id"], theme[SLOTS9[si][1]], "shade" if w[0][0] == "S" else "tint", int(VALUES9[vi], 16), w[4]))
    return out


def analyze9(path):
    import collections
    meta, rows = load(path)
    print("meta", meta)
    errors = [r for r in rows if "error" in r]
    print("errors", len(errors), [(r["id"], r["error"][:80]) for r in errors])
    ok = lambda fam: [r for r in rows if r["family"] == fam and "error" not in r]

    print("\n== THM: grids (rows: slot, S/T; columns VALUES9)")
    for r in ok("THM"):
        if r["id"].startswith("thm/shd/"):
            print(f"  {r['id']}")
            for ri, row in enumerate(r["ink"]["grid"]["cells"]):
                print(f"     {SLOTS9[ri // 2][0][:10]:10s} {'ST'[ri % 2]} " + " ".join(c[0] for c in row))
    samples = thm_samples9(ok("THM"))
    uniq, clash = {}, 0
    for s in samples:
        key = (s[2], s[3], s[4])
        if key in uniq and uniq[key] != s[5]:
            clash += 1
        uniq.setdefault(key, s[5])
    print(f"  samples {len(samples)}, distinct (base, kind, value) {len(uniq)}, disagreeing between w:shd / w:color / theme part: {clash}")
    for mode in ("floor", "round"):
        hist, bad = collections.Counter(), []
        for (base, kind, v), meas in uniq.items():
            got = theme_shade_tint9(base, kind, v, mode)
            d = [int(meas[i * 2:i * 2 + 2], 16) - got[i] for i in range(3)]
            hist.update(d)
            if any(d):
                bad.append((base, kind, f"{v:02X}", meas, "%02X%02X%02X" % got))
        print(f"  HSL model, {mode}: channel residual (measured - model) {dict(sorted(hist.items()))}; triples off {len(bad)}/{len(uniq)}; e.g. {bad[:4]}")
    for r in ok("THM"):
        if r["id"] == "thm/precedence":
            print("  precedence cells", [(p, c[0]) for p, c in zip(r["params"]["cells"], r["ink"]["grid"]["cells"][0])])
            print("  precedence text", [(w[0], w[4]) for x in r["lines"] for w in x["w"]])
        if r["id"].startswith("thm/bg/"):
            bg = r["params"]["background"]
            m_ = re.search(r'themeColor="(\w+)"', bg)
            kv = re.search(r'theme(Shade|Tint)="(\w+)"', bg)
            model = ""
            if m_ and kv:
                theme = CUSTOM_THEME9 if "custom" in r["id"] else OFFICE_THEME9
                base = theme[dict(SLOTS9)[m_.group(1)]]
                kind, v = kv.group(1).lower(), int(kv.group(2), 16)
                model = f"cell/text {uniq.get((base, kind, v))} model(floor) {'%02X%02X%02X' % theme_shade_tint9(base, kind, v)}"
            print(f"  {r['id']:30s} page fill {r['drawings'][0][1][0][4]} ops {r['ink']['fill_ops'][:1]} {model}")

    print("\n== JOIN: lines (page, baseline, first words @x, last word end); AFTER - B001")
    for r in ok("JOIN"):
        w = _words8(r)
        d = round(w["AFTER"][1] - w["B001"][1], 2) if "AFTER" in w and "B001" in w else None
        print(f"  {r['id']:28s} pages {r['pages']} AFTER-B001 {d}")
        lines = r["lines"] if not r["id"].startswith("join/keep") else r["lines"][-3:]
        for x in lines:
            ws = x["w"]
            if ws[0][0] in ("B001", "AFTER") and not r["id"].startswith("join/keep"):
                continue
            print(f"     p{x['p']} y {ws[0][2]:7.2f} " + " ".join(f"{q[0]}@{q[1]:.2f}" for q in ws[:3])
                  + (f" .. {ws[-1][0]}@{ws[-1][1]:.2f}-{ws[-1][3]:.2f}" if len(ws) > 3 else ""))

    print("\n== SUFF: number glyphs, suffix (space) advance, first text x")
    for r in ok("SUFF"):
        line = next(l_ for l_ in r["chars"] if l_[0][0] in "123456789")
        sp = next((c for c in line if c[0] == " "), None)
        t = next(c for c in line if c[0] == "T")
        num_end = sp[1] if sp else t[1]
        print(f"  {r['id']:24s} number {line[0][1]:.3f}..{num_end:.3f} size {line[0][5]} font {line[0][4]:18s} space adv {sp[3] if sp else None}"
              f" ({(sp[3] / line[0][5]) if sp else 0:.4f} em)  text x {t[1]:.3f}  text - (space x + advance) {t[1] - num_end - (sp[3] if sp else 0):+.3f}")

    print("\n== TABN: characters of the test line (x, advance)")
    for r in ok("TABN"):
        row = [c for l_ in r["chars"] for c in l_ if not "".join(q[0] for q in l_).startswith(("B001 before", "AFTER", "R01C2"))]
        print(f"  {r['id']:26s} " + " ".join(f"{c[0]}@{c[1]:.3f}" for c in row if c[0] != " "))


# ---------------------------------------------------------------- 10th round: text highlight (HIL), footnote leftovers (NOTE10)
# docs/office/word-layout-model.md §4.15 (HIL, record 190) and §4.4 "10차" (NOTE10: the space after on a continued page with its
# own reference, the endnote separator, the separator paragraph's line spacing).

HIL_COLORS = ["yellow", "green", "cyan", "magenta", "blue", "red", "darkBlue", "darkCyan", "darkGreen", "darkMagenta", "darkRed",
              "darkYellow", "darkGray", "lightGray", "black", "white"]
HIL_SPACINGS = {"single": (240, "auto"), "mult15": (360, "auto"), "exact24": (480, "exact"), "exact10": (200, "exact"),
                "atleast24": (480, "atLeast")}
HIL_FONTS = [("tnr", 12, "la"), ("cal", 11, "la"), ("mal", 12, "ko"), ("tnr", 20, "la")]


def hrun10(text, font, size, color=None, extra=""):
    """A run of `text` in `font` at `size` pt, highlighted in `color` (a w:highlight value) when given; `extra` goes in its w:rPr."""
    hl = f'<w:highlight w:val="{color}"/>' if color else ""
    return (f'<w:r><w:rPr>{fonts_xml(font)}{extra}<w:sz w:val="{half(size)}"/><w:szCs w:val="{half(size)}"/>{hl}</w:rPr>'
            f'<w:t xml:space="preserve">{escape(text)}</w:t></w:r>')


def hpara10(runs, line=240, rule="auto", before=0, after=0):
    return (f'<w:p><w:pPr><w:spacing w:before="{before}" w:after="{after}" w:line="{line}" w:lineRule="{rule}"/></w:pPr>'
            + "".join(runs) + "</w:p>")


def fam_hil10():
    """HIL: one highlighted run between plain ones (`B001 plain ` + `HIGH lighted` + ` TAIL end`), with a plain line above and
    below. Fonts x line spacings; then a taller run on the line (highlighted or not), superscript, w:position, a run across a
    line break, paragraph spacing, a table cell, and the 16 highlight colours."""
    out = []
    for font, size, script in HIL_FONTS:
        hi = "HIGH 가나다" if script == "ko" else "HIGH lighted"
        for name, (line, rule) in HIL_SPACINGS.items():
            body = (hpara10([hrun10("A001 above line", font, size)], line, rule)
                    + hpara10([hrun10("B001 plain ", font, size), hrun10(hi, font, size, "yellow"), hrun10(" TAIL end", font, size)], line, rule)
                    + hpara10([hrun10("C001 below line", font, size)], line, rule))
            out.append(case2(f"hil/{font}{size}/{name}", "HIL", {"font": font, "size": size, "spacing": name}, body, font, size,
                             pixel=False) | {"chars": True})
    t = lambda *runs: hpara10([hrun10("A001 above line", "tnr", 12)]) + hpara10(list(runs)) + hpara10([hrun10("C001 below line", "tnr", 12)])
    extra = {
        "tall_hl": t(hrun10("B001 plain ", "tnr", 12), hrun10("HIGH big", "tnr", 24, "yellow"), hrun10(" TAIL end", "tnr", 12)),
        "tall_plain": t(hrun10("B001 plain ", "tnr", 12), hrun10("HIGH lighted", "tnr", 12, "yellow"), hrun10(" BIG tall", "tnr", 24)),
        "sup": t(hrun10("B001 plain ", "tnr", 12), hrun10("HIGH sup", "tnr", 12, "yellow", '<w:vertAlign w:val="superscript"/>'), hrun10(" TAIL end", "tnr", 12)),
        "pos6": t(hrun10("B001 plain ", "tnr", 12), hrun10("HIGH raised", "tnr", 12, "yellow", '<w:position w:val="12"/>'), hrun10(" TAIL end", "tnr", 12)),
        "wrap": t(hrun10("B001 plain ", "tnr", 12), hrun10("HIGH " + " ".join(["wrapped"] * 22) + " LAST", "tnr", 12, "yellow"), hrun10(" TAIL end", "tnr", 12)),
        "spaces": t(hrun10("B001 plain", "tnr", 12), hrun10("   HIGH   ", "tnr", 12, "yellow"), hrun10("TAIL end", "tnr", 12)),
        "beforeafter": hpara10([hrun10("A001 above line", "tnr", 12)]) + hpara10([hrun10("B001 plain ", "tnr", 12), hrun10("HIGH lighted", "tnr", 12, "yellow"), hrun10(" TAIL end", "tnr", 12)], before=240, after=240)
                       + hpara10([hrun10("C001 below line", "tnr", 12)]),
        "colors": hpara10([hrun10("A001 above line", "tnr", 12)])
                  + "".join(hpara10([hrun10(f"K{k + 1:03d} ", "tnr", 12), hrun10(f"COLOR {c}", "tnr", 12, c)]) for k, c in enumerate(HIL_COLORS)),
        "cell": table2([("", [hpara10([hrun10("B001 plain ", "tnr", 12), hrun10("HIGH lighted", "tnr", 12, "yellow"), hrun10(" TAIL end", "tnr", 12)])], None)], 4, 100)
                + hpara10([hrun10("C001 below line", "tnr", 12)]),
        "justify": hpara10([hrun10("A001 above line", "tnr", 12)]) + '<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:jc w:val="both"/></w:pPr>'
                   + hrun10("B001 plain ", "tnr", 12) + hrun10("HIGH " + " ".join(["justified"] * 20), "tnr", 12, "yellow") + hrun10(" TAIL end", "tnr", 12) + "</w:p>",
    }
    for name, body in extra.items():
        out.append(case2(f"hil/x/{name}", "HIL", {"variant": name}, body, "tnr", 12) | {"chars": True})
    return out


NOTE10_REF = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="{}"/></w:r>'
NOTE10_MARK = ('<w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="20"/>'
               '<w:vertAlign w:val="superscript"/></w:rPr><w:{}Ref/></w:r>')


def note_paras10(first, count, kind="footnote", font="tnr", size=10):
    paras = []
    for k in range(first, first + count):
        items = [("raw", NOTE10_MARK.format(kind))] if k == first else []
        items.append(f"N{k:03d} note {SAMPLE['la']}")
        paras.append(para(items, font, size))
    return paras


def fam_note10():
    """NOTE10. (refafter) a 60-line note referenced in P001 continues on page 2; P001's space after is 0, 8 or 20 pt (the
    continued page's room, §4.4 (c)). (own) the same with a second, 2-line note referenced in P020 (on page 2): P001 after a,
    P020 after b. (sepline) the separator paragraphs at exact 24 pt, double, or exact 6 pt. (end) an endnote of 3 lines under
    10 body lines; endnote separator space after 0 or 6 pt, note text TNR 10 or Malgun Gothic 10."""
    out = []
    def body(after1=0, ref2=None, after2=0, lines=100):
        ps = []
        for k in range(1, lines + 1):
            items = [f"P{k:03d} {SAMPLE['la']}"]
            after = 0
            if k == 1:
                items.append(("raw", NOTE10_REF.format(1)))
                after = after1
            if ref2 and k == ref2:
                items.append(("raw", NOTE10_REF.format(2)))
                after = after2
            ps.append(para(items, "tnr", 12, after=after))
        return "".join(ps)
    for a in (0, 160, 400):
        out.append(case2(f"note10/refafter/a{a:03d}", "NOTE10", {"kind": "refafter", "after1": a}, body(a), "tnr", 12,
                         notes=[(1, note_paras10(1, 60))]))
    for a, b in ((0, 0), (0, 400), (400, 0), (400, 400)):
        out.append(case2(f"note10/own/a{a:03d}b{b:03d}", "NOTE10", {"kind": "own", "after1": a, "after2": b},
                         body(a, 20, b), "tnr", 12, notes=[(1, note_paras10(1, 60)), (2, note_paras10(61, 2))]))
    for name, (line, rule) in {"exact24": (480, "exact"), "double": (480, "auto"), "exact6": (120, "exact")}.items():
        sep = ('<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:before="0" w:after="0" '
               f'w:line="{line}" w:lineRule="{rule}"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote>'
               '<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:spacing w:before="0" w:after="0" '
               f'w:line="{line}" w:lineRule="{rule}"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>')
        out.append(case2(f"note10/sepline/{name}", "NOTE10", {"kind": "sepline", "line": line, "rule": rule}, body(), "tnr", 12,
                         notes=[(1, note_paras10(1, 60))], sep="default") | {"sep_xml": sep})
    for font in ("tnr", "mal"):
        for after in (0, 120):
            ps = []
            for k in range(1, 11):
                items = [f"P{k:03d} {SAMPLE['la']}"]
                if k == 1:
                    items.append(("raw", '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:endnoteReference w:id="1"/></w:r>'))
                ps.append(para(items, "tnr", 12))
            out.append(case2(f"note10/end/{font}10/a{after:03d}", "NOTE10", {"kind": "end", "font": font, "after": after},
                             "".join(ps), "tnr", 12) | {"endnotes": [(1, note_paras10(1, 3, "endnote", font, 10))], "end_after": after})
    return out


def fam_area10():
    """NOTE10 area: which paragraph's space after the note area takes. (cont/aX) every paragraph X after, a 60-line note from P001
    continued on page 2 with no reference of its own; (cont_own) every paragraph 20 pt after but P010, which refers to a 2-line
    note, 0; (own/first0) one 3-line note from P005 (after 0), every other paragraph 20 pt; (own/first20) the reverse."""
    out = []
    def body(afters, refs, lines=100):
        ps = []
        for k in range(1, lines + 1):
            items = [f"P{k:03d} {SAMPLE['la']}"]
            if k in refs:
                items.append(("raw", NOTE10_REF.format(refs[k])))
            ps.append(para(items, "tnr", 12, after=afters(k)))
        return "".join(ps)
    for a in (0, 160, 400):
        out.append(case2(f"note10/area/cont_a{a:03d}", "NOTE10", {"kind": "area", "all_after": a},
                         body(lambda k, a=a: a, {1: 1}), "tnr", 12, notes=[(1, note_paras10(1, 60))]))
    out.append(case2("note10/area/cont_own", "NOTE10", {"kind": "area", "all_after": 400, "p010_after": 0},
                     body(lambda k: 0 if k == 10 else 400, {1: 1, 10: 2}), "tnr", 12,
                     notes=[(1, note_paras10(1, 60)), (2, note_paras10(61, 2))]))
    out.append(case2("note10/area/own_first0", "NOTE10", {"kind": "area", "all_after": 400, "p005_after": 0},
                     body(lambda k: 0 if k == 5 else 400, {5: 1}, 40), "tnr", 12, notes=[(1, note_paras10(1, 3))]))
    out.append(case2("note10/area/own_first20", "NOTE10", {"kind": "area", "all_after": 0, "p005_after": 400},
                     body(lambda k: 400 if k == 5 else 0, {5: 1}, 80), "tnr", 12, notes=[(1, note_paras10(1, 3))]))
    return out


def all_cases10():
    return fam_hil10() + fam_note10() + fam_area10()


def write_docx10(path, c):
    """write_docx, with `sep_xml` replacing the footnote separators and `endnotes` (with `end_after`, the endnote separators'
    space after in twips) as word/endnotes.xml."""
    write_docx(path, c)
    if not c.get("sep_xml") and not c.get("endnotes"):
        return
    tmp = path + ".tmp"
    os.replace(path, tmp)
    with zipfile.ZipFile(tmp) as zin, zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as zout:
        for item in zin.infolist():
            data = zin.read(item.filename).decode("utf-8") if item.filename.endswith((".xml", ".rels")) else zin.read(item.filename)
            if item.filename == "word/footnotes.xml" and c.get("sep_xml"):
                start = data.index('<w:footnote w:type="separator"')
                end = data.index("</w:footnote>", data.index('w:type="continuationSeparator"')) + len("</w:footnote>")
                data = data[:start] + c["sep_xml"] + data[end:]
            if c.get("endnotes"):
                if item.filename == "word/_rels/document.xml.rels":
                    data = data.replace("</Relationships>", '<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes" Target="endnotes.xml"/></Relationships>')
                if item.filename == "[Content_Types].xml":
                    data = data.replace("</Types>", '<Override PartName="/word/endnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml"/></Types>')
                if item.filename == "word/settings.xml":
                    data = data.replace("<w:compat>", '<w:endnotePr><w:endnote w:id="-1"/><w:endnote w:id="0"/></w:endnotePr><w:compat>')
            zout.writestr(item, data.encode("utf-8") if isinstance(data, str) else data)
        if c.get("endnotes"):
            a = c.get("end_after", 0)
            sp = f'<w:pPr><w:spacing w:before="0" w:after="{a}" w:line="240" w:lineRule="auto"/></w:pPr>'
            body = "".join(f'<w:endnote w:id="{eid}">{"".join(paras)}</w:endnote>' for eid, paras in c["endnotes"])
            zout.writestr("word/endnotes.xml", XML_HEAD + f'<w:endnotes {W_NS}><w:endnote w:type="separator" w:id="-1"><w:p>{sp}'
                          '<w:r><w:separator/></w:r></w:p></w:endnote><w:endnote w:type="continuationSeparator" w:id="0"><w:p>'
                          f'{sp}<w:r><w:continuationSeparator/></w:r></w:p></w:endnote>{body}</w:endnotes>')
    os.remove(tmp)


def read_pdf10(pdf, case):
    out = read_pdf8(pdf, case)
    if case.get("chars"):
        out["chars"] = chars9(pdf)
    return out


def measure10(directory, out, only=None):
    import datetime
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases10()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # a new instance of our own; other Word windows are not touched
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": len(cases), "date": str(datetime.date.today()),
            "generator": "tests/word-oracle/layout_model_cases.py measure10", "file": os.path.basename(out),
            "options": {"PrintBackground": bool(word.Options.PrintBackground)},
            "lines": "as measure8 (rawdict without TEXT_CLIP; [[word, x, y, end, colour hex, span flags]])",
            "chars": "HIL: page 1 lines as [[char (spaces too), origin x, origin y, advance, font, size]]",
            "drawings": "as measure8: per page [x0, y0, x1, y1, fill hex, stroke hex, stroke width] in drawing order"}
    records = []
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write_docx10(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": "export: " + str(e)[:300]})
                print(c["id"], "EXPORT FAILED", flush=True)
                continue
            finally:
                doc.Close(SaveChanges=0)
            rec = {"id": c["id"], "family": c["family"], "params": c["params"]}
            rec.update(read_pdf10(pdf, c))
            records.append(rec)
            print(c["id"], rec["pages"], len(rec["lines"]), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    meta["errors"] = sum(1 for r in records if "error" in r)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def build10(directory):
    os.makedirs(directory, exist_ok=True)
    for c in all_cases10():
        write_docx10(os.path.join(directory, c["id"].replace("/", "_") + ".docx"), c)


def main():
    if len(sys.argv) in (4, 5) and sys.argv[1] == "measure10":
        measure10(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    elif len(sys.argv) == 3 and sys.argv[1] == "build10":
        build10(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure9":
        measure9(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    elif len(sys.argv) == 3 and sys.argv[1] == "analyze9":
        analyze9(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure8":
        measure8(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    elif len(sys.argv) == 3 and sys.argv[1] == "analyze8":
        analyze8(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure7":
        measure7(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    elif len(sys.argv) == 3 and sys.argv[1] == "analyze7":
        analyze7(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure6":
        measure6(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    elif len(sys.argv) == 3 and sys.argv[1] == "analyze6":
        analyze6(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure5":
        measure5(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    elif len(sys.argv) == 3 and sys.argv[1] == "analyze5":
        analyze5(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure4":
        measure4(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    elif len(sys.argv) == 3 and sys.argv[1] == "analyze4":
        analyze4(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure3":
        measure3(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    elif len(sys.argv) == 3 and sys.argv[1] == "analyze3":
        analyze3(sys.argv[2])
    elif len(sys.argv) == 4 and sys.argv[1] == "measure2":
        measure2(sys.argv[2], sys.argv[3])
    elif len(sys.argv) == 3 and sys.argv[1] == "analyze2":
        analyze2(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "build":
        build(sys.argv[2])
    elif len(sys.argv) == 4 and sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3])
    elif len(sys.argv) == 3 and sys.argv[1] == "analyze":
        analyze(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "fit":
        fit(sys.argv[2])
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
