"""Word 16: where a floating table (`w:tblpPr`) stands and how the body's text goes around it (docs/office/word-layout-model.md
§4.40, record 421).

Letter, 1 in margins (body 72-720, column 468 wide), TNR 12, single spacing, no space after, widow control off, compatibility mode 15.
The body is the paragraphs `before` ("A1".., one line each), then a table of three rows "r1".."r3" (one column, 0.5 pt single
borders, cell margins 0 top and bottom), then "B1".."B12". The table's `w:tblpPr` and width vary, one variable per case. The result is
every text line (page, baseline, x, text) and every horizontal border ("line", page, y, x0, x1).

    python -I tests/word-oracle/float_table_cases.py run DIR [CASE ...]
    python -I tests/word-oracle/float_table_cases.py show DIR [CASE ...]
    python -I tests/word-oracle/float_table_cases.py pdf DIR      (Word's lines of the DOCX files in DIR, record 422)
"""
import json
import os
import sys
import zipfile

NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'

# name: (paragraphs before, tblpPr attributes or None for an inline table, table width twips, space after "A" paragraphs twips)
CASES = {
    "inline": (1, None, 9360, 0),
    "page_y": (1, 'w:vertAnchor="page" w:horzAnchor="margin" w:tblpY="2880"', 9360, 0),
    "page_y_first": (0, 'w:vertAnchor="page" w:horzAnchor="margin" w:tblpY="2880"', 9360, 0),
    "margin_y": (1, 'w:vertAnchor="margin" w:horzAnchor="margin" w:tblpY="1440"', 9360, 0),
    "text_y": (1, 'w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="1032"', 9360, 0),
    "text_y_first": (0, 'w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="1032"', 9360, 0),
    "text_y_a3": (3, 'w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="1032"', 9360, 0),
    "text_y0": (1, 'w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="0"', 9360, 0),
    "page_y_dist": (1, 'w:vertAnchor="page" w:horzAnchor="margin" w:tblpY="2880" w:topFromText="288" w:bottomFromText="288"', 9360, 0),
    "page_y_over": (3, 'w:vertAnchor="page" w:horzAnchor="margin" w:tblpY="1600"', 9360, 0),
    "page_y_over_part": (3, 'w:vertAnchor="page" w:horzAnchor="margin" w:tblpY="1800"', 9360, 0),
    "page_y_over_dist": (3, 'w:vertAnchor="page" w:horzAnchor="margin" w:tblpY="2300" w:topFromText="288"', 9360, 0),
    "no_anchor": (1, 'w:tblpX="1440" w:tblpY="2880"', 4500, 0),
    "page_y_after": (1, 'w:vertAnchor="page" w:horzAnchor="margin" w:tblpY="1900"', 9360, 480),
    "page_y_narrow": (1, 'w:vertAnchor="page" w:horzAnchor="margin" w:tblpY="2880" w:leftFromText="180" w:rightFromText="180"', 4500, 0),
    "page_y_x": (1, 'w:vertAnchor="page" w:horzAnchor="margin" w:tblpX="1440" w:tblpY="2880"', 4500, 0),
}


def para(text, extra=""):
    return f'<w:p><w:pPr>{extra}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>'


def document(case):
    before, tblp, width, after = CASES[case]
    border = "".join(f'<w:{s} w:val="single" w:sz="4" w:space="0" w:color="000000"/>' for s in ("top", "left", "bottom", "right", "insideH", "insideV"))
    rows = "".join(f'<w:tr><w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/></w:tcPr>{para(f"r{r}")}</w:tc></w:tr>' for r in (1, 2, 3))
    tblpr = f"<w:tblpPr {tblp}/>" if tblp else ""
    tbl = (f'<w:tbl><w:tblPr>{tblpr}<w:tblW w:w="{width}" w:type="dxa"/><w:tblLayout w:type="fixed"/>'
           f'<w:tblBorders>{border}</w:tblBorders><w:tblCellMar><w:top w:w="0" w:type="dxa"/>'
           '<w:left w:w="100" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr>'
           f'<w:tblGrid><w:gridCol w:w="{width}"/></w:tblGrid>' + rows + "</w:tbl>")
    a = "".join(para(f"A{i}", f'<w:spacing w:after="{after}"/>' if after else "") for i in range(1, before + 1))
    b = "".join(para(f"B{i}") for i in range(1, 13))
    body = (a + tbl + b +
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


def export_pdfs(directory):
    """Word's lines of every DOCX of `directory` (the product's saved edits, record 422) into `directory`/result.json. A file Word
    opens only by repairing it fails `Documents.Open` (`OpenAndRepair` off) and is recorded as "FAILED"."""
    import threading
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from corpus_roundtrip import Word, retry
    out = {}
    for name in sorted(n for n in os.listdir(directory) if n.endswith(".docx")):
        path = os.path.abspath(os.path.join(directory, name))
        pdf = path[:-5] + ".pdf"
        word = Word()
        timer = threading.Timer(90, word.kill)
        timer.start()
        doc = None
        try:
            doc = retry(lambda: word.app.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False, OpenAndRepair=False))
            retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
            out[name[:-5]] = read_pdf(pdf)
        except Exception as error:  # pywintypes.com_error
            out[name[:-5]] = "FAILED " + str(error)
        finally:
            timer.cancel()
            if doc is not None:
                try:
                    doc.Close(False)
                except Exception:
                    pass
            word.quit()
        print(name, out[name[:-5]] if isinstance(out[name[:-5]], str) else summary(out[name[:-5]]), flush=True)
    with open(os.path.join(directory, "result.json"), "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False)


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
    text = " ".join(f"{l[3]}@{l[0]}:{l[1]}" + (f",x{l[2]}" if l[2] > 73 else "") for l in lines if l[0] != "line")
    borders = " ".join(f"-{l[2]}[{l[3]}-{l[4]}]" for l in lines if l[0] == "line")
    return text + " | " + borders


def show(directory, only=None):
    out = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for case, lines in out.items():
        if not only or case in only:
            print(case, summary(lines))


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "pdf":
        export_pdfs(sys.argv[2])
    elif sys.argv[1] == "show":
        show(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "build":
        os.makedirs(sys.argv[2], exist_ok=True)
        for case in CASES:
            write(os.path.join(sys.argv[2], case + ".docx"), case)
