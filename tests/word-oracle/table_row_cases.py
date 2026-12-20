# -*- coding: utf-8 -*-
"""Measure Word 16's table row pitch, table lead-in and gap after a table, one variable at a time.

    & "$env:LOCALAPPDATA\\Programs\\Python\\Python314\\python.exe" -I tests/word-oracle/table_row_cases.py OUT_DIR > result.txt

Each case is a DOCX with a paragraph "BEFORE", a table of N one-line rows (marker R01C1 ... RNNC1 in column 1), and a paragraph
"AFTER". A control DOCX has the same BEFORE and AFTER paragraphs and the same font, size and line spacing, but the table rows are
replaced by plain paragraphs with spacing 0 (lines per row = the tallest cell of that row). Positions come from the PDF that Word
exports (`ExportAsFixedFormat`), read with PyMuPDF as text baseline origins. Those are not on Word's 0.5 pt `Information` grid.

Per case the script reports:
    pitch        mean difference between consecutive row baselines (pt)
    lead         row 1 baseline minus BEFORE baseline, minus the same value in the control (pt)
    tail         AFTER baseline minus last row baseline, minus the same value in the control (pt)
    table_extra  AFTER minus BEFORE, minus the same value in the control (pt)
    row_diffs    every consecutive row difference (pt), to see alternation

Factors are varied one at a time from a base case (TNR 12 pt, TableGrid sz=4, default cell margins, TableGrid paragraph spacing
after 0 line 240, document paragraph spacing after 0, single line spacing, one column). Row counts 1, 2, 3, 20, plus a sweep 1..20
of the base case in TNR and Malgun Gothic. Word is opened invisible and read-only, closed in `finally`, and quits in `finally`.
"""
import json
import os
import re
import sys
import zipfile
from xml.sax.saxutils import escape

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
WD_EXPORT_PDF = 17
PAGE_H_TW = 1584 * 20
PAGE_W_TW = 11906
MARGIN_TW = 1440
TEXT_W_TW = PAGE_W_TW - 2 * MARGIN_TW

BASE = dict(font="Times New Roman", size=12, borders="sz4", cellmar=None, table_ppr=True, doc_after=0,
            line=240, rule="auto", cols=1, text="la")


def variant(**changes):
    cfg = dict(BASE)
    cfg.update(changes)
    return cfg


VARIANTS = [
    ("base", variant()),
    ("ko_malgun", variant(font="Malgun Gothic", text="ko")),
    ("border_none", variant(borders="none")),
    ("border_sz2", variant(borders="sz2")),
    ("border_sz8", variant(borders="sz8")),
    ("border_sz12", variant(borders="sz12")),
    ("border_sz18", variant(borders="sz18")),
    ("cellmar_100", variant(cellmar=100)),
    ("no_table_ppr", variant(table_ppr=False)),
    ("doc_after_160", variant(doc_after=160)),
    ("line_exact_18", variant(line=360, rule="exact")),
    ("line_1_5", variant(line=360, rule="auto")),
    ("mixed_2col", variant(cols=2)),
    ("no_table_ppr_doc_after_160", variant(table_ppr=False, doc_after=160)),
    ("no_table_ppr_line_exact_18", variant(table_ppr=False, line=360, rule="exact")),
]

ROW_COUNTS = [1, 2, 3, 20]
SWEEP_ROWS = list(range(1, 21))


def cases():
    for name, cfg in VARIANTS:
        for n in ROW_COUNTS:
            yield "%s/n%02d" % (name, n), cfg, n
    for font, text in (("Times New Roman", "la"), ("Malgun Gothic", "ko")):
        for n in SWEEP_ROWS:
            yield "sweep_%s/n%02d" % (text, n), variant(font=font, text=text), n
    # Font sizes at 40 rows: the row pitch is the line height plus the border, and the row differences show Word's position grid.
    for font, text in (("Times New Roman", "la"), ("Malgun Gothic", "ko")):
        for size in (9, 10, 11, 13, 14, 16, 18):
            yield "size_%s_%02d/n40" % (text, size), variant(font=font, text=text, size=size), 40


