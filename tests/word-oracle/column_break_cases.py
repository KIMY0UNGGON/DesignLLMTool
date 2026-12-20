"""Word 16: column breaks (`w:br w:type="column"`) in sections with columns (docs/office/word-layout-model.md §4.30, record 400).

Letter, 1 in margins (column x 72-540), Calibri 11 (line 13.43 pt), single spacing, no paragraph spacing, mode 15, two columns
360 twips (18 pt) apart unless a case says otherwise: column 1 x 72-297, column 2 x 315-540. Each case is laid out by a new Word
(DispatchEx, hidden) and exported to PDF; the result is the baseline and left of each line.

Hypotheses, written before measuring (col2_none in body_frame_cases.py already showed H1):
  H1 a paragraph that is only a column break: its mark is an empty line at the top of the next column, and the next paragraph
     follows below it.
  H2 text after a column break that starts a paragraph starts at the top of the next column, with no empty line before it.
  H3 a column break inside a paragraph ends its line there; the text after it starts at the top of the next column.
  H4 a column break that ends a paragraph's text sends the paragraph mark to the next column as an empty line; the next
     paragraph follows below it.
  H5 a column break in the last column starts the first column of the next page.
  H6 two column breaks in a row skip a column (three columns: the text after them starts column 3).
  H7 in a section of one column a column break inside a paragraph is a page break (record 372 covers one at a paragraph's start).
  H8 in a continuous section of two columns the next column starts at the section's top on that page, and the continuous
     section after it starts below the longer column.
  H9 the space before of a paragraph at the top of a column after a column break is kept, as after a page break (pg_before).
  H10 columns of unequal widths: the next column's left is the left margin + the first column's width + its space.
  H11 a column break in a table cell does not break the column (the cell's text goes on in its line or the next).
"""
import json
import os
import sys
import zipfile

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
PG = ('<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" '
      'w:footer="720" w:gutter="0"/>')
COL = '<w:r><w:br w:type="column"/></w:r>'
PAGE = '<w:r><w:br w:type="page"/></w:r>'


def t(text):
    return f'<w:r><w:t xml:space="preserve">{text}</w:t></w:r>'


def p(*parts, ppr=""):
    pp = f"<w:pPr>{ppr}</w:pPr>" if ppr else ""
    return f"<w:p>{pp}{''.join(parts)}</w:p>"


def cols(num=2, space=360, widths=None):
    if widths:
        inner = "".join(f'<w:col w:w="{w}" w:space="{s}"/>' for w, s in widths)
        return f'<w:cols w:num="{len(widths)}" w:equalWidth="0">{inner}</w:cols>'
    return f'<w:cols w:num="{num}" w:space="{space}"/>'


def sect(columns="", continuous=False):
    kind = '<w:type w:val="continuous"/>' if continuous else ""
    return f"<w:sectPr>{kind}{PG}{columns}</w:sectPr>"


L = p(t(" ".join(f"a{n:03}" for n in range(1, 41))))
TBL = ('<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc>'
       '<w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr>' + p(t("C1 "), COL, t("C2")) + "</w:tc></w:tr></w:tbl>")
BEFORE = '<w:spacing w:before="240"/>'

# Each case: body blocks and the final section properties.
CASES = {
    "alone": ([p(t("B01")), p(COL), L, p(t("B03"))], sect(cols())),
    "start_text": ([p(t("B01")), p(COL, t("B02 after")), p(t("B03"))], sect(cols())),
    "mid": ([p(t("B01")), p(t("B02 before "), COL, t("B02 after")), p(t("B03"))], sect(cols())),
    "end": ([p(t("B01")), p(t("B02 before"), COL), p(t("B03"))], sect(cols())),
    "last_col": ([p(t("B01")), p(COL, t("B02")), p(COL, t("B03")), p(t("B04"))], sect(cols())),
    "two": ([p(t("B01")), p(COL, COL, t("B02")), p(t("B03"))], sect(cols(3))),
    "one_col_mid": ([p(t("B01")), p(t("B02 before "), COL, t("B02 after")), p(t("B03"))], sect()),
    "continuous": ([p(t("B01")), p(t("S1 end"), ppr=sect(continuous=False)), L, p(COL, t("B03")), p(t("S2 end"), ppr=sect(cols(), continuous=True)),
                    p(t("B04"))], sect(continuous=True)),
    "col_before": ([p(t("B01")), p(COL), p(t("B03"), ppr=BEFORE), p(t("B04"))], sect(cols())),
    "pg_before": ([p(t("B01")), p(PAGE), p(t("B03"), ppr=BEFORE), p(t("B04"))], sect()),
    "widths": ([p(t("B01")), p(COL, t("B02")), p(t("B03"))], sect(cols(widths=[(2880, 720), (5760, 0)]))),
    "table": ([p(t("B01")), TBL, p(t("B03"))], sect(cols())),
}


def write(path, cid):
    blocks, final = CASES[cid]
    document = HEAD + f'<w:document {NS}><w:body>{"".join(blocks)}{final}</w:body></w:document>'
    styles = HEAD + (f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" '
                     'w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>'
                     '<w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
                     '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    settings = HEAD + (f'<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
                       'w:val="15"/></w:compat></w:settings>')
    ct = "application/vnd.openxmlformats-officedocument.wordprocessingml"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    rels = lambda b: HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{b}</Relationships>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        f'<Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/>'
        f'<Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/></Types>',
        "_rels/.rels": rels(f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/>'),
        "word/_rels/document.xml.rels": rels(f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/>'
                                             f'<Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/>'),
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


def read_pdf(pdf):
    import pymupdf
    doc = pymupdf.open(pdf)
    lines = []
    for number, page in enumerate(doc, 1):
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                spans = [s for s in line["spans"] if s["text"].strip()]
                if spans:
                    lines.append([number, round(spans[0]["origin"][0], 2), round(spans[0]["origin"][1], 2), round(spans[0]["size"], 1),
                                  "".join(s["text"] for s in line["spans"])[:24]])
    return {"pages": doc.page_count, "lines": sorted(lines, key=lambda r: (r[0], r[1] > 300, r[2], r[1]))}


def run_cases(directory, only=None):
    import pythoncom
    import time
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    out_path = os.path.join(directory, "result.json")
    results = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}

    def retry(fn, tries=60):
        for _ in range(tries):
            try:
                return fn()
            except Exception as e:  # RPC_E_CALL_REJECTED, server busy
                if "-2147418111" not in str(e) and "-2147417846" not in str(e):
                    raise
                time.sleep(0.5)
        return fn()

    pythoncom.CoInitialize()
    try:
        for cid in CASES:
            if only and cid not in only:
                continue
            path = os.path.abspath(os.path.join(directory, f"cb_{cid}.docx"))
            write(path, cid)
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                doc = retry(lambda: word.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False))
                try:
                    retry(lambda: doc.Repaginate())
                    pdf = path[:-5] + ".pdf"
                    retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
                    results[cid] = read_pdf(pdf)
                finally:
                    retry(lambda: doc.Close(SaveChanges=0))
            except Exception as e:
                results[cid] = {"error": str(e)[:300]}
            finally:
                word.Quit(0)
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=0)
    finally:
        pythoncom.CoUninitialize()


def show(directory):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for cid, r in results.items():
        if "error" in r:
            print(cid, r["error"])
            continue
        print(f"{cid}: {r['pages']} page(s)")
        for page, x, y, size, text in r["lines"][:10]:
            print(f"  p{page} {x:7.2f} {y:7.2f} {text}")


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
