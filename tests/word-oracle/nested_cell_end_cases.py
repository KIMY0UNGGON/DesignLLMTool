"""Word oracle: the empty paragraph that ends a table cell right after a nested table (record 379).

A cell must end with a paragraph, so a cell whose content ends with a nested table has an empty paragraph after it (the
product's writer writes `<w:p><w:pPr>..single, 0 after..</w:pPr></w:p>`, Word writes `<w:p/>`). Word 16 drew the outer row of
the product's 14_nested_table to the nested table's bottom (plus its border), while the product gives that paragraph one line
(Calibri 12: 14.65 pt). tika__testWORD_2006ml has the same `<w:p/>` (+13.4 pt, Calibri 11). These synthetic cases change one
thing at a time and read the table rules and text lines from Word's PDF and each paragraph's position from Word (COM).

Base: Letter, 1 in margins, Calibri 11, single lines with no spacing (docDefaults), compatibility mode 15. B01, then an outer
table (2000 + 5000 twips, single 0.5 pt borders, default cell margins) whose row 1 is "A1" | "host" + a nested 2 x 2 table
(2000 + 2000 twips, borders) + the tail paragraphs, and row 2 "A2" | "B2"; then B02, B03.

Hypotheses (written before measuring):
  N1  in mode 15 the empty paragraph that ends a cell right after a nested table takes no height: the row ends at the nested
      table's bottom border (plus the cell's bottom margin, 0).
  N2  a paragraph with a character there takes its line as any paragraph.
  N3  modes 14 and 12 give the empty paragraph its line (the rule is new in Word 2013).
  N4  its space before and after, an exact line and a large mark do not count either (the whole paragraph has no height).
  N5  an empty paragraph after a nested table that is not the cell's last paragraph takes its line; so does every paragraph after.
  N6  a body table's following empty paragraph (the document's last) takes its line: with no room left it makes a page.
  N7  in a header the rule is the same as in the body.

Usage (Windows, Word installed; python -I):
  nested_cell_end_cases.py run DIR [CASE...]
  nested_cell_end_cases.py show DIR
"""
import json
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
PG = ('<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" '
      'w:footer="720" w:gutter="0"/><w:cols w:space="720"/>')
EMPTY = "<w:p/>"


def run(t):
    return f'<w:r><w:t xml:space="preserve">{t}</w:t></w:r>'


def para(t, ppr=""):
    return f"<w:p>{'<w:pPr>' + ppr + '</w:pPr>' if ppr else ''}{run(t) if t else ''}</w:p>"


def borders(tag="tblBorders"):
    side = lambda n: f'<w:{n} w:val="single" w:sz="4" w:space="0" w:color="000000"/>'
    return f"<w:{tag}>" + "".join(side(n) for n in ("top", "left", "bottom", "right", "insideH", "insideV")) + f"</w:{tag}>"


def table(widths, rows, style=False):
    tblpr = (f'<w:tblPr>{"<w:tblStyle w:val=\"TableGrid\"/>" if style else ""}<w:tblW w:w="{sum(widths)}" w:type="dxa"/>'
             f'{"" if style else borders()}<w:tblLayout w:type="fixed"/><w:tblLook w:val="04A0"/></w:tblPr>')
    grid = "<w:tblGrid>" + "".join(f'<w:gridCol w:w="{w}"/>' for w in widths) + "</w:tblGrid>"
    body = ""
    for row in rows:
        trpr, cells = (row[0], row[1]) if isinstance(row, tuple) else ("", row)
        body += f"<w:tr>{trpr}" + "".join(f'<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr>{c}</w:tc>' for w, c in zip(widths, cells)) + "</w:tr>"
    return f"<w:tbl>{tblpr}{grid}{body}</w:tbl>"


# case: dict(tail=[...], compat=15, defaults="single"|"2013", style=False, host=True, nested=True, body=None, header=False)
CASES = {
    "base": {},
    "char": {"tail": [para("x")]},
    "c14": {"compat": 14},
    "c12": {"compat": 12},
    "after12": {"tail": [para("", '<w:spacing w:after="240"/>')]},
    "before12": {"tail": [para("", '<w:spacing w:before="240"/>')]},
    "exact20": {"tail": [para("", '<w:spacing w:line="400" w:lineRule="exact"/>')]},
    "mark20": {"tail": [para("", '<w:rPr><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr>')]},
    "product": {"tail": [para("", '<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="0" w:right="0"/><w:jc w:val="left"/>')]},
    "normal2013": {"defaults": "2013"},
    "grid2013": {"defaults": "2013", "style": True},
    "first": {"host": False},
    "notlast_text": {"tail": [para("after nested"), para("more text")]},
    "notlast_empty": {"tail": [EMPTY, para("more text")]},
    "two_empty": {"tail": [EMPTY, EMPTY]},
    "ctrl_no_nested": {"nested": False},
    "body_mid": {"body": "mid"},
    "body_fit": {"body": 12000},
    "body_over": {"body": 12600},
    "header": {"header": True},
    "bookmark": {"tail": ['<w:p><w:bookmarkStart w:id="0" w:name="_GoBack"/><w:bookmarkEnd w:id="0"/></w:p>']},
    "space": {"tail": [para(" ")]},
    "cell_margin": {"margin": True},
}


def outer(case):
    style = case.get("style", False)
    nested = table([2000, 2000], [[para("n00"), para("n01")], [para("n10"), para("n11")]], style) if case.get("nested", True) else ""
    tail = case.get("tail", [EMPTY])
    host = para("host") if case.get("host", True) else ""
    t = table([2000, 5000], [[para("A1"), host + nested + "".join(tail)], [para("A2"), para("B2")]], style)
    if case.get("margin"):  # a 7.2 pt bottom margin for every outer cell (the nested table's tblPr comes after the outer one's)
        t = t.replace('<w:tblLayout w:type="fixed"/>', '<w:tblLayout w:type="fixed"/><w:tblCellMar><w:bottom w:w="144" w:type="dxa"/></w:tblCellMar>', 1)
    return t


