# -*- coding: utf-8 -*-
"""Word's table row placement as a function of the display DPI (docs/office/word-y-drift.md, section 10).

    python -I tests/word-oracle/table_dpi_cases.py flip OUT.jsonl [--configs IDS] [--base TWIPS] [--offsets N]
    python -I tests/word-oracle/table_dpi_cases.py pdf OUT.jsonl [--configs IDS] [--base TWIPS]
    python -I tests/word-oracle/table_dpi_cases.py ref OUT.jsonl CASE_ID[,CASE_ID...] [--offsets N]
    python -I tests/word-oracle/table_dpi_cases.py check RESULTS.jsonl
    python -I tests/word-oracle/table_dpi_cases.py pdfcheck RESULTS.jsonl

RESULTS.jsonl holds the flip, ref and pdf runs in that order (one meta line each), as docs/office/word-table-dpi.jsonl.

flip: the flip method of table_top_cases.py on a table of 40 one-line rows. Each document is BEFORE, a one-column table
of R01C1..R40C1, AFTER. The top margin moves in 1-twip (0.05 pt) steps. Word's Information(6) of a line is the line top
rounded half up to the device grid (72 / dpi pt; info_position_cases.py), so the reading of each marker flips at the margin
where its line top crosses a grid midpoint. Each flip bounds the line top at margin 0 to 0.05 pt.

pdf: the same documents exported to PDF at one margin. Baselines are read with PyMuPDF (origin y, 0.05 pt noise).

ref: the recorded case of word_axes.py (table/la/many_rows/split/noheader/10 and others) built by word_axes.build_parts,
read through table_top_cases.read_case, so the numbers compare with bugs/docx-table-long-rows-placement.md.

check: evaluates the rule (below) on the flip readings, on the recorded ref cases, and predicts the 144 dpi values of the
recorded case. The rule has no fitted constant. Everything in it is either the font, the border, the cell margin, the
paragraph before the table, or the device pixel size 72 / dpi pt.

The rule (P = dpi / 72 device pixels per pt; L = font line height, the hhea sum of word-y-drift.md 9-2; B = border width
of the row in pt (sz / 8, 0 for no border); M = cell top margin in pt; T = top of the table in pt, unsnapped, i.e. the
bottom of the paragraph before it, or the top margin of a page for a table continued on the next page):

    h = (L + B + 2 M) P                                  row pitch in device pixels, not rounded
    b = round_half_up(B P)                               border of the first row in pixels
    x = round_half_up((B + M) P) - b                     cell offset in pixels
    text top of row k (frame row index j = k - k0 + 1):  O + (round_half_up((j - 1) h + b) + x) / P
        O = T on the first page, O = the top margin on a later page (k0 = first row of that page)
    table bottom (the paragraph after it):               T + N (L + B) + B   (unsnapped; checked for M = 0)

Only row text is snapped to the device grid. The table top, the table bottom and plain paragraphs are not snapped.
Word runs in its own DispatchEx instance, Visible False, DisplayAlerts 0, documents ReadOnly, Quit in finally. The user's
Word windows are never touched. The display DPI is read with DPI-aware ctypes on every run and stored in meta.
"""
import argparse
import datetime
import json
import math
import os
import re
import sys
import tempfile
import zipfile
from xml.sax.saxutils import escape

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
WD_EXPORT_PDF = 17
ROWS = 40
PAGE_W = 11906
PAGE_H = 16838
MARGIN_LR = 1440
BOTTOM = 720
TEXT_W = PAGE_W - 2 * MARGIN_LR
UNITS_PER_EM = 2048
# hhea ascender + descender + lineGap (2048 units per em), the values of word-y-drift.md 9-2 (Malgun from line_metrics.rs)
LINE_UNITS = {"Times New Roman": 2355, "Malgun Gothic": 3542}

