# -*- coding: utf-8 -*-
"""Word 16 line widths of a paragraph that runs from one text column into a column of another width
(docs/office/word-layout-model.md §4.18, bug record 370). Hypotheses are fixed here before measuring; `run` builds the cases,
exports them with Word (a new Word per case) and prints hypothesis | hits/N.

    python -I tests/word-oracle/column_width_cases.py run DIR [CASE...]   build, export with Word (DIR/*.pdf), score
    python -I tests/word-oracle/column_width_cases.py score DIR           score the PDFs already in DIR

Found in the corpus line comparison (docs/office/word-corpus-roundtrip.md, round 10): `oxmlsdk__complex0` page 2 has a 2-column
section with `w:equalWidth="0"` (2640 and 5280 twips). Word fills the second column with lines 264 pt wide; the product breaks
the whole paragraph at the first column's 132 pt.

Letter, margins 1800 twips left and right (content 432 pt), 1440 top and bottom, 12 pt Times New Roman, single spacing, no space
after, left aligned. Section 1 holds one paragraph of `words` words `w001 w002 ...`. One variable per case against `eq`:
  eq        2 equal columns (198 pt), 520 words: the paragraph fills column 1 and goes on in column 2
  u12       columns 2640 / 5280 twips (132 / 264 pt), 300 words
  u21       columns 5280 / 2640 twips, 700 words
  u12_bal   u12 with 120 words and a continuous one-column section after it (the columns are balanced, as in complex0)
Measured: the right edge of each line, per column (the column by the line's left x).

Hypotheses:
  H0  (product) every line of the paragraph is broken at the width of the column the paragraph starts in
  H1  each line is broken at the width of the column it is placed in: the longest line of column 2 ends within one word of
      column 2's right edge and past column 1's width
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
PG = '<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/>'
LEFT = 90.0

CASES = {
    "eq": {"cols": None, "words": 520, "bal": False},
    "u12": {"cols": (2640, 5280), "words": 300, "bal": False},
    "u21": {"cols": (5280, 2640), "words": 700, "bal": False},
    "u12_bal": {"cols": (2640, 5280), "words": 120, "bal": True},
}


def widths(c):
    """The (x0, x1) of each column in points."""
    if c["cols"] is None:
        w = (432 - 36) / 2
        return [(LEFT, LEFT + w), (LEFT + w + 36, LEFT + 432)]
    a, b = (v / 20 for v in c["cols"])
    return [(LEFT, LEFT + a), (LEFT + a + 36, LEFT + a + 36 + b)]


def cols_xml(c):
    if c["cols"] is None:
        return '<w:cols w:num="2" w:space="720"/>'
    a, b = c["cols"]
    return f'<w:cols w:num="2" w:space="720" w:equalWidth="0"><w:col w:w="{a}" w:space="720"/><w:col w:w="{b}"/></w:cols>'


def body(c):
    text = " ".join(f"w{i:03d}" for i in range(1, c["words"] + 1))
    para = f'<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>'
    if not c["bal"]:
        return para + f"<w:sectPr>{PG}{cols_xml(c)}</w:sectPr>"
    sect1 = f'<w:sectPr>{PG}{cols_xml(c)}</w:sectPr>'
    return (para + f"<w:p><w:pPr>{sect1}</w:pPr></w:p>" + '<w:p><w:r><w:t>AFTER line</w:t></w:r></w:p>'
            + f'<w:sectPr><w:type w:val="continuous"/>{PG}<w:cols w:space="720"/></w:sectPr>')


def write(path, c):
    styles = (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" '
              'w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US"/></w:rPr>'
              '</w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    document = HEAD + f"<w:document {W_NS}><w:body>{body(c)}</w:body></w:document>"
    settings = HEAD + f'<w:settings {W_NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
        "</Types>",
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
        "</Relationships>",
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


def export(directory, only=None):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    try:
        for cid, c in CASES.items():
            if only and cid not in only:
                continue
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                path = os.path.abspath(os.path.join(directory, f"cw_{cid}.docx"))
                write(path, c)
                doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
                try:
                    JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
                finally:
                    JB.retry(doc.Close, SaveChanges=0)
            finally:
                word.Quit(0)
    finally:
        pythoncom.CoUninitialize()


def column_lines(pdf, c):
    """[(column, x0, x1, first word)] of the first page's lines of the paragraph (words `wNNN`)."""
    import pymupdf
    cols = widths(c)
    out = {}
    with pymupdf.open(pdf) as d:
        for w in d[0].get_text("words"):
            if not w[4].startswith("w") or not w[4][1:].isdigit():
                continue
            col = 0 if w[0] < cols[0][1] + 1 else 1
            key = (col, round(w[3], 1))
            x0, x1, first = out.get(key, (w[0], w[2], w[4]))
            out[key] = (min(x0, w[0]), max(x1, w[2]), first if x0 <= w[0] else w[4])
    return [(col, x0, x1, first) for (col, _), (x0, x1, first) in sorted(out.items())]


def score(directory, only=None):
    hits = {"H0": 0, "H1": 0}
    n = 0
    for cid, c in CASES.items():
        if only and cid not in only:
            continue
        pdf = os.path.join(directory, f"cw_{cid}.pdf")
        if not os.path.exists(pdf):
            continue
        cols = widths(c)
        lines = column_lines(pdf, c)
        right = {k: max((x1 for col, _, x1, _ in lines if col == k), default=0) for k in (0, 1)}
        count = {k: sum(1 for col, *_ in lines if col == k) for k in (0, 1)}
        w0, w1 = cols[0][1] - cols[0][0], cols[1][1] - cols[1][0]
        used1 = right[1] - cols[1][0]
        word = 30.0  # one `wNNN ` at 12 pt is about 27 pt
        h1 = w1 - word <= used1 <= w1 + 0.5
        h0 = w0 - word <= used1 <= w0 + 0.5
        n += 1
        hits["H0"] += h0
        hits["H1"] += h1
        print(f"{cid:8} col widths {w0:.1f}/{w1:.1f} lines {count[0]}/{count[1]} used col1 {right[0] - cols[0][0]:.1f} col2 {used1:.1f} H0 {h0} H1 {h1}")
    for h, v in hits.items():
        print(f"{h} | {v}/{n}")


if __name__ == "__main__":
    if len(sys.argv) < 3 or sys.argv[1] not in ("run", "score"):
        print(__doc__)
        sys.exit(2)
    only = sys.argv[3:] or None
    if sys.argv[1] == "run":
        export(sys.argv[2], only)
    score(sys.argv[2], only)
