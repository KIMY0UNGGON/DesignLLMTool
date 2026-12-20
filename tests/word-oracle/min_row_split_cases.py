"""Word 16: a table row with a minimum height (`w:trHeight`, at least) that straddles the page bottom (docs/office/word-layout-model.md
§4.37, record 408).

Letter, 1 in margins (body 72-720), TNR 12, single spacing, widow control off, 0.5 pt single borders, cell margins 0. An empty
paragraph of exact height `H` puts the table's top at 72 + H. The table has four rows of three columns ("m1".., "r1".., "x1"..);
row 2 holds `N` paragraphs "a1".. in column 2, has the minimum height `MIN` pt (none when 0) and, with `merged`, column 1 is merged
over the four rows ("M"). With H = 590 row 2 starts about 42.8 pt above the body bottom, room for three lines. The result is every
text line (page, baseline, x, text) and every horizontal border.

    python -I tests/word-oracle/min_row_split_cases.py run DIR [CASE ...]
    python -I tests/word-oracle/min_row_split_cases.py show DIR [CASE ...]
"""
import json
import os
import sys
import zipfile

NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'

# name: (spacer H pt, N lines in row 2, minimum height pt of row 2, column 1 merged[, top and bottom cell margin twips])
CASES = {
    "n4_min0": (590, 4, 0, False),
    "n4_min30": (590, 4, 30, False),
    "n4_min40": (590, 4, 40, False),
    "n4_min45": (590, 4, 45, False),
    "n4_min60": (590, 4, 60, False),
    "n4_min100": (590, 4, 100, False),
    "n8_min60": (590, 8, 60, False),
    "n8_min100": (590, 8, 100, False),
    "vm_n4_min30": (590, 4, 30, True),
    "vm_n4_min45": (590, 4, 45, True),
    # Top and bottom cell margins 2.85 pt (57 twips): row 2 starts 5.7 pt lower, room 37.6 pt, two lines.
    "mar_min0": (590, 4, 0, False, 57),
    "mar_min30": (590, 4, 30, False, 57),
    "mar_min34": (590, 4, 34, False, 57),
    "mar_min38": (590, 4, 38, False, 57),
    "mar_min100": (590, 4, 100, False, 57),
}


def para(text, extra=""):
    return f'<w:p><w:pPr>{extra}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>'


def document(case):
    h, n, least, merged, mar = (CASES[case] + (0,))[:5]
    tw = lambda pt: int(round(pt * 20))
    def cell(width, paras, merge=None):
        vm = {"restart": '<w:vMerge w:val="restart"/>', "cont": "<w:vMerge/>", None: ""}[merge]
        return f'<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{vm}</w:tcPr>{"".join(paras)}</w:tc>'
    rows = []
    for k in range(1, 5):
        if merged:
            c1 = cell(1500, [para("M")], "restart") if k == 1 else cell(1500, [para("")], "cont")
        else:
            c1 = cell(1500, [para(f"m{k}")])
        c2 = cell(3000, [para(f"a{i}") for i in range(1, n + 1)] if k == 2 else [para(f"r{k}")])
        c3 = cell(1500, [para(f"x{k}")])
        trpr = f'<w:trPr><w:trHeight w:val="{tw(least)}" w:hRule="atLeast"/></w:trPr>' if (k == 2 and least) else ""
        rows.append(f"<w:tr>{trpr}{c1}{c2}{c3}</w:tr>")
    border = "".join(f'<w:{s} w:val="single" w:sz="4" w:space="0" w:color="000000"/>' for s in ("top", "left", "bottom", "right", "insideH", "insideV"))
    tbl = ('<w:tbl><w:tblPr><w:tblW w:w="6000" w:type="dxa"/><w:tblLayout w:type="fixed"/>'
           f'<w:tblBorders>{border}</w:tblBorders><w:tblCellMar><w:top w:w="{mar}" w:type="dxa"/>'
           f'<w:left w:w="100" w:type="dxa"/><w:bottom w:w="{mar}" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr>'
           '<w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="3000"/><w:gridCol w:w="1500"/></w:tblGrid>' + "".join(rows) + "</w:tbl>")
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
    return " ".join(f"{l[3]}@{l[0]}:{l[1]}" for l in text if l[3][0] in "ar")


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
