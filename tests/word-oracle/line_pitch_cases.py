# -*- coding: utf-8 -*-
"""Measure Word 16's line pitch (vertical distance between consecutive one-line paragraphs) for the line-height rule.

    & "$env:LOCALAPPDATA\\Programs\\Python\\Python314\\python.exe" -I tests/word-oracle/line_pitch_cases.py OUT_DIR > result.json

Matrix: font (Malgun Gothic, Times New Roman, Calibri, Pretendard) x size (10, 10.5, 11, 12, 14, 16 pt) x line rule
(single 240 auto, 1.15 276 auto, 1.5 360 auto, double 480 auto, exact 18 pt, atLeast 12 pt), Latin text. Malgun Gothic also gets
Hangul text (`ko`), because the line height of a run follows the East Asian font for Hangul characters.

Each case is written as several DOCX files that differ only in the top margin (+0, +0.1, +0.2, +0.3, +0.4 pt). Each file has 40
paragraphs of one line each, space before and after 0, in the font under test. The page is 1584 pt tall (Word's maximum), so lines
on page 1 are compared. For each paragraph, the vertical position is read with `Range.Information(wdVerticalPositionRelativeToPage)`
(6). Word returns these positions quantized (the consecutive differences are multiples of 0.5 pt), so the endpoint difference is
not precise enough. The pitch is the least-squares slope of position against line index over all page-1 lines of all files. The
top-margin offsets move the quantization phase, so the slope resolves about 0.001 pt.

`ComputeStatistics(wdStatisticLines)` confirms the line count of each file. Word is opened invisible and read-only, and each document
is closed in `finally`, and Word quits in `finally`. The script writes OUT_DIR/line_pitch_results.json and prints a table to stdout.
"""
import json
import os
import sys
import zipfile
from xml.sax.saxutils import escape

WD_VERTICAL_POSITION = 6
WD_ACTIVE_END_PAGE = 3
WD_STATISTIC_LINES = 1
WD_PRINT_VIEW = 3

N_PARA = 40
PAGE_H_PT = 1584
MARGIN_TB_PT = 36
TOP_SHIFTS_PT = [0.0, 0.1, 0.2, 0.3, 0.4]
W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'

FONTS = ["Malgun Gothic", "Times New Roman", "Calibri", "Pretendard"]
SIZES_PT = [10, 10.5, 11, 12, 14, 16]
# name -> (w:line, w:lineRule)
RULES = {
    "single": (240, "auto"),
    "1.15": (276, "auto"),
    "1.5": (360, "auto"),
    "double": (480, "auto"),
    "exact18": (360, "exact"),
    "atleast12": (240, "atLeast"),
}


def cases():
    """(font, size, rule, text) tuples. `text` is 'latin' or 'ko'."""
    for font in FONTS:
        for size in SIZES_PT:
            for rule in RULES:
                yield font, size, rule, "latin"
    for size in SIZES_PT:
        for rule in RULES:
            yield "Malgun Gothic", size, rule, "ko"


def line_text(kind, index):
    return ("한글 문단 %d 맑은 고딕 줄 높이" % (index + 1)) if kind == "ko" else ("line paragraph %d" % (index + 1))


def write_docx(path, font, size_pt, rule, kind, top_pt):
    line, line_rule = RULES[rule]
    size_half = int(round(size_pt * 2))
    styles = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles %s><w:docDefaults><w:rPrDefault><w:rPr>'
              '<w:rFonts w:ascii="%s" w:hAnsi="%s" w:eastAsia="%s" w:cs="%s"/><w:sz w:val="%d"/><w:szCs w:val="%d"/>'
              '</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr></w:pPrDefault>'
              '</w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
              '</w:styles>') % (W_NS, font, font, font, font, size_half, size_half)
    paragraphs = []
    for index in range(N_PARA):
        paragraphs.append('<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="%d" w:lineRule="%s"/></w:pPr>'
                          '<w:r><w:t xml:space="preserve">%s</w:t></w:r></w:p>'
                          % (line, line_rule, escape(line_text(kind, index))))
    sect = ('<w:sectPr><w:pgSz w:w="11906" w:h="%d"/>'
            '<w:pgMar w:top="%d" w:right="1440" w:bottom="%d" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>'
            '</w:sectPr>') % (PAGE_H_PT * 20, round(top_pt * 20), MARGIN_TB_PT * 20)
    document = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document %s><w:body>%s%s</w:body></w:document>'
                % (W_NS, ''.join(paragraphs), sect))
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
        z.writestr("word/document.xml", document)
        z.writestr("word/styles.xml", styles)


def measure(word, path):
    doc = word.Documents.Open(os.path.abspath(path), ReadOnly=True, AddToRecentFiles=False)
    try:
        doc.ActiveWindow.View.Type = WD_PRINT_VIEW
        tops = []
        pages = []
        for index in range(1, N_PARA + 1):
            rng = doc.Paragraphs(index).Range
            tops.append(rng.Information(WD_VERTICAL_POSITION))
            pages.append(rng.Information(WD_ACTIVE_END_PAGE))
        lines = doc.ComputeStatistics(WD_STATISTIC_LINES)
        return tops, pages, lines
    finally:
        doc.Close(SaveChanges=0)


def slope_and_intercept(points):
    """Least-squares fit of y = a + b * i over (i, y) pairs."""
    n = len(points)
    mx = sum(i for i, _ in points) / n
    my = sum(y for _, y in points) / n
    sxx = sum((i - mx) ** 2 for i, _ in points)
    sxy = sum((i - mx) * (y - my) for i, y in points)
    b = sxy / sxx
    return b, my - b * mx


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: line_pitch_cases.py OUT_DIR")
    out_dir = sys.argv[1]
    os.makedirs(out_dir, exist_ok=True)
    import win32com.client

    results = []
    word = win32com.client.DispatchEx("Word.Application")
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        installed = set(word.FontNames)
        for font, size, rule, kind in cases():
            points = []
            per_shift = []
            line_counts = []
            for shift in TOP_SHIFTS_PT:
                path = os.path.join(out_dir, "pitch_%s_%s_%s_%s_%d.docx" % (
                    font.replace(" ", ""), str(size).replace(".", "_"), rule.replace(".", "_"), kind, int(round(shift * 10))))
                write_docx(path, font, size, rule, kind, MARGIN_TB_PT + shift)
                tops, pages, lines = measure(word, path)
                line_counts.append(lines)
                on_first = [i for i, p in enumerate(pages) if p == pages[0]]
                for i in on_first:
                    points.append((i, tops[i]))
                per_shift.append({"shift_pt": shift, "first_top_pt": tops[0], "lines_on_first_page": len(on_first)})
            pitch, intercept = slope_and_intercept(points)
            residuals = [y - (intercept + pitch * i) for i, y in points]
            results.append({
                "font": font,
                "font_installed": font in installed,
                "size_pt": size,
                "rule": rule,
                "text": kind,
                "pitch_pt": round(pitch, 4),
                "intercept_pt": round(intercept, 4),
                "points": len(points),
                "max_abs_residual_pt": round(max(abs(r) for r in residuals), 3),
                "lines_word_counted": line_counts,
                "per_shift": per_shift,
            })
            print("%s\t%s\t%s\t%s\t%.4f\t%d\t%.3f" % (font, size, rule, kind, pitch, len(points), max(abs(r) for r in residuals)))
    finally:
        word.Quit()

    with open(os.path.join(out_dir, "line_pitch_results.json"), "w", encoding="utf-8") as f:
        json.dump(results, f, ensure_ascii=False, indent=1)


if __name__ == "__main__":
    main()