FONTS = {
    "tnr10": ("Times New Roman", 10, "la"),
    "tnr11": ("Times New Roman", 11, "la"),
    "tnr12": ("Times New Roman", 12, "la"),
    "tnr14": ("Times New Roman", 14, "la"),
    "malgun12": ("Malgun Gothic", 12, "ko"),
}
BORDERS = {"none": None, "sz2": 2, "sz4": 4, "sz8": 8, "sz12": 12}
CELLMAR = {"m0": None, "m100": 100}

# Values recorded for table/la/many_rows/split/noheader/10 (bugs/docx-table-long-rows-placement.md, section
# "2026-12-15: 남은 y 키 분류"), page positions in pt. P010 is a plain paragraph, so its position does not depend on DPI.
RECORDED_144 = {"P010": (268.15, 268.20), "R01C1": (290.45, 290.50), "R02C1": (304.98, 304.98),
                "R10C1": (418.98, 418.98)}
LA_DOC_AFTER_PT = 8.0  # the document paragraph spacing after of the recorded case (w:after 160 twips)


def config_ids():
    return ["%s/%s/%s" % (f, b, m) for f in FONTS for b in BORDERS for m in CELLMAR]


def config_of(cid):
    font, border, mar = cid.split("/")
    return FONTS[font], BORDERS[border], CELLMAR[mar]


def cell_text(script, row):
    stem = "R%02dC1" % row
    return ("한글 " + stem) if script == "ko" else stem


def styles_xml(font, size_pt):
    sz = size_pt * 2

    def edges(sz_eighths):
        names = ("top", "left", "bottom", "right", "insideH", "insideV")
        return "".join('<w:%s w:val="single" w:sz="%d" w:space="0" w:color="auto"/>' % (e, sz_eighths) for e in names)

    grid_styles = "".join(
        '<w:style w:type="table" w:styleId="Grid%d"><w:name w:val="Grid %d"/><w:basedOn w:val="TableNormal"/>'
        '<w:tblPr><w:tblBorders>%s</w:tblBorders></w:tblPr></w:style>' % (name, name, edges(name))
        for name in (2, 4, 8, 12))
    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles %s><w:docDefaults><w:rPrDefault><w:rPr>'
            '<w:rFonts w:ascii="%s" w:hAnsi="%s" w:eastAsia="%s" w:cs="%s"/><w:sz w:val="%d"/><w:szCs w:val="%d"/>'
            '</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>'
            '</w:pPr></w:pPrDefault></w:docDefaults>'
            '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
            '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/>'
            '<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/>'
            '<w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/>'
            '</w:tblCellMar></w:tblPr></w:style>%s</w:styles>'
            % (W_NS, font, font, font, font, sz, sz, grid_styles))


def document_xml(script, border, cellmar, top_twips, rows, before_after_pt=0):
    def para(text):
        return '<w:p><w:r><w:t xml:space="preserve">%s</w:t></w:r></w:p>' % escape(text)

    body = para("BEFORE")
    tblpr = ""
    if border is not None:
        tblpr += '<w:tblStyle w:val="Grid%d"/>' % border
    tblpr += '<w:tblW w:w="0" w:type="auto"/>'
    if cellmar is not None:
        tblpr += ('<w:tblCellMar><w:top w:w="%d" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
                  '<w:bottom w:w="%d" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>' % (cellmar, cellmar))
    trs = "".join('<w:tr><w:tc><w:tcPr><w:tcW w:w="%d" w:type="dxa"/></w:tcPr>%s</w:tc></w:tr>'
                  % (TEXT_W, para(cell_text(script, r))) for r in range(1, rows + 1))
    body += '<w:tbl><w:tblPr>%s</w:tblPr><w:tblGrid><w:gridCol w:w="%d"/></w:tblGrid>%s</w:tbl>' % (tblpr, TEXT_W, trs)
    body += para("AFTER")
    sect = ('<w:sectPr><w:pgSz w:w="%d" w:h="%d"/><w:pgMar w:top="%d" w:right="%d" w:bottom="%d" w:left="%d" '
            'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>'
            % (PAGE_W, PAGE_H, top_twips, MARGIN_LR, BOTTOM, MARGIN_LR))
    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document %s><w:body>%s%s</w:body></w:document>'
            % (W_NS, body, sect))


