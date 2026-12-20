# -*- coding: utf-8 -*-
"""Measure Word's answers for crossed DOCX test conditions (docs/office/word-axes.md).

    python -I tests/word-oracle/word_axes.py docs/office/word-axes.jsonl            # measure every case
    python -I tests/word-oracle/word_axes.py docs/office/word-axes.jsonl --only flow/ # measure some cases (no write)
    python -I tests/word-oracle/word_axes.py --reopen DIR docs/office/word-axes.reopen.jsonl

Every case is generated here from condition axes as a compact document description (`doc`). Python and the Rust replay
(crates/formats/docx/src/word_axes.rs) both serialize that description into the same WordprocessingML parts; the SHA-256 of
each part is stored with the case, and the replay refuses to run when its bytes differ. No expected value is written by
hand: every expected value in the output is what this Word laid out or saved.

- layout: page x font x line spacing x paragraph spacing x length x widow control, and page breaks, tables that cross
  pages, one and two columns, headers and footers (default, first, even), short and long footnotes. Word opens the file;
  the truth is the page count, the page, line count and column of every marked paragraph (Range.Information), and the
  header, footer and footnote tokens on every page of Word's PDF export.
- edit: text replace and insert, run formatting, highlight, alignment, paragraph insert and removal, table insert,
  cell text and cell merge, at crossed positions (inside a run, across a format boundary, at a boundary) in Latin and
  Korean text, in the body and in table cells. Word makes the same edit and saves; the truth is the body structure read
  back from Word's saved document.xml.

Self-checks: the page setup, columns, fonts, spacing, sections, notes and headers Word reads back must equal the case;
the PDF page count and marker pages must equal Range.Information; Word's unedited save must read back as the input.

--reopen: opens each product output written by the Rust replay (DLT_WORD_AXES_OUT=DIR) in Word, records whether Word
opened it and whether Word's reading of the body equals the product's own.

Word runs in its own DispatchEx instance, invisible, alerts off, quit in `finally`; the user's Word is never touched.
Needs pywin32 and PyMuPDF. Python: C:/Users/user/AppData/Local/Programs/Python/Python314/python.exe -I.
"""
import datetime
import hashlib
import json
import os
import re
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
NSW = "{%s}" % W

LATIN = ("alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec "
         "romeo sierra tango uniform victor whiskey xray yankee zulu").split()
KOREAN = ("가을 하늘 바람 나무 구름 시냇물 들판 마을 노래 이야기 사람 햇살 저녁 아침 바다 산길 꽃잎 별빛 도서관 연구 "
          "문서 배치 시험 결과 문단 글꼴").split()
FONTS = {"la": ("Times New Roman", "Malgun Gothic"), "ko": ("Malgun Gothic", "Malgun Gothic")}
PAGES = {"A4": (11906, 16838), "Letter": (12240, 15840)}
SPACINGS = {"single": (240, "auto"), "1.5": (360, "auto"), "exact18": (360, "exact")}
MARKER = re.compile(r"^(P\d{3}|R\d{2}C\d)(?=[ \r\x07]|$)")
TOKEN = re.compile(r"\b(HDR[A-Z]+|FTR[A-Z]+|N\d+w\d{3})\b")


# ---------------------------------------------------------------- shared document description -> parts
# The Rust replay has a line-for-line copy of everything in this section; the part hashes keep the two equal.

def words(script, seed, count):
    pool = KOREAN if script == "ko" else LATIN
    return " ".join(pool[(seed * 7 + i) % len(pool)] for i in range(count))


def esc(text):
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def para_text(p):
    if "runs" in p:
        return "".join(t for t, _ in p["runs"])
    seed = int(re.sub(r"\D", "", p["m"]) or "0")
    return p["m"] + (" " + words(p["s"], seed, p["w"]) if p["w"] else "")


def rpr(props):
    out = ""
    if props.get("b"):
        out += "<w:b/>"
    if props.get("i"):
        out += "<w:i/>"
    if "color" in props:
        out += '<w:color w:val="%s"/>' % props["color"]
    if "sz" in props:
        out += '<w:sz w:val="%d"/>' % props["sz"]
    return "<w:rPr>%s</w:rPr>" % out if out else ""


def run(text, props):
    return '<w:r>%s<w:t xml:space="preserve">%s</w:t></w:r>' % (rpr(props), esc(text))


def expand(blocks):
    out = []
    for b in blocks:
        if "range" in b:
            first, count, w, s = b["range"]
            out.extend({"m": "P%03d" % n, "w": w, "s": s} for n in range(first, first + count))
        else:
            out.append(b)
    return out


def paragraph_xml(p, sect=""):
    ppr = ""
    if p.get("brk") == "before":
        ppr += "<w:pageBreakBefore/>"
    if "jc" in p:
        ppr += '<w:jc w:val="%s"/>' % p["jc"]
    ppr += sect
    body = ""
    if p.get("brk") == "start":
        body += '<w:r><w:br w:type="page"/></w:r>'
    if "runs" in p:
        body += "".join(run(t, props) for t, props in p["runs"])
    else:
        body += run(para_text(p), {})
    if "note" in p:
        body += '<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="%d"/></w:r>' % p["note"]
    if p.get("brk") == "end":
        body += '<w:r><w:br w:type="page"/></w:r>'
    return "<w:p>%s%s</w:p>" % ("<w:pPr>%s</w:pPr>" % ppr if ppr else "", body)


