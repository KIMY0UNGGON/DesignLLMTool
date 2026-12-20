"""Word 16: a table row whose lines fit the page but whose cell paragraph space after does not (docs/office/word-layout-model.md
§4.34, record 405).

Letter, 1 in margins (body 72-720), TNR 12, single spacing, no table borders, cell margins 0. An empty paragraph of exact height
`H` puts the table's top at 72 + H; the table has `n` rows of one cell, each "Rk" with the space after `A` (and `L` lines, a
bottom cell margin `MB`). The result is the page and baseline of every row's first line, so the row that starts page 2 shows
which rule Word applies.

    python -I tests/word-oracle/row_end_space_cases.py run DIR [CASE ...]
    python -I tests/word-oracle/row_end_space_cases.py show DIR [CASE ...]
"""
import json
import os
import sys
import zipfile

NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'

# name: (spacer H pt, rows n, space after A pt, lines L, bottom margin MB pt)
CASES = {}
# One-line rows 13.8 + 8 = 21.8 pt from 72 + H: row 26 spans [72 + H + 545, 72 + H + 566.8]. Its line ends at 72 + H + 558.8.
for h in range(76, 92, 2):
    CASES[f"a8_h{h}"] = (h, 30, 8, 1, 0)
# Two-line rows: 27.6 + 8 = 35.6 pt; row 16 spans [72 + H + 534, 72 + H + 569.6], its lines end at 72 + H + 561.6.
for h in range(82, 96, 2):
    CASES[f"l2_h{h}"] = (h, 20, 8, 2, 0)
# Bottom cell margin 8 pt instead of space after: rows 21.8 pt as in a8.
for h in (80, 84, 88):
    CASES[f"mb8_h{h}"] = (h, 30, 0, 1, 8)
# At the page top: a row taller than the page by its space after only (46 lines of 13.8 = 634.8, after 16): it cannot move.
CASES["top_l46"] = (0, 1, 16, 46, 0)


def document(case):
    h, n, after, lines, mb = CASES[case]
    tw = lambda pt: int(round(pt * 20))
    ppr = f'<w:pPr><w:spacing w:before="0" w:after="{tw(after)}" w:line="240" w:lineRule="auto"/></w:pPr>'
    rows = []
    for k in range(1, n + 1):
        text = "</w:t><w:br/><w:t>".join(f"R{k}" + ("" if i == 0 else f" line {i + 1}") for i in range(lines))
        mar = f'<w:tcMar><w:bottom w:w="{tw(mb)}" w:type="dxa"/></w:tcMar>' if mb else ""
        rows.append(f'<w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/>{mar}</w:tcPr><w:p>{ppr}<w:r><w:t>{text}</w:t></w:r></w:p></w:tc></w:tr>')
    tbl = ('<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/>'
           '<w:left w:w="0" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr>'
           '<w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>' + "".join(rows) + "</w:tbl>")
    spacer = (f'<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{tw(h)}" w:lineRule="exact"/></w:pPr></w:p>' if h else "")
    body = (spacer + tbl + '<w:p><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr><w:r><w:t>END</w:t></w:r></w:p>'
            '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>')
    rpr = '<w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:rPrDefault>'
    styles = (f'{HEAD}<w:styles {NS}><w:docDefaults>{rpr}<w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/>'
              '</w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/>'
              '</w:style></w:styles>')
    settings = f'{HEAD}<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    return f"{HEAD}<w:document {NS}><w:body>{body}</w:body></w:document>", styles, settings


def write(path, case):
    doc, styles, settings = document(case)
    R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="xml" ContentType="application/xml"/>'
                   '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                   '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                   '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
                   "</Types>")
        z.writestr("_rels/.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{R}officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{R}styles" Target="styles.xml"/><Relationship Id="rId2" Type="{R}settings" Target="settings.xml"/>'
                   "</Relationships>")
        z.writestr("word/document.xml", doc)
        z.writestr("word/styles.xml", styles)
        z.writestr("word/settings.xml", settings)


def read_pdf(pdf):
    """Each line that starts with "R": [page, baseline, text]."""
    import pymupdf
    out = []
    with pymupdf.open(pdf) as d:
        for n, page in enumerate(d):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    text = "".join(s["text"] for s in line["spans"]).strip()
                    if text.startswith("R") or text == "END":
                        out.append([n + 1, round(line["spans"][0]["origin"][1], 2), text])
    return out


def run_cases(directory, only=None):
    import threading
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from corpus_roundtrip import Word, retry
    os.makedirs(directory, exist_ok=True)
    out_path = os.path.join(directory, "result.json")
    out = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}
    for case in CASES:
        if only and case not in only:
            continue
        path = os.path.abspath(os.path.join(directory, case + ".docx"))
        pdf = path[:-5] + ".pdf"
        write(path, case)
        word = Word()
        timer = threading.Timer(90, word.kill)
        timer.start()
        doc = None
        try:
            doc = retry(lambda: word.app.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False))
            retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
        finally:
            timer.cancel()
            if doc is not None:
                try:
                    doc.Close(False)
                except Exception:
                    pass
            word.quit()
        out[case] = read_pdf(pdf)
        print(case, summary(out[case]), flush=True)
        with open(out_path, "w", encoding="utf-8") as f:
            json.dump(out, f, ensure_ascii=False)


def summary(lines):
    """The last row on page 1 and the first on page 2."""
    p1 = [l for l in lines if l[0] == 1 and l[2] != "END" and " line" not in l[2]]
    p2 = [l for l in lines if l[0] == 2 and " line" not in l[2]]
    return f"p1 last {p1[-1][2]}@{p1[-1][1]} | p2 first {p2[0][2]}@{p2[0][1]}" if p1 and p2 else str(lines[:3])


def show(directory, only=None):
    out = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for case, lines in out.items():
        if not only or case in only:
            print(case, summary(lines))


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "build":
        os.makedirs(sys.argv[2], exist_ok=True)
        for case in CASES:
            write(os.path.join(sys.argv[2], case + ".docx"), case)