def write_docx(path, font, size_pt, script, border, cellmar, top_twips, rows):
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
        z.writestr("word/document.xml", document_xml(script, border, cellmar, top_twips, rows))
        z.writestr("word/styles.xml", styles_xml(font, size_pt))


def display_dpi():
    import ctypes
    ctypes.windll.shcore.SetProcessDpiAwareness(2)
    return ctypes.windll.user32.GetDpiForSystem()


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


def open_doc(word, path):
    doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                              Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
    doc.Windows(1).View.Type = 3  # print layout: Information() reports page positions
    return doc


def close_doc(doc):
    try:
        doc.Close(False)
    except Exception:
        pass


def marker_of(text):
    """BEFORE, AFTER or R##C1 (the Korean cells carry the prefix 한글 )."""
    m = re.search(r"(BEFORE|AFTER|R\d{2}C1)\s*$", text.strip("\r\x07\x0c "))
    return m.group(1) if m else None


def read_positions(doc, wanted):
    found = {}
    for p in doc.Paragraphs:
        key = marker_of(p.Range.Text)
        if key not in wanted or key in found:
            continue
        start = doc.Range(p.Range.Start, p.Range.Start)
        found[key] = {"page": start.Information(3), "info_y": start.Information(6)}
    return found


def meta_line(word, dpi, base, offsets, ids):
    return {"meta": {"word": word.Version, "build": word.Build, "measured": datetime.date.today().isoformat(),
                     "generator": "tests/word-oracle/table_dpi_cases.py", "dpi": dpi,
                     "grid_pt": round(72 / dpi, 6), "base_twips": base, "offsets": offsets, "rows": ROWS,
                     "configs": ids}}


def flip_main(out, ids, base, offsets):
    word = start_word()
    dpi = display_dpi()
    try:
        with open(out, "w", encoding="utf-8", newline="\n") as f:
            f.write(json.dumps(meta_line(word, dpi, base, offsets, ids), ensure_ascii=False) + "\n")
            with tempfile.TemporaryDirectory() as scratch:
                path = os.path.join(scratch, "case.docx")
                wanted = ["BEFORE"] + ["R%02dC1" % r for r in range(1, ROWS + 1)] + ["AFTER"]
                for cid in ids:
                    (font, size, script), border, cellmar = config_of(cid)
                    for d in range(offsets):
                        twips = base + d
                        write_docx(path, font, size, script, border, cellmar, twips, ROWS)
                        doc = open_doc(word, path)
                        try:
                            found = read_positions(doc, wanted)
                        finally:
                            close_doc(doc)
                        f.write(json.dumps({"config": cid, "twips": twips, "found": found}, ensure_ascii=False) + "\n")
                    print(cid, "done", "dpi", dpi, flush=True)
    finally:
        stop_word(word)


