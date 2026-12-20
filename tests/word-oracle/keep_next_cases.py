# -*- coding: utf-8 -*-
"""Measure Word's pages for w:keepNext cases (bugs/docx-style-page-breaks.md, crates/flow/src/layout.rs `keep_tests`).

    python -I tests/word-oracle/keep_next_cases.py OUT_DIR > result.json

Writes one small DOCX per case into OUT_DIR, opens each read-only in Word (invisible), and prints for every paragraph the page and
top (points) of its first line, the page of its last line, and the left edge (points) of its first line. Word is quit in `finally`.

Page: 210 mm x 225 pt, top and bottom margins 72 pt, so 81 pt of text hold four lines of 18 pt (exact spacing, no space before or
after). Lines inside a paragraph are joined by `<w:br/>`. Cases named `H_*` have two columns. Widow control is written on or off
explicitly on every paragraph.
"""
import json
import os
import sys
import zipfile
from xml.sax.saxutils import escape

WD_ACTIVE_END_PAGE = 3
WD_HORIZONTAL_POSITION = 5
WD_VERTICAL_POSITION = 6


def para(name, lines, keep=False, widow=True):
    ppr = "<w:keepNext/>" if keep else ""
    ppr += "<w:widowControl/>" if widow else '<w:widowControl w:val="0"/>'
    ppr += '<w:spacing w:before="0" w:after="0" w:line="360" w:lineRule="exact"/>'
    runs = "<w:br/>".join(f'<w:t xml:space="preserve">{escape(name)}-{i + 1}</w:t>' for i in range(lines))
    return f'<w:p><w:pPr>{ppr}</w:pPr><w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="20"/></w:rPr>{runs}</w:r></w:p>'


def write_docx(path, paragraphs, columns):
    cols = '<w:cols w:num="2" w:space="567"/>' if columns else ""
    sect = ('<w:sectPr><w:pgSz w:w="11906" w:h="4500"/>'
            '<w:pgMar w:top="1440" w:right="1701" w:bottom="1440" w:left="1701" w:header="720" w:footer="720" w:gutter="0"/>'
            + cols + "</w:sectPr>")
    document = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
                'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>'
                + "".join(paragraphs) + sect + "</w:body></w:document>")
    content_types = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                     '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                     '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                     '<Default Extension="xml" ContentType="application/xml"/>'
                     '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                     '</Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
            '</Relationships>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", content_types)
        z.writestr("_rels/.rels", rels)
        z.writestr("word/document.xml", document)


def cases():
    chain = [para("filler", 3), para("h1", 1, keep=True), para("h2", 1, keep=True), para("body", 2)]
    return {
        "B_chain": chain,
        "B_nokeep": [para("filler", 3), para("h1", 1), para("h2", 1), para("body", 2)],
        "C2_heading_2line_body": [para("filler", 2), para("heading", 1, keep=True), para("body", 2)],
        "C2_nokeep": [para("filler", 2), para("heading", 1), para("body", 2)],
        "D_stays_2room": [para("filler", 1), para("heading", 1, keep=True), para("body", 4)],
        "F_widow_off_body": [para("filler", 2), para("heading", 1, keep=True), para("body", 2, widow=False)],
        "G_long_chain": [para("filler", 3)] + [para(f"k{i}", 1, keep=True) for i in range(1, 6)] + [para("body", 1)],
        "H_columns": [para("filler", 3), para("h1", 1, keep=True), para("body", 2)],
        "H_columns_nokeep": [para("filler", 3), para("h1", 1), para("body", 2)],
    }


def measure(folder):
    import win32com.client  # pywin32; run with the interpreter that has it
    results = {}
    word = win32com.client.DispatchEx("Word.Application")
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for name in sorted(f for f in os.listdir(folder) if f.endswith(".docx")):
            doc = word.Documents.Open(os.path.abspath(os.path.join(folder, name)), ReadOnly=True, AddToRecentFiles=False)
            try:
                doc.ActiveWindow.View.Type = 3
                rows = []
                for paragraph in doc.Paragraphs:
                    r = paragraph.Range
                    first = doc.Range(r.Start, r.Start)
                    last = doc.Range(r.End - 1, r.End - 1)
                    rows.append({
                        "text": r.Text.split("\r")[0][:24],
                        "first_page": first.Information(WD_ACTIVE_END_PAGE),
                        "first_y": round(first.Information(WD_VERTICAL_POSITION), 2),
                        "first_x": round(first.Information(WD_HORIZONTAL_POSITION), 2),
                        "last_page": last.Information(WD_ACTIVE_END_PAGE),
                    })
                results[name] = {"pages": doc.ComputeStatistics(2), "paragraphs": rows}
            finally:
                doc.Close(SaveChanges=0)
    finally:
        word.Quit()
    return results


def main():
    folder = sys.argv[1]
    os.makedirs(folder, exist_ok=True)
    for name, paragraphs in cases().items():
        write_docx(os.path.join(folder, name + ".docx"), paragraphs, columns=name.startswith("H_"))
    print(json.dumps(measure(folder), ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main()