def table_xml(t):
    grid = "".join('<w:gridCol w:w="%d"/>' % w for w in t["grid"])
    rows = ""
    for r, row in enumerate(t["rows"]):
        trpr = ""
        if t.get("cant_split"):
            trpr += "<w:cantSplit/>"
        if t.get("header") and r == 0:
            trpr += "<w:tblHeader/>"
        cells = ""
        col = 0
        for c in row:
            span = c.get("span", 1)
            width = sum(t["grid"][col:col + span])
            col += span
            tcpr = '<w:tcW w:w="%d" w:type="dxa"/>' % width
            if span > 1:
                tcpr += '<w:gridSpan w:val="%d"/>' % span
            if c.get("vmerge") == "restart":
                tcpr += '<w:vMerge w:val="restart"/>'
            elif c.get("vmerge") == "continue":
                tcpr += "<w:vMerge/>"
            content = paragraph_xml(c) if c.get("vmerge") != "continue" else "<w:p/>"
            cells += "<w:tc><w:tcPr>%s</w:tcPr>%s</w:tc>" % (tcpr, content)
        rows += "<w:tr>%s%s</w:tr>" % ("<w:trPr>%s</w:trPr>" % trpr if trpr else "", cells)
    return ('<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr>'
            "<w:tblGrid>%s</w:tblGrid>%s</w:tbl>" % (grid, rows))


KINDS = ("default", "first", "even")


def hf_xml(tag, token, lines):
    paras = "".join('<w:p><w:r><w:t xml:space="preserve">%s %d</w:t></w:r></w:p>' % (token, k) for k in range(1, lines + 1))
    return '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:%s xmlns:w="%s" xmlns:r="%s">%s</w:%s>' % (tag, W, R, paras, tag)


def sect_xml(sec, refs):
    out = "".join('<w:%sReference w:type="%s" r:id="%s"/>' % (tag, kind, rid) for tag, kind, rid in refs)
    if sec.get("type"):
        out += '<w:type w:val="%s"/>' % sec["type"]
    w, h = sec["page"]
    top, right, bottom, left, header, footer = sec["margins"]
    out += '<w:pgSz w:w="%d" w:h="%d"/>' % (w, h)
    out += '<w:pgMar w:top="%d" w:right="%d" w:bottom="%d" w:left="%d" w:header="%d" w:footer="%d" w:gutter="0"/>' % (
        top, right, bottom, left, header, footer)
    out += '<w:cols w:num="2" w:space="720"/>' if sec.get("cols", 1) == 2 else '<w:cols w:space="720"/>'
    if sec.get("title_pg"):
        out += "<w:titlePg/>"
    out += '<w:docGrid w:linePitch="360"/>'
    return "<w:sectPr>%s</w:sectPr>" % out


def build_parts(doc):
    """The package parts of a document description, as UTF-8 bytes by part name."""
    ascii_font, ea_font = doc["font"]
    size = doc["size"]
    before, after, line, rule = doc["spacing"]
    rels = ['<Relationship Id="rId1" Type="%s/styles" Target="styles.xml"/>' % R,
            '<Relationship Id="rId2" Type="%s/settings" Target="settings.xml"/>' % R]
    overrides = ['<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>',
                 '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>',
                 '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>']
    parts = {}
    notes = doc.get("notes", [])
    if notes:
        rels.append('<Relationship Id="rId3" Type="%s/footnotes" Target="footnotes.xml"/>' % R)
        overrides.append('<Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>')
        sep = ('<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote>'
               '<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>')
        body = "".join(
            '<w:footnote w:id="%d"><w:p><w:pPr><w:pStyle w:val="FootnoteText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteRef/></w:r>%s</w:p></w:footnote>'
            % (n["id"], run(" " + " ".join("N%dw%03d" % (n["id"], k) for k in range(1, n["w"] + 1)), {})) for n in notes)
        parts["word/footnotes.xml"] = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:footnotes xmlns:w="%s" xmlns:r="%s">%s%s</w:footnotes>' % (W, R, sep, body)
    body = ""
    hf_number = 0
    sections = doc["sections"]
    for si, sec in enumerate(sections):
        refs = []
        for tag, key, token in (("header", "headers", "HDR"), ("footer", "footers", "FTR")):
            for kind in KINDS:
                lines = sec.get(key, {}).get(kind)
                if not lines:
                    continue
                hf_number += 1
                name = "%s%d.xml" % (tag, hf_number)
                rid = "rIdH%d" % hf_number
                parts["word/" + name] = hf_xml("hdr" if tag == "header" else "ftr", token + {"default": "DEF", "first": "FIRST", "even": "EVEN"}[kind], lines)
                rels.append('<Relationship Id="%s" Type="%s/%s" Target="%s"/>' % (rid, R, tag, name))
                overrides.append('<Override PartName="/word/%s" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.%s+xml"/>' % (name, tag))
                refs.append((tag, kind, rid))
        blocks = expand(sec["blocks"])
        last = si == len(sections) - 1
        for bi, b in enumerate(blocks):
            if "grid" in b:
                body += table_xml(b)
            elif not last and bi == len(blocks) - 1:
                body += paragraph_xml(b, sect_xml(sec, refs))
            else:
                body += paragraph_xml(b)
        if last:
            body += sect_xml(sec, refs)
    parts["word/document.xml"] = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:document xmlns:w="%s" xmlns:r="%s"><w:body>%s</w:body></w:document>' % (W, R, body)
    widow = {None: "", True: "<w:widowControl/>", False: '<w:widowControl w:val="0"/>'}[doc.get("widow")]
    borders = "".join('<w:%s w:val="single" w:sz="4" w:space="0" w:color="auto"/>' % e for e in ("top", "left", "bottom", "right", "insideH", "insideV"))
    parts["word/styles.xml"] = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:styles xmlns:w="%s"><w:docDefaults><w:rPrDefault><w:rPr>'
        '<w:rFonts w:ascii="%s" w:eastAsia="%s" w:hAnsi="%s" w:cs="%s"/><w:sz w:val="%d"/><w:szCs w:val="%d"/>'
        '<w:lang w:val="en-US" w:eastAsia="ko-KR" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>%s'
        '<w:spacing w:before="%d" w:after="%d" w:line="%d" w:lineRule="%s"/></w:pPr></w:pPrDefault></w:docDefaults>'
        '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>'
        '<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style>'
        '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/>'
        '<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
        '<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:uiPriority w:val="39"/>'
        '<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders>%s</w:tblBorders></w:tblPr></w:style>'
        '<w:style w:type="paragraph" w:styleId="FootnoteText"><w:name w:val="footnote text"/><w:basedOn w:val="Normal"/>'
        '<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>'
        '<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:basedOn w:val="DefaultParagraphFont"/>'
        '<w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style></w:styles>'
        % (W, ascii_font, ea_font, ascii_font, ascii_font, size, size, widow, before, after, line, rule, borders))
    settings = '<w:defaultTabStop w:val="720"/>'
    if doc.get("even_odd"):
        settings += "<w:evenAndOddHeaders/>"
    settings += '<w:characterSpacingControl w:val="doNotCompress"/>'
    if notes:
        settings += '<w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr>'
    settings += '<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat>'
    parts["word/settings.xml"] = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:settings xmlns:w="%s">%s</w:settings>' % (W, settings)
    parts["word/_rels/document.xml.rels"] = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">%s</Relationships>'
                                             % "".join(rels))
    parts["_rels/.rels"] = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                            '<Relationship Id="rId1" Type="%s/officeDocument" Target="word/document.xml"/></Relationships>' % R)
    parts["[Content_Types].xml"] = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                                    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                                    '<Default Extension="xml" ContentType="application/xml"/>%s</Types>' % "".join(overrides))
    return {name: text.encode("utf-8") for name, text in parts.items()}