def pdf_main(out, ids, base):
    import pymupdf
    word = start_word()
    dpi = display_dpi()
    try:
        results = {}
        with tempfile.TemporaryDirectory() as scratch:
            path = os.path.join(scratch, "case.docx")
            pdf = os.path.join(scratch, "case.pdf")
            for cid in ids:
                (font, size, script), border, cellmar = config_of(cid)
                write_docx(path, font, size, script, border, cellmar, base, ROWS)
                doc = word.Documents.Open(os.path.abspath(path), ReadOnly=True, AddToRecentFiles=False)
                try:
                    doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=WD_EXPORT_PDF, OpenAfterExport=False,
                                            OptimizeFor=0, Range=0, Item=0, IncludeDocProps=False, KeepIRM=True,
                                            CreateBookmarks=0, DocStructureTags=False, BitmapMissingFonts=True,
                                            UseISO19005_1=False)
                finally:
                    doc.Close(SaveChanges=0)
                found = {}
                with pymupdf.open(pdf) as d:
                    pages = d.page_count
                    for index in range(pages):
                        for block in d[index].get_text("dict")["blocks"]:
                            for line in block.get("lines", []):
                                for span in line["spans"]:
                                    key = marker_of(span["text"])
                                    if key and key not in found:
                                        found[key] = {"page": index + 1, "baseline": round(span["origin"][1], 3)}
                results[cid] = {"pages": pages, "found": found}
                print(cid, "pages", pages, flush=True)
        with open(out, "w", encoding="utf-8", newline="\n") as f:
            f.write(json.dumps(meta_line(word, dpi, base, 1, ids), ensure_ascii=False) + "\n")
            for cid in ids:
                f.write(json.dumps({"config": cid, **results[cid]}, ensure_ascii=False) + "\n")
    finally:
        stop_word(word)


def ref_main(out, case_ids, offsets):
    import word_axes as wa
    import table_top_cases as tt
    cases = {c["id"]: c for c in wa.all_cases()}
    word = start_word()
    dpi = display_dpi()
    try:
        with open(out, "w", encoding="utf-8", newline="\n") as f:
            meta = meta_line(word, dpi, 1440, offsets, case_ids)
            meta["meta"]["reference"] = "word_axes.py cases through table_top_cases.with_top"
            f.write(json.dumps(meta, ensure_ascii=False) + "\n")
            with tempfile.TemporaryDirectory() as scratch:
                for cid in case_ids:
                    case = cases[cid]
                    present = set(case["markers"])
                    wanted = [m for m in ("P010", "R01C1", "R02C1", "R10C1", "R20C1", "R30C1", "R40C1") if m in present]
                    for d in range(offsets):
                        twips = 1440 + d
                        found = tt.read_case(word, case, twips, scratch, wanted)
                        f.write(json.dumps({"case": cid, "twips": twips, "found": found}, ensure_ascii=False) + "\n")
                    print(cid, "done", "dpi", dpi, flush=True)
    finally:
        stop_word(word)


def intervals(path):
    """Line top at margin 0 (pt) for each marker, from the flip points of Information(6)."""
    lines = [json.loads(x) for x in open(path, encoding="utf-8")]
    meta = lines[0]["meta"]
    grid = meta["grid_pt"]
    by = {}
    for r in lines[1:]:
        if "twips" in r:  # flip and ref readings; PDF records and further meta lines are skipped
            by.setdefault(r.get("config") or r.get("case"), []).append(r)
    out = {}
    for key, rs in by.items():
        rs.sort(key=lambda r: r["twips"])
        names = sorted({n for r in rs for n in r["found"]})
        out[key] = {}
        for name in names:
            seq = [(r["twips"], r["found"][name]["info_y"], r["found"][name]["page"])
                   for r in rs if name in r["found"]]
            lo_all, hi_all, flips = -1e9, 1e9, []
            for (m0, y0, p0), (m1, y1, p1) in zip(seq, seq[1:]):
                if p0 == p1 and abs(y1 - y0 - grid) < 1e-6:
                    boundary = y0 + grid / 2
                    lo, hi = boundary - m1 / 20, boundary - m0 / 20
                    flips.append((m1, lo, hi))
                    lo_all, hi_all = max(lo_all, lo), min(hi_all, hi)
            if not flips:
                out[key][name] = {"page": seq[0][2], "lo": None, "hi": None, "mid": None,
                                  "readings": [s[1] for s in seq]}
                continue
            out[key][name] = {"page": seq[0][2], "lo": round(lo_all, 4), "hi": round(hi_all, 4),
                              "mid": round((lo_all + hi_all) / 2, 4), "flips": len(flips),
                              "consistent": lo_all <= hi_all + 1e-9}
    return meta, out


