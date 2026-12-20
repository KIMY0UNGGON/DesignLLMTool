"""Word 16: a vertically merged cell (`w:vMerge`) with `w:vAlign` whose rows a page break divides (docs/office/word-layout-model.md
§4.38, record 409; record 308 `lt_center`).

Letter, 1 in margins (body 72-720), TNR 12, single spacing, widow control off, 0.5 pt single borders, cell margins 0. An empty
paragraph of exact height `H` puts the table's top at 72 + H. The table has `R` rows of two columns: column 1 is merged over all rows
with `P` paragraphs "c1".. and the vertical alignment `A`; column 2 holds "r1".. one line per row (13.8 pt). `H` is chosen so that the
page breaks after row `K` (K = 0: the table fits the page). The result is every text line (page, baseline, x, text) and every
horizontal border.

    python -I tests/word-oracle/vmerge_center_cases.py run DIR [CASE ...]
    python -I tests/word-oracle/vmerge_center_cases.py show DIR [CASE ...]
"""
import json
import os
import sys
import zipfile

NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'

# name: (rows R, paragraphs P, alignment A, break after row K)
CASES = {}
for k in (0, 2, 3, 4, 5):
    CASES[f"c_k{k}"] = (6, 3, "center", k)
CASES["top_k4"] = (6, 3, "top", 4)
CASES["bottom_k4"] = (6, 3, "bottom", 4)
CASES["c_p1_k4"] = (6, 1, "center", 4)
CASES["c_p1_k2"] = (6, 1, "center", 2)
CASES["c_r10_k4"] = (10, 3, "center", 4)
CASES["c_r10_k7"] = (10, 3, "center", 7)


def para(text, extra=""):
    return f'<w:p><w:pPr>{extra}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>'


def spacer_height(rows, k):
    """Table top 72 + H so that row K ends about 5 pt above the body bottom (rows 13.8 pt and a 0.5 pt line)."""
    return 100 if k == 0 else round(648 - 13.8 * k - 5 - 0.5 * k, 1)


def document(case):
    rows_n, paras, align, k = CASES[case]
    h = spacer_height(rows_n, k)
    tw = lambda pt: int(round(pt * 20))
    rows = []
    for r in range(1, rows_n + 1):
        if r == 1:
            c1 = (f'<w:tc><w:tcPr><w:tcW w:w="1500" w:type="dxa"/><w:vMerge w:val="restart"/><w:vAlign w:val="{align}"/></w:tcPr>'
                  + "".join(para(f"c{i}") for i in range(1, paras + 1)) + "</w:tc>")
        else:
            c1 = '<w:tc><w:tcPr><w:tcW w:w="1500" w:type="dxa"/><w:vMerge/></w:tcPr><w:p/></w:tc>'
        c2 = f'<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{para(f"r{r}")}</w:tc>'
        rows.append(f"<w:tr>{c1}{c2}</w:tr>")
    border = "".join(f'<w:{s} w:val="single" w:sz="4" w:space="0" w:color="000000"/>' for s in ("top", "left", "bottom", "right", "insideH", "insideV"))
    tbl = ('<w:tbl><w:tblPr><w:tblW w:w="4500" w:type="dxa"/><w:tblLayout w:type="fixed"/>'
           f'<w:tblBorders>{border}</w:tblBorders><w:tblCellMar><w:top w:w="0" w:type="dxa"/>'
           '<w:left w:w="100" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr>'
           '<w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="3000"/></w:tblGrid>' + "".join(rows) + "</w:tbl>")
    spacer = f'<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{tw(h)}" w:lineRule="exact"/></w:pPr></w:p>'
    body = (spacer + tbl + para("END") +
            '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>')
    rpr = '<w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:rPrDefault>'
    styles = (f'{HEAD}<w:styles {NS}><w:docDefaults>{rpr}<w:pPrDefault><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/>'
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
    """Every text line [page, baseline, x, text] and every horizontal border ["line", page, y, x0, x1]."""
    import pymupdf
    out = []
    with pymupdf.open(pdf) as d:
        for n, page in enumerate(d):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    text = "".join(s["text"] for s in line["spans"]).strip()
                    if text:
                        out.append([n + 1, round(line["spans"][0]["origin"][1], 2), round(line["spans"][0]["origin"][0], 2), text])
            for dr in page.get_drawings():
                r = dr["rect"]
                if r.height < 1.5 and r.width > 20:
                    out.append(["line", n + 1, round((r.y0 + r.y1) / 2, 2), round(r.x0, 1), round(r.x1, 1)])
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
    text = [l for l in lines if l[0] != "line"]
    return " ".join(f"{l[3]}@{l[0]}:{l[1]}" for l in text if l[3][0] in "cr")


def show(directory, only=None):
    out = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for case, lines in out.items():
        if not only or case in only:
            print(case, summary(lines))
            print("   ", [l[1:3] for l in lines if l[0] == "line"])


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "build":
        os.makedirs(sys.argv[2], exist_ok=True)
        for case in CASES:
            write(os.path.join(sys.argv[2], case + ".docx"), case)
