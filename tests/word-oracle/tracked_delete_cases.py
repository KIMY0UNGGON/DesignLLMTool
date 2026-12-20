"""Word oracle: tracked deletions in Word's PDF without markup (record 380).

Word's PDF of a document with tracked changes (`ExportAsFixedFormat`, `Item` = 0, as the corpus PDFs are made) shows the
document as if every change were accepted: deleted runs and moved-from runs are gone, and so are the lines they leave. The product
drops deleted runs from the text but lays out their paragraphs, so a paragraph whose text and mark were deleted (or moved away)
is an empty line. tika__testWORD_2006ml: a moved paragraph (+22.5 pt), deleted paragraphs and a table whose rows are all deleted.
These synthetic cases change one thing at a time and read the text lines from Word's PDF without and with markup (`Item` = 7).

Base: Letter, 1 in margins, Calibri 11, single lines with no spacing (docDefaults), compatibility mode 15. B01, the case's
blocks, B05, B06.

Hypotheses (written before measuring):
  D1  a paragraph whose runs and mark are deleted takes no room (no line, no spacing).
  D2  a paragraph whose mark alone is deleted joins the next paragraph: one paragraph of both texts, with the next paragraph's
      properties (alignment, spacing), as accepting the change does (record 347).
  D3  an empty paragraph with a deleted mark takes no room.
  D4  a moved-from paragraph (`w:moveFrom` runs and mark) is as a deleted one (D1); the moved-to text stands where it is.
  D5  a deleted mark before a table: the paragraph (text deleted too) takes no room; the table follows the paragraph before it.
  D6  a table row whose `w:trPr` has `w:del` takes no room; a table whose rows are all deleted takes no room.
  D7  a paragraph whose runs are deleted and whose mark is not keeps an empty line (its mark's line).
  D8  with markup (`Item` = 7) every deleted run, mark and row keeps its room.

Usage (Windows, Word installed; python -I):
  tracked_delete_cases.py run DIR [CASE...]
  tracked_delete_cases.py show DIR
"""
import json
import os
import sys
import zipfile

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
PG = ('<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" '
      'w:footer="720" w:gutter="0"/><w:cols w:space="720"/>')
AUTH = 'w:author="A" w:date="2016-11-23T06:48:00Z"'
ID = [100]


def nid():
    ID[0] += 1
    return ID[0]


def mark(kind):  # the paragraph mark's revision, in w:pPr/w:rPr
    return f'<w:rPr><w:{kind} w:id="{nid()}" {AUTH}/></w:rPr>' if kind else ""


def runs(text, kind=None):
    if not text:
        return ""
    if kind == "del":
        return f'<w:del w:id="{nid()}" {AUTH}><w:r><w:delText xml:space="preserve">{text}</w:delText></w:r></w:del>'
    if kind in ("moveFrom", "moveTo"):
        return f'<w:{kind} w:id="{nid()}" {AUTH}><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:{kind}>'
    if kind == "ins":
        return f'<w:ins w:id="{nid()}" {AUTH}><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:ins>'
    return f'<w:r><w:t xml:space="preserve">{text}</w:t></w:r>'


def para(text="", kind=None, mark_kind=None, ppr=""):
    inner = ppr + mark(mark_kind)
    return f"<w:p>{'<w:pPr>' + inner + '</w:pPr>' if inner else ''}{runs(text, kind)}</w:p>"


def table(rows, deleted=()):
    side = lambda n: f'<w:{n} w:val="single" w:sz="4" w:space="0" w:color="000000"/>'
    tblpr = ('<w:tblPr><w:tblW w:w="6000" w:type="dxa"/><w:tblBorders>' + "".join(side(n) for n in ("top", "left", "bottom", "right", "insideH", "insideV"))
             + '</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblLook w:val="04A0"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>')
    body = ""
    for k, row in enumerate(rows):
        gone = k in deleted
        trpr = f'<w:trPr><w:del w:id="{nid()}" {AUTH}/></w:trPr>' if gone else ""
        cells = "".join(f'<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{para(t, "del" if gone else None, "del" if gone else None)}</w:tc>' for t in row)
        body += f"<w:tr>{trpr}{cells}</w:tr>"
    return f"<w:tbl>{tblpr}{body}</w:tbl>"


def move_pair():
    """A moved paragraph: moved to after B01 (moveTo), from after B02 (moveFrom), with the range marks Word writes."""
    to = (f'<w:p><w:pPr>{mark("moveTo")}</w:pPr><w:moveToRangeStart w:id="1" {AUTH} w:name="move1"/>{runs("M moved paragraph", "moveTo")}'
          '<w:moveToRangeEnd w:id="1"/></w:p>')
    fr = (f'<w:p><w:pPr>{mark("moveFrom")}</w:pPr><w:moveFromRangeStart w:id="2" {AUTH} w:name="move1"/>{runs("M moved paragraph", "moveFrom")}'
          '<w:moveFromRangeEnd w:id="2"/></w:p>')
    return to, fr


