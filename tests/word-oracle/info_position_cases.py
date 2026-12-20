# -*- coding: utf-8 -*-
"""Word's Range.Information(6) position rule (docs/office/word-y-drift.md, section 9).

    python -I tests/word-oracle/info_position_cases.py measure OUT.jsonl [--offsets N] [--configs A,B]
    python -I tests/word-oracle/info_position_cases.py analyze FILE.jsonl [FILE.jsonl ...]

measure: for each paragraph configuration and each top margin (1 twip = 0.05 pt steps, the smallest margin step
Word stores), builds a document of 60 one-line paragraphs marked P001..P060 and lets Word open it read-only in its own
invisible instance. For each paragraph it reads Range.Information(6) (pt from the page top), Range.Information(3)
(page), and the PDF baseline of the marker (PyMuPDF `origin`, pt from the page top). The display DPI and grid
(72 / dpi pt) go on the meta line. Nothing is hand-entered: every reading is what this Word reported.

analyze: tests the candidate rules on the readings. The true line top of paragraph k on a page is the top margin plus
the k lines above it, each line being the font's own line height (hhea ascender + descender + line gap, in 2048 units
per em, times the spacing multiple; exact and at-least lines are their fixed height). The candidate rules are:
  up     Info = round-half-up(top + offset) to the device grid   (the rule under test)
  even   round-half-even to the device grid                       (tie handling)
  floor  floor to the device grid                                 (one-sided)
  snap   1/600 in (0.12 pt) snap of the line top, then up         (the layout grid claim)
The offset is 0 for single, multiple and exact lines, and for an at-least line whose font line is taller than the minimum.
Where the minimum is taller, the reading sits on the glyph top: the offset is fitted (Times New Roman 12 pt at 18 pt: +4.00 to
+4.04; Calibri 11 pt at 18 pt: +4.50 to +4.54). The general form is not known.

Word runs in its own DispatchEx instance, Visible False, DisplayAlerts 0, documents opened ReadOnly, Quit in finally.
The user's Word windows are never touched. Needs pywin32 and PyMuPDF; Python 3.14 with -I.
"""
import argparse
import collections
import datetime
import json
import math
import os
import re
import statistics
import sys
import tempfile
import zipfile

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PARAS = 60
TOP_BASE = 1440  # twips: the 1 in top margin of the base document
UNIT_600 = 0.12  # 1/600 in in pt, the layout grid claim that the snap rule tests
UNITS_PER_EM = 2048
# Font line units (in 2048 units per em). Malgun Gothic 3542 is the product's own value (line_metrics.rs). Times New Roman
# 2355 and Calibri 2500 are the values the measured pitches imply (13.7988 and 13.4277 pt); the font files were not read here.
METRIC_UNITS = {"Times New Roman": 2355, "Calibri": 2500, "Malgun Gothic": 3542}
BODY = {"la": "alpha bravo charlie delta echo foxtrot golf hotel", "ko": "가을 하늘 바람 나무 구름 시냇물 들판 마을 노래"}

# name: font, font size in half points, (line rule, line value in 240ths), body text kind
CONFIGS = {
    "tnr12_single": ("Times New Roman", 24, ("auto", 240), "la"),
    "tnr12_1.5": ("Times New Roman", 24, ("auto", 360), "la"),
    "tnr12_exact18": ("Times New Roman", 24, ("exact", 360), "la"),
    "tnr12_atleast18": ("Times New Roman", 24, ("atLeast", 360), "la"),
    "calibri11_single": ("Calibri", 22, ("auto", 240), "la"),
    "calibri11_1.5": ("Calibri", 22, ("auto", 360), "la"),
    "calibri11_exact18": ("Calibri", 22, ("exact", 360), "la"),
    "calibri11_atleast18": ("Calibri", 22, ("atLeast", 360), "la"),
    "malgun12_single_ko": ("Malgun Gothic", 24, ("auto", 240), "ko"),
    "malgun12_1.5_ko": ("Malgun Gothic", 24, ("auto", 360), "ko"),
    "malgun12_exact18_ko": ("Malgun Gothic", 24, ("exact", 360), "ko"),
    "malgun12_atleast18_ko": ("Malgun Gothic", 24, ("atLeast", 360), "ko"),
}


def paragraph_xml(index, cfg):
    font, size, (rule, line), kind = CONFIGS[cfg]
    text = "P%03d %s" % (index, BODY[kind])
    rpr = ('<w:rPr><w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{f}"/><w:sz w:val="{s}"/><w:szCs w:val="{s}"/></w:rPr>'
           .format(f=font, s=size))
    ppr = '<w:pPr><w:spacing w:before="0" w:after="0" w:line="{l}" w:lineRule="{r}"/></w:pPr>'.format(l=line, r=rule)
    return '<w:p>%s<w:r>%s<w:t xml:space="preserve">%s</w:t></w:r></w:p>' % (ppr, rpr, text)