def rhu(x):
    return math.floor(x + 0.5)


def row_top(dpi, L, B, M, k, T, k0=1):
    """Text top (pt) of row k in a frame whose first row is k0 and whose origin is T (table top or page top)."""
    P = dpi / 72
    h = (L + B + 2 * M) * P
    b = rhu(B * P)
    x = rhu((B + M) * P) - b
    return T + (rhu((k - k0) * h + b) + x) / P


def table_bottom(L, B, N, T):
    """Top of the paragraph after an N-row table without cell margins (pt, unsnapped)."""
    return T + N * (L + B) + B


def font_line(cid):
    (font, size, _script), _border, _cellmar = config_of(cid)
    return size * LINE_UNITS[font] / UNITS_PER_EM


def check_main(path):
    meta, iv = intervals(path)
    dpi = meta["dpi"]
    for line in open(path, encoding="utf-8"):
        obj = json.loads(line)
        if "meta" in obj:
            m = obj["meta"]
            print(json.dumps({"dpi": m["dpi"], "measured": m["measured"], "word": m["word"], "build": m["build"],
                              "kind": "reference" if "reference" in m else "flip"}))
    tot = ok = tot2 = ok2 = tot_a = ok_a = 0
    for cid, names in iv.items():
        if cid not in config_ids():
            continue
        (font, size, script), border, cellmar = config_of(cid)
        L = font_line(cid)
        B = 0 if border is None else border / 8
        M = 0 if cellmar is None else cellmar / 20
        pages = {}
        for k in range(1, ROWS + 1):
            v = names.get("R%02dC1" % k)
            if not v or v.get("lo") is None:
                break
            pages.setdefault(v["page"], []).append((k, v))
        c1 = c1ok = 0
        c2 = c2ok = 0
        worst = 0.0
        for pg, rows in sorted(pages.items()):
            k0 = rows[0][0]
            origin = L if pg == min(pages) else 0.0
            for k, v in rows:
                pred = row_top(dpi, L, B, M, k, origin, k0)
                good = v["lo"] - 0.006 <= pred <= v["hi"] + 0.006
                worst = max(worst, abs(pred - v["mid"]))
                if pg == min(pages):
                    c1 += 1; c1ok += good
                else:
                    c2 += 1; c2ok += good
        after = names.get("AFTER", {})
        a_txt = ""
        if after.get("lo") is not None and cellmar is None and len(pages.get(1, [])) == ROWS and after["page"] == 1:
            pred_a = table_bottom(L, B, ROWS, L)
            tot_a += 1; ok_a += abs(pred_a - after["mid"]) <= 0.03
            a_txt = " AFTER %+.3f" % (after["mid"] - pred_a)
        tot += c1; ok += c1ok; tot2 += c2; ok2 += c2ok
        print("%-18s first-page rows %2d/%2d  later-page rows %2d/%2d  worst %.4f%s" % (
            cid, c1ok, c1, c2ok, c2, worst, a_txt))
    print("TOTAL first-page rows %d/%d  later-page rows %d/%d  AFTER(no cell margin, 40 rows on page 1) %d/%d" % (
        ok, tot, ok2, tot2, ok_a, tot_a))
    ref_check(iv, dpi)
    recorded_144_prediction()


def ref_check(iv, dpi):
    for cid, names in iv.items():
        if not cid.startswith("table/"):
            continue
        p010 = names.get("P010", {}).get("mid")
        if p010 is None:
            continue
        ko = "/ko/" in "/" + cid + "/"
        L = 12 * (LINE_UNITS["Malgun Gothic"] if ko else LINE_UNITS["Times New Roman"]) / UNITS_PER_EM
        T = p010 + L + LA_DOC_AFTER_PT
        worst = 0.0; n = 0; off = []
        for k in range(1, ROWS + 1):
            v = names.get("R%02dC1" % k)
            if not v or v.get("mid") is None or v["page"] != 1:
                continue
            pred = row_top(dpi, L, 0.5, 0, k, T) + 72
            n += 1; worst = max(worst, abs(pred - (v["mid"] + 72)))
        print("ref %-44s dpi %d first-page rows %d worst |rule - measured| %.4f pt (page level)" % (cid, dpi, n, worst))