CENTER_SPACED = '<w:spacing w:before="240" w:after="480"/><w:jc w:val="center"/>'
CASES = {
    "base": lambda: para("B02") + para("B03") + para("B04"),
    "para_del": lambda: para("B02") + para("X deleted text", "del", "del") + para("B03") + para("B04"),
    "mark_del": lambda: para("B02") + para("J1 first part", None, "del") + para("J2 second part") + para("B04"),
    "mark_del_props": lambda: para("B02") + para("J1 first part", None, "del", CENTER_SPACED) + para("J2 second part") + para("B04"),
    "mark_del_props_next": lambda: para("B02") + para("J1 first part", None, "del") + para("J2 second part", ppr=CENTER_SPACED) + para("B04"),
    "empty_del": lambda: para("B02") + para("", None, "del") + para("B03") + para("B04"),
    "text_del_only": lambda: para("B02") + para("X deleted text", "del") + para("B03") + para("B04"),
    "move": lambda: (lambda to, fr: para("B02") + to + para("B03") + fr + para("B04"))(*move_pair()),
    "del_before_table": lambda: para("B02") + para("X deleted text", "del", "del") + table([["T1", "T2"]]) + para("B04"),
    "rows_del_all": lambda: para("B02") + table([["R1a", "R1b"], ["R2a", "R2b"]], deleted=(0, 1)) + para("", None, "del") + para("B04"),
    "row_del_mid": lambda: para("B02") + table([["R1a", "R1b"], ["R2a", "R2b"], ["R3a", "R3b"]], deleted=(1,)) + para("B04"),
    "cell_mark_del": lambda: para("B02") + table([["C1", "C2"]]).replace("<w:p><w:r><w:t xml:space=\"preserve\">C1</w:t></w:r></w:p>",
                                                                       para("C1 first", None, "del") + para("C1 second")) + para("B04"),
    "two_marks_del": lambda: para("B02") + para("K1", None, "del") + para("K2", None, "del") + para("K3") + para("B04"),
    "normal2013_para_del": lambda: para("B02") + para("X deleted text", "del", "del") + para("B03") + para("B04"),
}
NORMAL2013 = {"normal2013_para_del"}


def write(path, cid):
    ID[0] = 100
    content = para("B01") + CASES[cid]() + para("B05") + para("B06")
    document = HEAD + f'<w:document {NS}><w:body>{content}<w:sectPr>{PG}</w:sectPr></w:body></w:document>'
    spacing = ('<w:spacing w:after="160" w:line="259" w:lineRule="auto"/>' if cid in NORMAL2013
               else '<w:spacing w:after="0" w:line="240" w:lineRule="auto"/>')
    styles = (HEAD + f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" '
              'w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault>'
              f'<w:pPrDefault><w:pPr>{spacing}</w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
              '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" '
              'w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/>'
              '<w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style></w:styles>')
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
                    lines.append([number, round(line["bbox"][0], 2), round(spans[0]["origin"][1], 2), "".join(s["text"] for s in line["spans"])[:30]])
    return {"pages": doc.page_count, "rules": rules, "lines": sorted(lines, key=lambda r: (r[0], r[2], r[1]))}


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
            path = os.path.abspath(os.path.join(directory, f"td_{cid}.docx"))
            write(path, cid)
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            result = {}
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                doc = retry(lambda: word.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False))
                try:
                    retry(lambda: doc.Repaginate())
                    result["revisions"] = retry(lambda: doc.Revisions.Count)
                    for item, tag in ((0, "plain"), (7, "markup")):
                        pdf = path[:-5] + f"_{tag}.pdf"
                        retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, Item=item))
                        result[tag] = read_pdf(pdf)
                finally:
                    retry(lambda: doc.Close(SaveChanges=0))
            finally:
                word.Quit(0)
            results[cid] = result
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=0)
    finally:
        pythoncom.CoUninitialize()


def show(directory, tag="plain"):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for cid, r in results.items():
        v = r[tag]
        rules = " ".join(f"{y:.2f}" for p, y, a, b in v["rules"] if p == 1)
        lines = " ".join(f"{t[:14]}@{x:.1f},{y:.2f}" for p, x, y, t in v["lines"] if p == 1)
        print(f"{cid}: rev {r['revisions']} | {lines}" + (f" | rules {rules}" if rules else ""))


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2], sys.argv[3] if len(sys.argv) > 3 else "plain")