def build_docx(path, cfg, twips):
    body = "".join(paragraph_xml(i, cfg) for i in range(1, PARAS + 1))
    sect = ('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/>'
            '<w:pgMar w:top="{t}" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>'
            '</w:sectPr>').format(t=twips)
    document = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
                '<w:document xmlns:w="%s" xmlns:r="%s"><w:body>%s%s</w:body></w:document>' % (W, R, body, sect))
    settings = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:settings xmlns:w="%s"><w:compat>'
                '<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>'
                '</w:compat></w:settings>' % W)
    styles = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:styles xmlns:w="%s"><w:docDefaults><w:rPrDefault>'
              '<w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Malgun Gothic"/>'
              '<w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" '
              'w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults></w:styles>' % W)
    content_types = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
                     '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                     '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                     '<Default Extension="xml" ContentType="application/xml"/>'
                     '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                     '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                     '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
                     '</Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="%s/officeDocument" Target="word/document.xml"/></Relationships>' % R)
    doc_rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                '<Relationship Id="rId1" Type="%s/styles" Target="styles.xml"/>'
                '<Relationship Id="rId2" Type="%s/settings" Target="settings.xml"/></Relationships>' % (R, R))
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", content_types)
        z.writestr("_rels/.rels", rels)
        z.writestr("word/_rels/document.xml.rels", doc_rels)
        z.writestr("word/document.xml", document)
        z.writestr("word/styles.xml", styles)
        z.writestr("word/settings.xml", settings)


def display_grid():
    """One device pixel, 72 / dpi pt, for the display Word lays out at (DPI awareness set first)."""
    import ctypes
    ctypes.windll.shcore.SetProcessDpiAwareness(2)
    dpi = ctypes.windll.user32.GetDpiForSystem()
    return dpi, 72 / dpi


def read_pdf_baselines(pdf):
    """Page and baseline (pt from the page top) of each marker's first span in Word's PDF export."""
    import pymupdf
    found = {}
    with pymupdf.open(pdf) as d:
        for number, page in enumerate(d, start=1):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    for span in line["spans"]:
                        m = re.match(r"P(\d{3})(?=[ \x07]|$)", span["text"].strip())
                        if m and int(m.group(1)) not in found:
                            found[int(m.group(1))] = {"pdf_page": number, "baseline": round(span["origin"][1], 3)}
    return found


def measure_one(word, cfg, twips, scratch):
    path = os.path.join(scratch, "case.docx")
    build_docx(path, cfg, twips)
    doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                              Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
    try:
        doc.Windows(1).View.Type = 3  # print layout: Information() reports page positions
        doc.Repaginate()
        paras = []
        for p in doc.Paragraphs:
            text = p.Range.Text
            if not text.startswith("P"):
                continue
            start = doc.Range(p.Range.Start, p.Range.Start)
            paras.append({"k": int(text[1:4]), "page": start.Information(3), "info_y": start.Information(6)})
        pdf = os.path.join(scratch, "case.pdf")
        doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0, Range=0,
                                Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False,
                                BitmapMissingFonts=True, UseISO19005_1=False)
        baselines = read_pdf_baselines(pdf)
        pages = doc.ComputeStatistics(2)
    finally:
        try:
            doc.Close(False)
        except Exception:
            pass
    for p in paras:
        b = baselines.get(p["k"], {})
        p["pdf_page"] = b.get("pdf_page")
        p["baseline"] = b.get("baseline")
    return {"pages": pages, "paras": paras}