def markers(doc):
    """Marked paragraphs of the body in document order: (marker, text offset of the marker)."""
    out = []
    for sec in doc["sections"]:
        for b in expand(sec["blocks"]):
            cells = [c for row in b["rows"] for c in row if c.get("vmerge") != "continue"] if "grid" in b else [b]
            for p in cells:
                text = para_text(p)
                m = MARKER.match(text)
                if m:
                    out.append(m.group(1))
    return out


# ---------------------------------------------------------------- case generation

def section(page="A4", margin=1440, blocks=(), **extra):
    w, h = PAGES[page]
    sec = {"page": [w, h], "margins": [margin, margin, margin, margin, 708, 708], "blocks": list(blocks)}
    sec.update(extra)
    return sec


def document(script="la", size=24, spacing="single", before=0, after=160, sections=(), **extra):
    line, rule = SPACINGS[spacing]
    doc = {"font": list(FONTS[script]), "size": size, "spacing": [before, after, line, rule], "sections": list(sections)}
    doc.update(extra)
    return doc


def layout_case(case_id, axes, doc, bugs=()):
    return {"id": case_id, "family": "layout", "bugs": list(bugs), "axes": axes, "doc": doc, "markers": markers(doc)}


def flow_cases():
    cases = []
    for page, margin in (("A4", 1440), ("Letter", 720)):
        for script in ("la", "ko"):
            for size in (20, 28):
                for spacing in ("single", "1.5", "exact18"):
                    for before, after in ((0, 0), (120, 200)):
                        for length, widows in (("short", (None,)), ("long", (True, False))):
                            for widow in widows:
                                blocks = [{"range": [1, 80, 5, script]}] if length == "short" else [{"range": [1, 8, 140, script]}]
                                doc = document(script, size, spacing, before, after, [section(page, margin, blocks)], widow=widow)
                                axes = {"page": page, "margin": margin, "script": script, "size_pt": size / 2, "spacing": spacing,
                                        "before_after": [before, after], "length": length, "widow": widow}
                                wid = "" if widow is None else ("/widow" if widow else "/nowidow")
                                cases.append(layout_case(f"flow/{page}/{script}/{size // 2}pt/{spacing}/{before}-{after}/{length}{wid}", axes, doc))
    return cases


def break_cases():
    cases = []
    for script in ("la", "ko"):
        for spacing in ("single", "exact18"):
            for kind in ("end", "start", "before"):
                for at in (5, 30):
                    blocks = [{"range": [1, at - 1, 5, script]}, {"m": "P%03d" % at, "w": 5, "s": script, "brk": kind},
                              {"range": [at + 1, 50 - at, 5, script]}]
                    doc = document(script, 24, spacing, sections=[section(blocks=blocks)])
                    axes = {"script": script, "spacing": spacing, "break": kind, "at": at}
                    cases.append(layout_case(f"break/{script}/{spacing}/{kind}/{at}", axes, doc, ["W11"]))
    return cases