def cell_text(cfg, row, col, line=None):
    stem = "R%02dC%d" % (row, col)
    if line is not None:
        stem += "_%s" % line
    if cfg["text"] == "ko":
        return "한글 " + stem
    return stem


def para_xml(text, direct=""):
    return '<w:p><w:pPr>%s</w:pPr><w:r><w:t xml:space="preserve">%s</w:t></w:r></w:p>' % (direct, escape(text))


def line_direct(cfg):
    return '<w:spacing w:before="0" w:after="0" w:line="%d" w:lineRule="%s"/>' % (cfg["line"], cfg["rule"])


BORDER_SIZES = {"sz2": 2, "sz4": 4, "sz8": 8, "sz12": 12, "sz18": 18}


def border_style_id(name):
    return "TableGrid" if name == "sz4" else "TableGrid" + name[2:]


def table_xml(cfg, n):
    tcw = TEXT_W_TW // cfg["cols"]
    grid = "".join('<w:gridCol w:w="%d"/>' % tcw for _ in range(cfg["cols"]))
    tblpr = ""
    if cfg["borders"] != "none":
        tblpr += '<w:tblStyle w:val="%s"/>' % border_style_id(cfg["borders"])
    tblpr += '<w:tblW w:w="0" w:type="auto"/>'
    if cfg["cellmar"] is not None:
        tblpr += ('<w:tblCellMar><w:top w:w="%d" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
                  '<w:bottom w:w="%d" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>'
                  % (cfg["cellmar"], cfg["cellmar"]))
    rows = []
    for r in range(1, n + 1):
        cells = []
        for c in range(1, cfg["cols"] + 1):
            if cfg["cols"] == 2 and c == 2:
                paras = para_xml(cell_text(cfg, r, c, "a"), "") + para_xml(cell_text(cfg, r, c, "b"), "")
            else:
                paras = para_xml(cell_text(cfg, r, c), "")
            cells.append('<w:tc><w:tcPr><w:tcW w:w="%d" w:type="dxa"/></w:tcPr>%s</w:tc>' % (tcw, paras))
        rows.append("<w:tr>%s</w:tr>" % "".join(cells))
    return ('<w:tbl><w:tblPr>%s</w:tblPr><w:tblGrid>%s</w:tblGrid>%s</w:tbl>' % (tblpr, grid, "".join(rows)))


def control_rows_xml(cfg, n):
    out = []
    for r in range(1, n + 1):
        out.append(para_xml(cell_text(cfg, r, 1), line_direct(cfg)))
        if cfg["cols"] == 2:
            out.append(para_xml(cell_text(cfg, r, 2, "b"), line_direct(cfg)))
    return "".join(out)


def styles_xml(cfg):
    font = cfg["font"]
    size = cfg["size"] * 2
    table_pp = ('<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>' if cfg["table_ppr"] else "")

    def borders(sz):
        edges = ("top", "left", "bottom", "right", "insideH", "insideV")
        return "".join('<w:%s w:val="single" w:sz="%d" w:space="0" w:color="auto"/>' % (e, sz) for e in edges)

    other_borders = "".join(
        '<w:style w:type="table" w:styleId="TableGrid%s"><w:name w:val="Table Grid %d"/><w:basedOn w:val="TableNormal"/>'
        '<w:tblPr><w:tblBorders>%s</w:tblBorders></w:tblPr></w:style>' % (name[2:], sz, borders(sz))
        for name, sz in BORDER_SIZES.items() if name != "sz4")

    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles %s><w:docDefaults><w:rPrDefault><w:rPr>'
            '<w:rFonts w:ascii="%s" w:hAnsi="%s" w:eastAsia="%s" w:cs="%s"/><w:sz w:val="%d"/><w:szCs w:val="%d"/>'
            '</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="%d" w:line="%d" w:lineRule="%s"/>'
            '</w:pPr></w:pPrDefault></w:docDefaults>'
            '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
            '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/>'
            '<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/>'
            '<w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/>'
            '</w:tblCellMar></w:tblPr></w:style>'
            '<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/>'
            '%s<w:tblPr><w:tblBorders>%s</w:tblBorders></w:tblPr></w:style>'
            '%s'
            '</w:styles>') % (W_NS, font, font, font, font, size, size, cfg["doc_after"], cfg["line"], cfg["rule"],
                              table_pp, borders(4), other_borders)