def write(path, cid):
    case = CASES[cid]
    body = case.get("body")
    header = case.get("header", False)
    if body == "mid":
        content = para("B01") + table([7000], [[para("T1")]]) + EMPTY + para("B03")
    elif isinstance(body, int):
        row = (f'<w:trPr><w:trHeight w:val="{body}" w:hRule="exact"/></w:trPr>', [para("T1")])
        content = para("B01") + table([7000], [row])
    elif header:
        content = para("B01") + para("B02")
    else:
        content = para("B01") + outer(case) + para("B02") + para("B03")
    tail = EMPTY if isinstance(body, int) else ""
    hdr_ref = '<w:headerReference w:type="default" r:id="rIdH"/>' if header else ""
    document = HEAD + f'<w:document {NS}><w:body>{content}{tail}<w:sectPr>{hdr_ref}{PG}</w:sectPr></w:body></w:document>'
    if case.get("defaults") == "2013":
        ppr_default = '<w:spacing w:after="160" w:line="259" w:lineRule="auto"/>'
    else:
        ppr_default = '<w:spacing w:after="0" w:line="240" w:lineRule="auto"/>'
    grid_style = ('<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:pPr><w:spacing w:after="0" w:line="240" '
                  f'w:lineRule="auto"/></w:pPr><w:tblPr>{borders()}<w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" '
                  'w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>')
    styles = (HEAD + f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" '
              'w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault>'
              f'<w:pPrDefault><w:pPr>{ppr_default}</w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
              '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" '
              'w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/>'
              f'<w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>{grid_style}</w:styles>')
    compat = case.get("compat", 15)
    settings = HEAD + (f'<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
                       f'w:val="{compat}"/></w:compat></w:settings>')
    ct = "application/vnd.openxmlformats-officedocument.wordprocessingml"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    rels = lambda b: HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{b}</Relationships>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        f'<Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/>'
        f'<Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/>'
        + (f'<Override PartName="/word/header1.xml" ContentType="{ct}.header+xml"/>' if header else "") + '</Types>',
        "_rels/.rels": rels(f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/>'),
        "word/_rels/document.xml.rels": rels(
            f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/>'
            f'<Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/>'
            + (f'<Relationship Id="rIdH" Type="{rel}/header" Target="header1.xml"/>' if header else "")),
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    if header:
        parts["word/header1.xml"] = HEAD + f'<w:hdr {NS}>{para("H01")}{outer(case)}{para("H02")}</w:hdr>'
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


def read_pdf(pdf):
    import pymupdf
    doc = pymupdf.open(pdf)
    rules, lines = [], []
    for number, page in enumerate(doc, 1):
        ys = {}
        for d in page.get_drawings():
            for it in d["items"]:
                if it[0] == "l" and abs(it[1].y - it[2].y) < 0.1:
                    ys.setdefault(round(it[1].y, 2), []).append((min(it[1].x, it[2].x), max(it[1].x, it[2].x)))
                elif it[0] == "re" and it[1].height < 1.5:
                    ys.setdefault(round(it[1].y0, 2), []).append((it[1].x0, it[1].x1))
        for y, spans in sorted(ys.items()):
            rules.append([number, y, round(min(a for a, _ in spans), 1), round(max(b for _, b in spans), 1)])
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                spans = [s for s in line["spans"] if s["text"].strip()]
                if spans:
                    lines.append([number, round(line["bbox"][0], 2), round(spans[0]["origin"][1], 2), "".join(s["text"] for s in line["spans"])[:20]])
    return {"pages": doc.page_count, "rules": rules, "lines": sorted(lines, key=lambda r: (r[0], r[2], r[1]))}


def paragraphs(retry, story):
    out = []
    for k in range(1, retry(lambda: story.Paragraphs.Count) + 1):
        r = retry(lambda: story.Paragraphs(k).Range)
        out.append([retry(lambda: r.Information(3)), round(retry(lambda: r.Information(6)), 2), retry(lambda: r.Text)[:12].replace("\r", "|").replace("\x07", "#")])
    return out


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
            path = os.path.abspath(os.path.join(directory, f"nc_{cid}.docx"))
            write(path, cid)
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                doc = retry(lambda: word.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False))
                try:
                    retry(lambda: doc.Repaginate())
                    paras = paragraphs(retry, doc)
                    hdr = paragraphs(retry, doc.Sections(1).Headers(1).Range) if CASES[cid].get("header") else []
                    retry(lambda: doc.ExportAsFixedFormat(OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False))
                finally:
                    retry(lambda: doc.Close(SaveChanges=0))
            finally:
                word.Quit(0)
            result = read_pdf(path[:-5] + ".pdf")
            result["paragraphs"] = paras
            result["header_paragraphs"] = hdr
            results[cid] = result
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=0)
    finally:
        pythoncom.CoUninitialize()


def show(directory):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for cid, r in results.items():
        rules = " ".join(f"{y:.2f}" for p, y, a, b in r["rules"] if p == 1)
        lines = " ".join(f"{t[:5]}@{y:.2f}" for p, x, y, t in r["lines"] if p == 1)
        paras = " ".join(f"{t or '-'}@{p}:{y}" for p, y, t in r["paragraphs"])
        hp = " ".join(f"{t or '-'}@{y}" for p, y, t in r["header_paragraphs"])
        print(f"{cid}: pages {r['pages']} | rules {rules} | lines {lines} | paras {paras}" + (f" | hdr {hp}" if hp else ""))


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