def table_cases():
    cases = []
    text_width = PAGES["A4"][0] - 2 * 1440
    grid = [text_width // 3] * 2 + [text_width - 2 * (text_width // 3)]
    for script in ("la", "ko"):
        for shape in ("many_rows", "long_rows"):
            for cant_split in (False, True):
                for header in (False, True):
                    for before_count in (10, 26):
                        if shape == "many_rows":
                            rows = [[{"m": "R%02dC%d" % (r, c), "w": 2, "s": script} for c in (1, 2, 3)] for r in range(1, 41)]
                        else:
                            rows = [[{"m": "R%02dC1" % r, "w": 160 if r > 1 else 2, "s": script},
                                     {"m": "R%02dC2" % r, "w": 3, "s": script}, {"m": "R%02dC3" % r, "w": 3, "s": script}] for r in range(1, 5)]
                        blocks = [{"range": [1, before_count, 5, script]},
                                  {"grid": grid, "rows": rows, "cant_split": cant_split, "header": header},
                                  {"range": [before_count + 1, 5, 5, script]}]
                        doc = document(script, 24, "single", sections=[section(blocks=blocks)])
                        axes = {"script": script, "shape": shape, "cant_split": cant_split, "header_row": header, "paragraphs_before": before_count}
                        cases.append(layout_case(f"table/{script}/{shape}/{'cantsplit' if cant_split else 'split'}/{'header' if header else 'noheader'}/{before_count}", axes, doc, ["W10"]))
    return cases


def column_cases():
    cases = []
    for script in ("la", "ko"):
        for length in ("short", "long"):
            first = [{"range": [1, 40, 5, script]}] if length == "short" else [{"range": [1, 4, 140, script]}]
            second = [{"range": [41, 40, 5, script]}] if length == "short" else [{"range": [41, 4, 140, script]}]
            shapes = {
                "two": [section(blocks=first + second, cols=2)],
                "one_then_two_continuous": [section(blocks=first), section(blocks=second, cols=2, type="continuous")],
                "two_then_one_nextpage": [section(blocks=first, cols=2), section(blocks=second, type="nextPage")],
            }
            for shape, sections in shapes.items():
                doc = document(script, 24, "single", sections=sections)
                axes = {"script": script, "length": length, "columns": shape}
                cases.append(layout_case(f"columns/{script}/{length}/{shape}", axes, doc, ["W07"]))
    return cases


def header_cases():
    cases = []
    kinds = {"default": ("default",), "first": ("default", "first"), "even": ("default", "even"), "all": ("default", "first", "even")}
    for script in ("la", "ko"):
        for kind, used in kinds.items():
            for header_lines in (1, 6):
                for footer_lines in (1, 6):
                    headers = {k: header_lines for k in used}
                    footers = {k: footer_lines for k in used}
                    sec = section(blocks=[{"range": [1, 110, 5, script]}], headers=headers, footers=footers, title_pg="first" in used)
                    doc = document(script, 24, "single", sections=[sec], even_odd="even" in used)
                    axes = {"script": script, "types": kind, "header_lines": header_lines, "footer_lines": footer_lines}
                    cases.append(layout_case(f"header/{script}/{kind}/h{header_lines}/f{footer_lines}", axes, doc, ["W01"]))
    return cases


def note_cases():
    cases = []
    for script in ("la", "ko"):
        for spacing in ("single", "exact18"):
            for shape in ("short5", "long_early", "long_late"):
                if shape == "short5":
                    at = {5: 1, 15: 2, 25: 3, 35: 4, 45: 5}
                    notes = [{"id": n, "w": 3} for n in range(1, 6)]
                else:
                    at = {10 if shape == "long_early" else 26: 1}
                    notes = [{"id": 1, "w": 480}]
                blocks = []
                for n in range(1, 81):
                    p = {"m": "P%03d" % n, "w": 5, "s": script}
                    if n in at:
                        p["note"] = at[n]
                    blocks.append(p)
                doc = document(script, 24, spacing, sections=[section(blocks=blocks)], notes=notes)
                axes = {"script": script, "spacing": spacing, "notes": shape}
                cases.append(layout_case(f"notes/{script}/{spacing}/{shape}", axes, doc, ["W05"]))
    return cases


# Edits: one base document with mixed formatting in Latin and Korean, in the body and in table cells.
# Targets: (marker, plain end = bold start, bold end, script).
TARGETS = {"P1": (9, 14, "la"), "P2": (7, 10, "ko"), "R2C2": (11, 15, "la"), "R1C3": (8, 10, "ko")}


def edit_base():
    text_width = PAGES["A4"][0] - 2 * 1440
    grid = [text_width // 3] * 2 + [text_width - 2 * (text_width // 3)]
    rows = [
        [{"runs": [["R1C1 top", {}]], "vmerge": "restart"}, {"runs": [["R1C2 cell", {}]]},
         {"runs": [["R1C3 한글 ", {}], ["굵게", {"b": 1}], [" 끝", {}]]}],
        [{"vmerge": "continue"}, {"runs": [["R2C2 plain ", {}], ["Bold", {"b": 1}], [" tail", {"i": 1}]]}, {"runs": [["R2C3 cell", {}]]}],
        [{"runs": [["R3C1 wide", {}]], "span": 2}, {"runs": [["R3C3 cell", {}]]}],
    ]
    blocks = [
        {"runs": [["P1 Alpha ", {}], ["Bravo", {"b": 1}], [" Charlie", {"i": 1}]]},
        {"runs": [["P2 가나다 ", {}], ["라마바", {"b": 1}], [" 사아자", {"i": 1}]]},
        {"runs": [["P3 Delta echo foxtrot", {}]]},
        {"runs": [["P4 Golf hotel", {"color": "1F4E79"}]]},
        {"grid": grid, "rows": rows},
        {"runs": [["P5 India juliet", {}]]},
    ]
    return document("la", 22, "single", sections=[section(blocks=blocks)])


def edit_cases():
    base = edit_base()
    cases = []

    def add(name, op, bugs=()):
        cases.append({"id": "edit/" + name, "family": "edit", "bugs": list(bugs), "axes": dict(op), "doc": base, "op": op})

    for target, (bs, be, script) in TARGETS.items():
        new = "하하" if script == "ko" else "XY"
        where = f"{target}"
        add(f"{where}/replace_inside", {"op": "replace", "target": target, "start": bs + 1, "end": be - 1, "text": new})
        add(f"{where}/replace_across", {"op": "replace", "target": target, "start": bs - 2, "end": bs + 2, "text": new})
        add(f"{where}/delete_across", {"op": "replace", "target": target, "start": bs - 1, "end": bs + 1, "text": ""})
        add(f"{where}/insert_bold_start", {"op": "replace", "target": target, "start": bs, "end": bs, "text": new})
        add(f"{where}/insert_bold_end", {"op": "replace", "target": target, "start": be, "end": be, "text": new})
        add(f"{where}/insert_paragraph_end", {"op": "replace", "target": target, "start": -1, "end": -1, "text": new})
        add(f"{where}/bold_plain", {"op": "style", "target": target, "start": 3, "end": bs - 1, "patch": {"bold": True}})
        add(f"{where}/italic_across", {"op": "style", "target": target, "start": bs - 2, "end": bs + 2, "patch": {"italic": True}})
        add(f"{where}/size_bold", {"op": "style", "target": target, "start": bs, "end": be, "patch": {"size": 16}})
        add(f"{where}/color_across", {"op": "style", "target": target, "start": bs - 2, "end": bs + 2, "patch": {"color": "FF0000"}})
        add(f"{where}/highlight_bold", {"op": "style", "target": target, "start": bs, "end": be, "patch": {"highlight": "yellow"}}, ["W03"])
        add(f"{where}/set_text", {"op": "set_text", "target": target, "text": target + " " + new})
        add(f"{where}/align_center", {"op": "align", "target": target, "align": "center"})
    for target in ("P3", "P4", "R1C1", "R1C2", "R3C1"):
        add(f"{target}/set_text", {"op": "set_text", "target": target, "text": target + " new"})
    add("insert_paragraph/after_P1", {"op": "insert_para", "after": "P1", "text": "E1 inserted", "compare": "text"})
    add("insert_paragraph/after_P4", {"op": "insert_para", "after": "P4", "text": "E1 inserted", "compare": "text"})
    add("remove/P2", {"op": "remove", "target": "P2"})
    add("remove/P4", {"op": "remove", "target": "P4"})
    add("insert_table/after_P3", {"op": "insert_table", "after": "P3", "texts": [["E11", "E12"], ["E21", "E22"]], "compare": "text"})
    add("merge/row1_c2_c3", {"op": "merge", "row": 0, "col": 1, "row_span": 1, "col_span": 2}, ["W02"])
    add("merge/col3_r1_r2", {"op": "merge", "row": 0, "col": 2, "row_span": 2, "col_span": 1}, ["W02"])
    add("merge/col2_r2_r3", {"op": "merge", "row": 1, "col": 1, "row_span": 2, "col_span": 1}, ["W02"])
    return cases


def all_cases():
    return flow_cases() + break_cases() + table_cases() + column_cases() + header_cases() + note_cases() + edit_cases()


# ---------------------------------------------------------------- reading saved document.xml (mirrored in Rust)

def on(el):
    return el is not None and el.get(NSW + "val") not in ("0", "false", "off")


def props_of(rpr_el):
    """Run properties of interest set by an rPr element: None for a property the element leaves alone."""
    out = {}
    if rpr_el is None:
        return out
    for name in ("b", "i", "strike"):
        el = rpr_el.find(NSW + name)
        if el is not None:
            out[name] = on(el)
    for name in ("sz", "color", "highlight", "vertAlign", "u"):
        el = rpr_el.find(NSW + name)
        if el is not None:
            out[name] = el.get(NSW + "val")
    shd = rpr_el.find(NSW + "shd")
    if shd is not None:
        out["shd"] = shd.get(NSW + "fill")
    return out


class Styles:
    def __init__(self, xml):
        self.defaults, self.styles, self.default_para = {}, {}, None
        if xml is None:
            return
        root = ET.fromstring(xml)
        rpr_default = root.find(f"{NSW}docDefaults/{NSW}rPrDefault/{NSW}rPr")
        self.defaults = props_of(rpr_default)
        for s in root.findall(NSW + "style"):
            sid = s.get(NSW + "styleId")
            based = s.find(NSW + "basedOn")
            self.styles[sid] = (based.get(NSW + "val") if based is not None else None, props_of(s.find(NSW + "rPr")))
            if s.get(NSW + "type") == "paragraph" and s.get(NSW + "default") in ("1", "true"):
                self.default_para = sid

    def chain(self, sid):
        out, seen = {}, set()
        while sid and sid in self.styles and sid not in seen:
            seen.add(sid)
            based, props = self.styles[sid]
            out = {**props, **out}
            sid = based
        return out


def effective(styles, pstyle, rpr_el):
    props = dict(styles.defaults)
    props.update(styles.chain(pstyle or styles.default_para))
    rstyle = rpr_el.find(NSW + "rStyle") if rpr_el is not None else None
    if rstyle is not None:
        props.update(styles.chain(rstyle.get(NSW + "val")))
    props.update(props_of(rpr_el))
    clean = {}
    for k, v in sorted(props.items()):
        if v is False or v is None or (k == "u" and v == "none") or (k == "vertAlign" and v == "baseline") or (k == "shd" and v == "auto") \
                or (k == "highlight" and v == "none"):
            continue
        clean[k] = True if v is True else (v.upper() if k in ("color", "shd") else v)
    return clean


def run_text(r):
    out = ""
    for c in r:
        tag = c.tag[len(NSW):] if c.tag.startswith(NSW) else ""
        if tag == "t":
            out += c.text or ""
        elif tag == "tab":
            out += "\t"
        elif tag == "br":
            out += "\f" if c.get(NSW + "type") == "page" else "\n"
        elif tag == "footnoteReference":
            out += "#"
    return out


def runs_in(el, skip=("del", "moveFrom", "rPr", "pPr")):
    for c in el:
        tag = c.tag[len(NSW):] if c.tag.startswith(NSW) else None
        if tag in skip:
            continue
        if tag == "r":
            yield c
        elif tag in ("hyperlink", "ins", "moveTo", "smartTag", "fldSimple", "sdt", "sdtContent", "customXml"):
            yield from runs_in(c)


def paragraph_struct(p, styles):
    ppr = p.find(NSW + "pPr")
    pstyle = jc = None
    if ppr is not None:
        el = ppr.find(NSW + "pStyle")
        pstyle = el.get(NSW + "val") if el is not None else None
        el = ppr.find(NSW + "jc")
        jc = el.get(NSW + "val") if el is not None else None
    segs = []
    for r in runs_in(p):
        text = run_text(r)
        if not text:
            continue
        props = effective(styles, pstyle, r.find(NSW + "rPr"))
        if segs and segs[-1][1] == props:
            segs[-1][0] += text
        else:
            segs.append([text, props])
    return {"t": "p", "style": pstyle, "jc": jc, "segs": segs}


def body_struct(document_xml, styles_xml):
    styles = Styles(styles_xml)
    body = ET.fromstring(document_xml).find(NSW + "body")
    out = []
    for el in body:
        if el.tag == NSW + "p":
            out.append(paragraph_struct(el, styles))
        elif el.tag == NSW + "tbl":
            rows = []
            for tr in el.findall(NSW + "tr"):
                cells = []
                for tc in tr.findall(NSW + "tc"):
                    tcpr = tc.find(NSW + "tcPr")
                    span, vmerge = 1, None
                    if tcpr is not None:
                        g = tcpr.find(NSW + "gridSpan")
                        span = int(g.get(NSW + "val")) if g is not None else 1
                        v = tcpr.find(NSW + "vMerge")
                        if v is not None:
                            vmerge = "restart" if v.get(NSW + "val") == "restart" else "continue"
                    cells.append({"span": span, "vmerge": vmerge, "paras": [paragraph_struct(p, styles) for p in tc.findall(NSW + "p")]})
                rows.append(cells)
            out.append({"t": "tbl", "rows": rows})
    return out


def text_only(body):
    """The body with only the text of each paragraph (mirrors `text_only` in word_axes.rs)."""
    def para(p):
        return {"t": "p", "text": "".join(t for t, _ in p["segs"])}
    return [para(b) if b["t"] == "p" else
            {"t": "tbl", "rows": [[{"span": c["span"], "vmerge": c["vmerge"], "paras": [para(p) for p in c["paras"]]} for c in row] for row in b["rows"]]}
            for b in body]


def package_struct(path):
    with zipfile.ZipFile(path) as z:
        styles = z.read("word/styles.xml") if "word/styles.xml" in z.namelist() else None
        return body_struct(z.read("word/document.xml"), styles)


# ---------------------------------------------------------------- Word side

def write_docx(parts, path):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name in sorted(parts, key=lambda n: (n != "[Content_Types].xml", n)):
            z.writestr(name, parts[name])


def open_doc(word, path, read_only=True):
    doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=read_only, AddToRecentFiles=False,
                              Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
    doc.Windows(1).View.Type = 3  # print layout: Information() reports page positions
    return doc


def close(doc):
    try:
        doc.Close(False)
    except Exception:
        pass


def near(a, b, tol=0.06):
    return abs(float(a) - float(b)) <= tol


class SetupMismatch(Exception):
    pass


def require(cond, what):
    if not cond:
        raise SetupMismatch(what)


def check_setup(doc, case):
    """Word reads back what the case specified, or the measurement answers another document."""
    spec = case["doc"]
    require(doc.CompatibilityMode == 15, f"compatibility mode {doc.CompatibilityMode}")
    require(doc.Sections.Count == len(spec["sections"]), f"sections {doc.Sections.Count}")
    for i, sec in enumerate(spec["sections"], start=1):
        ps = doc.Sections(i).PageSetup
        w, h = sec["page"]
        top, right, bottom, left, header, footer = sec["margins"]
        for name, got, want in (("width", ps.PageWidth, w), ("height", ps.PageHeight, h), ("top", ps.TopMargin, top),
                                ("bottom", ps.BottomMargin, bottom), ("left", ps.LeftMargin, left), ("right", ps.RightMargin, right),
                                ("header", ps.HeaderDistance, header), ("footer", ps.FooterDistance, footer)):
            require(near(got, want / 20), f"section {i} {name} {got} != {want / 20}")
        require(ps.TextColumns.Count == sec.get("cols", 1), f"section {i} columns {ps.TextColumns.Count}")
        require(bool(ps.DifferentFirstPageHeaderFooter) == bool(sec.get("title_pg")), f"section {i} title page")
        require(bool(ps.OddAndEvenPagesHeaderFooter) == bool(spec.get("even_odd")), f"section {i} even and odd")
        for key, coll, token in (("headers", doc.Sections(i).Headers, "HDR"), ("footers", doc.Sections(i).Footers, "FTR")):
            for index, kind in ((1, "default"), (2, "first"), (3, "even")):
                lines = sec.get(key, {}).get(kind)
                if lines:
                    text = coll(index).Range.Text
                    want = token + {"default": "DEF", "first": "FIRST", "even": "EVEN"}[kind]
                    require(text.count(want) == lines, f"section {i} {key} {kind}: {text!r}")
    require(doc.Footnotes.Count == len(spec.get("notes", [])), f"footnotes {doc.Footnotes.Count}")
    for k, n in enumerate(spec.get("notes", []), start=1):
        text = doc.Footnotes(k).Range.Text
        require(text.count("N%dw" % n["id"]) == n["w"], f"footnote {k} tokens")
    ascii_font, _ = spec["font"]
    before, after, line, rule = spec["spacing"]
    first = doc.Paragraphs(1)
    names = {ascii_font, "맑은 고딕"} if ascii_font == "Malgun Gothic" else {ascii_font}
    require(first.Range.Font.Name in names, f"font {first.Range.Font.Name}")
    require(near(first.Range.Font.Size, spec["size"] / 2), f"size {first.Range.Font.Size}")
    pf = first.Format
    require(near(pf.SpaceBefore, before / 20) and near(pf.SpaceAfter, after / 20), f"spacing {pf.SpaceBefore}/{pf.SpaceAfter}")
    want_rule = {(240, "auto"): 0, (360, "auto"): 1, (360, "exact"): 4}[(line, rule)]
    require(pf.LineSpacingRule == want_rule, f"line rule {pf.LineSpacingRule}")
    if spec.get("widow") is not None:
        require(bool(pf.WidowControl) == spec["widow"], f"widow {pf.WidowControl}")


def measure_layout(word, case, scratch):
    path = os.path.join(scratch, "case.docx")
    parts = build_parts(case["doc"])
    write_docx(parts, path)
    doc = open_doc(word, path)
    try:
        check_setup(doc, case)
        doc.Repaginate()
        pages = doc.ComputeStatistics(2)
        found = {}
        for p in doc.Paragraphs:
            text = p.Range.Text
            m = MARKER.match(text.lstrip("\x0c"))
            if not m:
                continue
            offset = text.index(m.group(1))
            start = doc.Range(p.Range.Start + offset, p.Range.Start + offset)
            x = start.Information(5)
            found[m.group(1)] = {
                "page": start.Information(3),
                # Without the paragraph mark: Word counts no lines over a cell's end mark and one more over a section break mark.
                "lines": doc.Range(p.Range.Start, p.Range.End - 1).ComputeStatistics(1),
                "column": 1 if x < doc.Sections(start.Information(2)).PageSetup.PageWidth / 2 else 2,
                "y": round(start.Information(6), 2),
            }
        require(list(found) == case["markers"], "marked paragraphs differ from the case")
        pdf = os.path.join(scratch, "case.pdf")
        doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0, Range=0,
                                Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False,
                                BitmapMissingFonts=True, UseISO19005_1=False)
    finally:
        close(doc)
    import pymupdf
    marks, pdf_markers = [], {}
    with pymupdf.open(pdf) as d:
        require(d.page_count == pages, f"PDF pages {d.page_count} != {pages}")
        for i, page in enumerate(d, start=1):
            text = page.get_text()
            marks.append(sorted(set(TOKEN.findall(text))))
            for m in re.findall(r"\b(P\d{3}|R\d{2}C\d)\b", text):
                pdf_markers.setdefault(m, i)
    for m, info in found.items():
        require(pdf_markers.get(m) == info["page"], f"{m}: PDF page {pdf_markers.get(m)}, Information {info['page']}")
    order = case["markers"]
    return {"pages": pages, "page": [found[m]["page"] for m in order], "lines": [found[m]["lines"] for m in order],
            "column": [found[m]["column"] for m in order], "y": [found[m]["y"] for m in order], "marks": marks,
            "parts": {n: hashlib.sha256(b).hexdigest() for n, b in sorted(parts.items())}}


def first_token(text):
    return text.rstrip("\r\x07").split(" ")[0]


def find_paragraph(doc, marker):
    for p in doc.Paragraphs:
        if first_token(p.Range.Text) == marker:
            return p
    raise SetupMismatch(f"no paragraph {marker}")


def text_range(doc, p, start, end):
    base = p.Range.Start
    # Without the paragraph mark. A cell's end mark reads as "\r\x07" in Range.Text but takes one position in the range.
    length = p.Range.End - base - 1
    s = length if start == -1 else start
    e = length if end == -1 else end
    return doc.Range(base + s, base + e)


def new_paragraph_after(doc, p):
    """Enter at the end of the paragraph's text. Inserting after its mark would put the new paragraph into a table that follows."""
    end = p.Range.End - 1
    doc.Range(end, end).InsertParagraphAfter()
    # The paragraph object may follow either half of the split; the new empty paragraph starts after the new mark.
    return doc.Range(end + 1, end + 1).Paragraphs(1)


def apply_word_edit(word, doc, op):
    kind = op["op"]
    if kind == "replace":
        text_range(doc, find_paragraph(doc, op["target"]), op["start"], op["end"]).Text = op["text"]
    elif kind == "set_text":
        text_range(doc, find_paragraph(doc, op["target"]), 0, -1).Text = op["text"]
    elif kind == "style":
        r = text_range(doc, find_paragraph(doc, op["target"]), op["start"], op["end"])
        patch = op["patch"]
        if "bold" in patch:
            r.Font.Bold = patch["bold"]
        if "italic" in patch:
            r.Font.Italic = patch["italic"]
        if "size" in patch:
            r.Font.Size = patch["size"]
        if "color" in patch:
            rgb = int(patch["color"], 16)
            r.Font.Color = ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | (rgb >> 16)  # BGR
        if "highlight" in patch:
            r.HighlightColorIndex = {"yellow": 7}[patch["highlight"]]
    elif kind == "align":
        find_paragraph(doc, op["target"]).Alignment = {"center": 1}[op["align"]]
    elif kind == "insert_para":
        new = new_paragraph_after(doc, find_paragraph(doc, op["after"]))
        text_range(doc, new, 0, -1).Text = op["text"]
    elif kind == "remove":
        find_paragraph(doc, op["target"]).Range.Delete()
    elif kind == "insert_table":
        new = new_paragraph_after(doc, find_paragraph(doc, op["after"]))
        texts = op["texts"]
        t = doc.Tables.Add(new.Range, len(texts), len(texts[0]))
        for r, row in enumerate(texts, start=1):
            for c, text in enumerate(row, start=1):
                t.Cell(r, c).Range.Text = text
    elif kind == "merge":
        t = doc.Tables(1)
        r, c = op["row"] + 1, op["col"] + 1
        t.Cell(r, c).Merge(t.Cell(r + op["row_span"] - 1, c + op["col_span"] - 1))
    else:
        raise ValueError(kind)


def measure_edit(word, case, scratch):
    src = os.path.join(scratch, "edit.docx")
    parts = build_parts(case["doc"])
    write_docx(parts, src)
    input_body = body_struct(parts["word/document.xml"], parts["word/styles.xml"])
    doc = open_doc(word, src)
    try:
        check_setup(doc, case)
        same = os.path.join(scratch, "same.docx")
        if os.path.exists(same):
            os.remove(same)
        doc.SaveAs2(FileName=same, FileFormat=16)
    finally:
        close(doc)
    require(package_struct(same) == input_body, "Word's unedited save reads back differently from the input")
    doc = open_doc(word, src)
    try:
        out = os.path.join(scratch, "edited.docx")
        if os.path.exists(out):
            os.remove(out)
        try:
            apply_word_edit(word, doc, case["op"])
        except SetupMismatch:
            raise
        except Exception as e:
            return {"refused": str(e)[:200], "input": input_body, "parts": {n: hashlib.sha256(b).hexdigest() for n, b in sorted(parts.items())}}
        doc.SaveAs2(FileName=out, FileFormat=16)
    finally:
        close(doc)
    return {"body": package_struct(out), "input": input_body, "parts": {n: hashlib.sha256(b).hexdigest() for n, b in sorted(parts.items())}}


def display_grid():
    """Word's y grid: one device pixel, 72 / dpi pt (0.75 pt at 96 dpi, 0.5 pt at 144 dpi). Returns (dpi, grid_pt).

    Word snaps every recorded y to this grid. The process is made DPI-aware first: an unaware process is shown the
    virtual 96 dpi, while Word lays out at the display's scaling (a 150 % display gives 144 dpi and a 0.5 pt grid).
    """
    import ctypes
    ctypes.windll.shcore.SetProcessDpiAwareness(2)  # per-monitor aware (2)
    dpi = ctypes.windll.user32.GetDpiForSystem()
    return dpi, 72 / dpi


def on_grid(value, grid):
    """Within the two decimals the oracle writes (0.011 pt) of a grid line."""
    return abs(value / grid - round(value / grid)) * grid < 0.011


def recorded_y(value):
    """Every `y` array in a measured case, however nested."""
    if isinstance(value, dict):
        for key, item in value.items():
            if key == "y" and isinstance(item, list):
                yield from item
            else:
                yield from recorded_y(item)
    elif isinstance(value, list):
        for item in value:
            yield from recorded_y(item)


def require_grid(cases, grid):
    """Every recorded y sits on the grid written to the meta line, or the grid is wrong and the replay would be too."""
    bad = [y for c in cases for y in recorded_y(c.get("word", {})) if not on_grid(y, grid)]
    if bad:
        raise ValueError(f"{len(bad)} recorded y values are off the {grid} pt grid, e.g. {bad[:5]}")


def start_word():
    import pythoncom
    import win32com.client as wc
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    return word


def stop_word(word):
    import pythoncom
    try:
        word.Quit(0)
    finally:
        pythoncom.CoUninitialize()


def measure_all(out, only):
    cases = all_cases()
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    dpi, grid = display_grid()
    word = start_word()
    try:
        meta = {"meta": {"word": word.Version, "build": word.Build, "language": word.LanguageSettings.LanguageID(2),
                         "measured": datetime.date.today().isoformat(), "generator": "tests/word-oracle/word_axes.py",
                         "cases": len(cases), "dpi": dpi, "grid_pt": round(grid, 4)}}
        lines = [json.dumps(meta, ensure_ascii=False)]
        with tempfile.TemporaryDirectory() as scratch:
            for i, case in enumerate(cases, start=1):
                try:
                    case["word"] = measure_layout(word, case, scratch) if case["family"] == "layout" else measure_edit(word, case, scratch)
                except Exception:
                    print("failed case", case["id"], flush=True)
                    raise
                lines.append(json.dumps(case, ensure_ascii=False))
                if only:
                    print(json.dumps({k: v for k, v in case["word"].items() if k not in ("parts", "input")}, ensure_ascii=False)[:1500])
                if i % 20 == 0:
                    print(f"{i}/{len(cases)}", flush=True)
    finally:
        stop_word(word)
    require_grid(cases, grid)
    if only:
        return
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{len(cases)} cases -> {out}")


def reopen(directory, out):
    """Opens each product output in Word: whether it opens, and whether Word reads the body the product wrote."""
    names = sorted(n for n in os.listdir(directory) if n.endswith(".docx"))
    word = start_word()
    results = []
    try:
        meta = {"meta": {"word": word.Version, "build": word.Build, "language": word.LanguageSettings.LanguageID(2),
                         "measured": datetime.date.today().isoformat(), "generator": "tests/word-oracle/word_axes.py --reopen",
                         "files": len(names)}}
        with tempfile.TemporaryDirectory() as scratch:
            for name in names:
                path = os.path.abspath(os.path.join(directory, name))
                with open(os.path.join(directory, name[:-5] + ".json"), encoding="utf-8") as f:
                    info = json.load(f)
                record = {"id": info["id"], "sha256": hashlib.sha256(open(path, "rb").read()).hexdigest()}
                try:
                    doc = open_doc(word, path)
                except Exception as e:
                    record["opened"] = False
                    record["error"] = str(e)[:300]
                    results.append(record)
                    continue
                try:
                    record["opened"] = True
                    saved = os.path.join(scratch, "reopen.docx")
                    if os.path.exists(saved):
                        os.remove(saved)
                    doc.SaveAs2(FileName=saved, FileFormat=16)
                finally:
                    close(doc)
                word_body = package_struct(saved)
                record["same_body"] = word_body == info["body"]
                record["same_text"] = text_only(word_body) == text_only(info["body"])
                if not record["same_body"]:
                    record["word_body"] = word_body
                    record["product_body"] = info["body"]
                results.append(record)
    finally:
        stop_word(word)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join([json.dumps(meta, ensure_ascii=False)] + [json.dumps(r, ensure_ascii=False) for r in results]) + "\n")
    for label, test in (("not opened", lambda r: not r.get("opened")),
                        ("text or table structure read differently", lambda r: r.get("opened") and not r["same_text"]),
                        ("run or paragraph properties read differently", lambda r: r.get("opened") and r["same_text"] and not r["same_body"])):
        ids = [r["id"] for r in results if test(r)]
        print(f"{len(ids)} of {len(results)} files {label}")
        for i in ids:
            print("  ", i)
    print("->", out)


def main():
    args = sys.argv[1:]
    if args and args[0] == "--reopen":
        reopen(args[1], args[2])
        return
    out = args[0] if args else "docs/office/word-axes.jsonl"
    only = args[2] if len(args) > 2 and args[1] == "--only" else None
    measure_all(out, only)


if __name__ == "__main__":
    main()