def document_xml(cfg, n, table):
    body = para_xml("BEFORE", "")
    body += table_xml(cfg, n) if table else control_rows_xml(cfg, n)
    body += para_xml("AFTER", "")
    sect = ('<w:sectPr><w:pgSz w:w="%d" w:h="%d"/><w:pgMar w:top="%d" w:right="%d" w:bottom="%d" w:left="%d" '
            'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>'
            % (PAGE_W_TW, PAGE_H_TW, 72 * 20, MARGIN_TW, 36 * 20, MARGIN_TW))
    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document %s><w:body>%s%s</w:body></w:document>'
            % (W_NS, body, sect))


def write_docx(path, cfg, n, table):
    content_types = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                     '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                     '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                     '<Default Extension="xml" ContentType="application/xml"/>'
                     '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                     '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                     '</Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
            '</Relationships>')
    doc_rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
                '</Relationships>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", content_types)
        z.writestr("_rels/.rels", rels)
        z.writestr("word/_rels/document.xml.rels", doc_rels)
        z.writestr("word/document.xml", document_xml(cfg, n, table))
        z.writestr("word/styles.xml", styles_xml(cfg))


def export_baselines(word, path, pdf, n, cfg):
    """Open, export to PDF, and return {marker: baseline_y} on page 1 plus the page count."""
    import pymupdf

    doc = word.Documents.Open(os.path.abspath(path), ReadOnly=True, AddToRecentFiles=False)
    try:
        doc.ExportAsFixedFormat(OutputFileName=os.path.abspath(pdf), ExportFormat=WD_EXPORT_PDF, OpenAfterExport=False,
                                OptimizeFor=0, Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
    finally:
        doc.Close(SaveChanges=0)
    found = {}
    with pymupdf.open(pdf) as d:
        pages = d.page_count
        page = d[0]
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                for span in line["spans"]:
                    text = span["text"].strip()
                    if text in ("BEFORE", "AFTER"):
                        key = text
                    else:
                        m = re.search(r"R\d\dC1$", text)
                        if not m:
                            continue
                        key = m.group(0)
                    if key not in found:
                        found[key] = span["origin"][1]
    return found, pages


def stats(found, n, cfg, control):
    rows = [found["R%02dC1" % r] for r in range(1, n + 1)]
    diffs = [round(rows[i + 1] - rows[i], 3) for i in range(len(rows) - 1)]
    pitch = (rows[-1] - rows[0]) / (n - 1) if n > 1 else None
    lead = rows[0] - found["BEFORE"]
    tail = found["AFTER"] - rows[-1]
    total = found["AFTER"] - found["BEFORE"]
    c_lead = control["lead_raw"]
    c_tail = control["tail_raw"]
    c_total = control["total_raw"]
    c_pitch = control["pitch_raw"]
    return {
        "pitch_pt": round(pitch, 4) if pitch is not None else None,
        "control_pitch_pt": round(c_pitch, 4) if c_pitch is not None else None,
        "lead_extra_pt": round(lead - c_lead, 4),
        "tail_extra_pt": round(tail - c_tail, 4),
        "table_extra_pt": round(total - c_total, 4),
        "row_diffs_pt": diffs,
    }


def raw(found, n):
    rows = [found["R%02dC1" % r] for r in range(1, n + 1)]
    return {
        "lead_raw": rows[0] - found["BEFORE"],
        "tail_raw": found["AFTER"] - rows[-1],
        "total_raw": found["AFTER"] - found["BEFORE"],
        "pitch_raw": (rows[-1] - rows[0]) / (n - 1) if n > 1 else None,
    }


# Header rows and page breaks, Word 16 in compatibility mode 15 (the mode of a saved DOCX; word_axes.py writes settings.xml too).
# A4, margins 1440 twips (header and footer 708). The document paragraphs have spacing after 160 twips (8 pt) and single line
# spacing. The table has one column; row 1 is the header row (tblHeader when `header`), row 2 has `rows[1]` lines, row 3 has one
# line; `cant` sets cantSplit on every row. Each line of a cell is its own paragraph "R%02dC1L%02d", the BEFORE paragraphs are
# "B%02d", the paragraph after the table is "AFTER". Positions are PDF baselines (PyMuPDF origin y) of every occurrence, so a
# repeated header shows up once per page it is repeated on.
#   (id, script, paragraphs before the table, rows as line counts, tblHeader, cantSplit)
HEADER_PAGE_CASES = [
    ("la/h/c/L03/B28", "la", 28, (1, 3, 1), True, True),
    ("la/h/c/L03/B30", "la", 30, (1, 3, 1), True, True),
    ("la/h/c/L20/B18", "la", 18, (1, 20, 1), True, True),
    ("la/h/c/L20/B20", "la", 20, (1, 20, 1), True, True),
    ("la/h/c/L38/B06", "la", 6, (1, 38, 1), True, True),
    ("la/h/c/L38/B08", "la", 8, (1, 38, 1), True, True),
    ("la/h/c/L60/B00", "la", 0, (1, 60, 1), True, True),
    ("la/h/c/L60/B02", "la", 2, (1, 60, 1), True, True),
    ("la/h/s/L60/B24", "la", 24, (1, 60, 1), True, False),
    ("la/n/c/L60/B00", "la", 0, (1, 60, 1), False, True),
    ("ko/h/c/L03/B21", "ko", 21, (1, 3, 1), True, True),
    ("ko/h/c/L20/B09", "ko", 9, (1, 20, 1), True, True),
    ("ko/h/c/L37/B03", "ko", 3, (1, 37, 1), True, True),
]
PAGE_W_A4, PAGE_H_A4 = 11906, 16838
PAGE_TEXT_W = PAGE_W_A4 - 2 * 1440


def pages_cfg(script):
    font = "Times New Roman" if script == "la" else "Malgun Gothic"
    return variant(font=font, text=script, doc_after=160, borders="sz4")


def pages_document_xml(cfg, before, rows, header, cant):
    body = "".join(para_xml("B%02d" % k, "") for k in range(1, before + 1))
    trs = []
    for r, lines in enumerate(rows, start=1):
        trpr = ("<w:cantSplit/>" if cant else "") + ("<w:tblHeader/>" if header and r == 1 else "")
        paras = "".join(para_xml("R%02dC1L%02d" % (r, k), "") for k in range(1, lines + 1))
        trs.append('<w:tr>%s<w:tc><w:tcPr><w:tcW w:w="%d" w:type="dxa"/></w:tcPr>%s</w:tc></w:tr>'
                   % (("<w:trPr>%s</w:trPr>" % trpr) if trpr else "", PAGE_TEXT_W, paras))
    body += ('<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr>'
             '<w:tblGrid><w:gridCol w:w="%d"/></w:tblGrid>%s</w:tbl>' % (PAGE_TEXT_W, "".join(trs)))
    body += para_xml("AFTER", "")
    sect = ('<w:sectPr><w:pgSz w:w="%d" w:h="%d"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>' % (PAGE_W_A4, PAGE_H_A4))
    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document %s><w:body>%s%s</w:body></w:document>'
            % (W_NS, body, sect))