def measure(out, offsets, configs):
    import pythoncom
    import win32com.client as wc
    dpi, grid = display_grid()
    chosen = [c for c in CONFIGS if not configs or any(c.startswith(p) for p in configs)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    try:
        meta = {"meta": {"word": word.Version, "build": word.Build, "measured": datetime.date.today().isoformat(),
                         "generator": "tests/word-oracle/info_position_cases.py", "dpi": dpi, "grid_pt": round(grid, 4),
                         "paragraphs": PARAS, "offsets": offsets, "configs": chosen}}
        with open(out, "w", encoding="utf-8", newline="\n") as f:
            f.write(json.dumps(meta, ensure_ascii=False) + "\n")
            with tempfile.TemporaryDirectory() as scratch:
                for cfg in chosen:
                    for d in range(offsets):
                        twips = TOP_BASE + d
                        result = measure_one(word, cfg, twips, scratch)
                        row = {"config": cfg, "twips": twips, "top_pt": twips / 20, **result}
                        f.write(json.dumps(row, ensure_ascii=False) + "\n")
                    print(cfg, "done", flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()


# ---------------------------------------------------------------- analysis

def line_pitch(cfg):
    """The pitch (pt) of one line of this configuration, from the font's metrics or the fixed height."""
    font, size, (rule, line), _ = CONFIGS[cfg]
    natural = size / 2 * METRIC_UNITS[font] / UNITS_PER_EM
    if rule == "exact":
        return line / 20
    if rule == "atLeast":
        return max(line / 20, natural)  # the taller of the fixed minimum and the font's own line
    return natural * line / 240


def half_up(x, grid):
    return math.floor(x / grid + 0.5 + 1e-9) * grid


def half_even(x, grid):
    return round(x / grid) * grid


def floor_to(x, grid):
    return math.floor(x / grid + 1e-9) * grid


def snap_then_up(x, grid):
    return half_up(half_up(x, UNIT_600), grid)


def samples_of(rows):
    """(line top, Word y, PDF baseline) for every marked paragraph; the line top counts lines from the page's first."""
    out = []
    for row in rows:
        first = {}
        for p in row["paras"]:
            first.setdefault(p["page"], p["k"])
        pitch = line_pitch(row["config"])
        for p in row["paras"]:
            top = row["top_pt"] + (p["k"] - first[p["page"]]) * pitch
            out.append((top, p["info_y"], p["baseline"], p["page"], row["twips"]))
    return out


def analyze(paths):
    rows, meta = [], None
    for path in paths:
        lines = [json.loads(x) for x in open(path, encoding="utf-8")]
        meta = meta or lines[0]["meta"]
        rows.extend(lines[1:])
    grid = meta["grid_pt"]
    print("Word %s (build %s), display %d dpi, grid %s pt, %d documents" % (meta["word"], meta["build"], meta["dpi"], grid, len(rows)))
    by = collections.defaultdict(list)
    for row in rows:
        by[row["config"]].append(row)
    total = collections.Counter()
    for cfg in CONFIGS:
        if cfg not in by:
            continue
        s = samples_of(by[cfg])
        n = len(s)
        resid = [b - top for top, _, b, _, _ in s if b is not None]
        print("\n[%s] pitch %.5f pt, %d readings, PDF baseline - line top: mean %.3f, sd %.3f"
              % (cfg, line_pitch(cfg), n, statistics.mean(resid), statistics.pstdev(resid)))
        at_least = CONFIGS[cfg][2][0] == "atLeast"
        if at_least:
            # Where the fixed minimum is taller than the font's own line, the reading sits on the glyph top: an offset.
            # Where the font's own line is taller, the at-least line is an ordinary single line (offset 0).
            fits = [(sum(1 for top, y, _, _, _ in s if abs(half_up(top + off / 100, grid) - y) < 1e-6) / n, off / 100)
                    for off in range(-100, 1000)]
            full = [off for frac, off in fits if frac == 1.0]
            zero = sum(1 for top, y, _, _, _ in s if abs(half_up(top, grid) - y) < 1e-6) / n
            print("  offset 0 (own line taller): match %.4f; offsets matching every reading: %s"
                  % (zero, "%+.2f..%+.2f pt" % (min(full), max(full)) if full else "none"))
            if zero < 1.0:
                print("  glyph-top offset needed where the minimum is taller: %s" % ("%+.2f..%+.2f pt" % (min(full), max(full)) if full else "none"))
            total["atleast_readings"] += n
            continue
        for name, fn in (("up (tested)", half_up), ("even", half_even), ("floor", floor_to), ("snap 1/600 then up", snap_then_up)):
            hits = sum(1 for top, y, _, _, _ in s if abs(fn(top, grid) - y) < 1e-6)
            print("  %-20s %5d / %d  %.4f" % (name, hits, n, hits / n))
        full = [off for off in range(-10, 11) if sum(1 for top, y, _, _, _ in s if abs(half_up(top + off / 100, grid) - y) < 1e-6) == n]
        print("  offsets matching every reading: %+.2f..%+.2f pt" % (min(full) / 100, max(full) / 100) if full else "  no offset in -0.10..+0.10 matches every reading")
        hits = sum(1 for top, y, _, _, _ in s if abs(half_up(top, grid) - y) < 1e-6)
        total["readings"] += n
        total["up_hits"] += hits
    print("\nTotal non-glyph-top readings %d, tested rule matches %d (%.4f); glyph-top readings %d"
          % (total["readings"], total["up_hits"], total["up_hits"] / max(1, total["readings"]), total["atleast_readings"]))


def main(argv):
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    m = sub.add_parser("measure")
    m.add_argument("out")
    m.add_argument("--offsets", type=int, default=40)
    m.add_argument("--configs", default="", help="comma-separated name prefixes; default all")
    a = sub.add_parser("analyze")
    a.add_argument("paths", nargs="+")
    args = ap.parse_args(argv)
    if args.cmd == "measure":
        measure(args.out, args.offsets, [c for c in args.configs.split(",") if c])
    else:
        analyze(args.paths)


if __name__ == "__main__":
    main(sys.argv[1:])