def recorded_144_prediction():
    """The recorded 144 dpi values, checked against the rule at 144 dpi with the same paragraph top."""
    p010_page = sum(RECORDED_144["P010"]) / 2
    L = 12 * LINE_UNITS["Times New Roman"] / UNITS_PER_EM
    T = p010_page + L + LA_DOC_AFTER_PT  # page coordinates
    print("recorded case, table top T (page pt) = %.4f" % T)
    for name, dpi in (("144", 144), ("96", 96)):
        out = []
        for key in ("R01C1", "R02C1", "R10C1"):
            pred = row_top(dpi, L, 0.5, 0, int(key[1:3]), T)
            out.append("%s %.4f" % (key, pred))
        print("  rule at %s dpi (page pt): %s" % (name, ", ".join(out)))
    for key in ("R01C1", "R02C1", "R10C1"):
        lo, hi = RECORDED_144[key]
        pred = row_top(144, L, 0.5, 0, int(key[1:3]), T)
        print("  %s recorded %.2f-%.2f  rule(144) %.4f  %s" % (key, lo, hi, pred,
              "ok" if lo - 0.03 <= pred <= hi + 0.03 else "MISS"))


def pdf_check(path):
    lines = [json.loads(x) for x in open(path, encoding="utf-8")]
    for meta_line_obj in (r for r in lines if "meta" in r):
        meta = meta_line_obj["meta"]
        print(json.dumps({"dpi": meta["dpi"], "measured": meta["measured"], "word": meta["word"]}))
    for rec in lines:
        if "pages" not in rec:
            continue
        cid = rec["config"]
        (font, size, script), border, cellmar = config_of(cid)
        L = font_line(cid)
        B = 0 if border is None else border / 8
        M = 0 if cellmar is None else cellmar / 20
        h = L + B + 2 * M
        rows = [k for k in range(1, ROWS + 1) if rec["found"].get("R%02dC1" % k, {}).get("page") == 1]
        base = [rec["found"]["R%02dC1" % k]["baseline"] for k in rows]
        if len(base) < 3:
            continue
        mean = (base[-1] - base[0]) / (len(base) - 1)
        print("%-16s rows %2d  h (unsnapped) %.4f  PDF mean pitch %.4f  |diff| %.4f" % (
            cid, len(base), h, mean, abs(mean - h)))


def main(argv):
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("flip")
    f.add_argument("out")
    f.add_argument("--configs", default="")
    f.add_argument("--base", type=int, default=1440)
    f.add_argument("--offsets", type=int, default=30)
    p = sub.add_parser("pdf")
    p.add_argument("out")
    p.add_argument("--configs", default="")
    p.add_argument("--base", type=int, default=1440)
    r = sub.add_parser("ref")
    r.add_argument("out")
    r.add_argument("cases")
    r.add_argument("--offsets", type=int, default=30)
    c = sub.add_parser("check")
    c.add_argument("path")
    pc = sub.add_parser("pdfcheck")
    pc.add_argument("path")
    args = ap.parse_args(argv)
    if args.cmd == "flip":
        ids = [c for c in args.configs.split(",") if c] or config_ids()
        flip_main(args.out, ids, args.base, args.offsets)
    elif args.cmd == "pdf":
        ids = [c for c in args.configs.split(",") if c] or config_ids()
        pdf_main(args.out, ids, args.base)
    elif args.cmd == "ref":
        ref_main(args.out, [c for c in args.cases.split(",") if c], args.offsets)
    elif args.cmd == "check":
        check_main(args.path)
    else:
        pdf_check(args.path)


if __name__ == "__main__":
    main(sys.argv[1:])