def write_pages_docx(path, cfg, before, rows, header, cant):
    settings = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings %s><w:defaultTabStop w:val="720"/>'
                '<w:characterSpacingControl w:val="doNotCompress"/><w:compat><w:compatSetting '
                'w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat>'
                '</w:settings>' % W_NS)
    content_types = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                     '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                     '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                     '<Default Extension="xml" ContentType="application/xml"/>'
                     '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                     '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                     '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
                     '</Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
            '</Relationships>')
    doc_rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
                '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
                '</Relationships>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", content_types)
        z.writestr("_rels/.rels", rels)
        z.writestr("word/_rels/document.xml.rels", doc_rels)
        z.writestr("word/document.xml", pages_document_xml(cfg, before, rows, header, cant))
        z.writestr("word/styles.xml", styles_xml(cfg))
        z.writestr("word/settings.xml", settings)


def export_positions(word, path, pdf):
    """Return ({marker: [[page, baseline], ...]}, page count) for the markers of HEADER_PAGE_CASES."""
    import pymupdf

    doc = word.Documents.Open(os.path.abspath(path), ReadOnly=True, AddToRecentFiles=False)
    try:
        doc.ExportAsFixedFormat(OutputFileName=os.path.abspath(pdf), ExportFormat=WD_EXPORT_PDF, OpenAfterExport=False,
                                OptimizeFor=0, Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
    finally:
        doc.Close(SaveChanges=0)
    found = {}
    with pymupdf.open(pdf) as d:
        for index in range(d.page_count):
            for block in d[index].get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    for span in line["spans"]:
                        m = re.search(r"(R\d{2}C1L\d{2}|B\d{2}|AFTER)", span["text"])
                        if m:
                            found.setdefault(m.group(1), []).append([index + 1, round(span["origin"][1], 3)])
        pages = d.page_count
    return found, pages


def header_pages_main(out_dir):
    import win32com.client

    os.makedirs(out_dir, exist_ok=True)
    results = {}
    word = win32com.client.DispatchEx("Word.Application")
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for case_id, script, before, rows, header, cant in HEADER_PAGE_CASES:
            stem = case_id.replace("/", "_")
            docx = os.path.join(out_dir, stem + ".docx")
            write_pages_docx(docx, pages_cfg(script), before, rows, header, cant)
            found, pages = export_positions(word, docx, os.path.join(out_dir, stem + ".pdf"))
            results[case_id] = {"pages": pages, "found": found}
            print("%-18s pages %d  R01 %s" % (case_id, pages, found.get("R01C1L01")), flush=True)
    finally:
        word.Quit()
    with open(os.path.join(out_dir, "header_pages_results.json"), "w", encoding="utf-8") as f:
        json.dump(results, f, ensure_ascii=False, indent=1)


def main():
    if len(sys.argv) == 3 and sys.argv[2] == "--header-pages":
        header_pages_main(sys.argv[1])
        return
    if len(sys.argv) != 2:
        sys.exit("usage: table_row_cases.py OUT_DIR [--header-pages]")
    out_dir = sys.argv[1]
    os.makedirs(out_dir, exist_ok=True)
    import win32com.client

    results = {}
    word = win32com.client.DispatchEx("Word.Application")
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for key, cfg, n in cases():
            stem = key.replace("/", "_")
            table_docx = os.path.join(out_dir, stem + "_table.docx")
            control_docx = os.path.join(out_dir, stem + "_control.docx")
            write_docx(table_docx, cfg, n, True)
            write_docx(control_docx, cfg, n, False)
            t_found, t_pages = export_baselines(word, table_docx, os.path.join(out_dir, stem + "_table.pdf"), n, cfg)
            c_found, c_pages = export_baselines(word, control_docx, os.path.join(out_dir, stem + "_control.pdf"), n, cfg)
            if t_pages != 1 or c_pages != 1:
                raise SystemExit("%s: pages table=%d control=%d" % (key, t_pages, c_pages))
            control = raw(c_found, n)
            entry = stats(t_found, n, cfg, control)
            entry["control"] = {k: round(v, 4) if v is not None else None for k, v in control.items()}
            entry["n"] = n
            entry["font"] = cfg["font"]
            results[key] = entry
            print("%-28s pitch %-8s ctl %-8s lead %+8.3f tail %+8.3f table %+8.3f diffs %s" % (
                key, entry["pitch_pt"], entry["control_pitch_pt"], entry["lead_extra_pt"], entry["tail_extra_pt"],
                entry["table_extra_pt"], sorted(set(entry["row_diffs_pt"]))[:6]))
    finally:
        word.Quit()

    with open(os.path.join(out_dir, "table_row_results.json"), "w", encoding="utf-8") as f:
        json.dump(results, f, ensure_ascii=False, indent=1)


if __name__ == "__main__":
    main()
