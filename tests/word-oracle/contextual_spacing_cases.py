"""Word oracle: `w:contextualSpacing` (record 390).

`w:contextualSpacing` ("Don't add space between paragraphs of the same style", ISO/IEC 29500 §17.3.1.9): the space before or after a
paragraph (`w:spacing`) is not applied when the paragraph before or after it is of the same paragraph style. The product reads it
nowhere: oxmlsdk__Strict01's List Paragraph items are 22.5 pt apart where Word puts them 14.5 pt apart (Normal 2013, 8 pt after).
These synthetic cases change one thing at a time and read the text baselines of Word's PDF.

Base: Letter, 1 in margins, Calibri 11, single lines with no spacing (docDefaults; `n13`: Word 2013 defaults, 8 pt after and
1.08 lines), compatibility mode 15. Styles S, T and U: based on Normal, 12 pt before and 24 pt after; S and T with
`w:contextualSpacing`, U without. B01, the case's blocks, B09.

Hypotheses (written before measuring):
  C1  two paragraphs of a style with contextualSpacing: neither the first one's after nor the second one's before is applied (no
      space between them); the space toward paragraphs of another style stays.
  C2  of two styles (S, T) both with it, all spacing applies (as without it).
  C3  each paragraph drops only its own spacing: when the second turns it off (`w:val="0"`), its before stays and the first one's
      after goes; and the other way round.
  C4  between paragraphs of another style the space is the larger of the after and the next before (Word collapses them), with
      or without contextualSpacing.
  C5  a table between two S paragraphs: their spacing toward the table stays (the table is not a paragraph of the same style).
  C6  in a table cell the rule is the same as in the body.
  C7  spacing in lines (`w:beforeLines`, `w:afterLines`) is dropped the same way.
  C8  Word 2013 list: List Paragraph items are a line apart; the 8 pt after the last item before a Normal paragraph stays.
  C9  an empty S paragraph between S paragraphs takes only its line.
  C10 a direct `w:contextualSpacing` on Normal paragraphs drops the spacing between them as a style's does.
  C11 a style based on S (another style id) is another style: the spacing stays.
  C12 at a page break (`w:pageBreakBefore` on the second S paragraph) the second one's before at the page top is as without it.
Second round, after C3 failed (`second_off`: the first paragraph's flag dropped the second one's larger-or-smaller before too):
  C3' the space between two paragraphs of one style is the larger of the first one's after and the second one's before, and it is
      dropped when the paragraph whose spacing it is (the first's after when it is at least the before, else the second's before)
      has contextualSpacing.
Third round, after C3' failed (`off_small_on_large` 6, `on_small_off_large` 12):
  C3'' the first paragraph lays its after below it and the second the part of its before above the first one's after; with
       contextualSpacing toward a paragraph of its style, the first lays no after and the second no before: the space is
       (c1 ? 0 : after1) + (c2 ? 0 : max(0, before2 - after1)). Predicted: `r3_on_9_off_30` 21, `r3_on_30_off_9` 0, `r3_three` 6
       then 12, `r3_cell` 12.

Usage (Windows, Word installed; python -I):
  contextual_spacing_cases.py run DIR [CASE...]
  contextual_spacing_cases.py show DIR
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
CS = "<w:contextualSpacing/>"
CS_OFF = '<w:contextualSpacing w:val="0"/>'
SP = '<w:spacing w:before="240" w:after="480"/>'


def p(text, style=None, ppr=""):
    pstyle = f'<w:pStyle w:val="{style}"/>' if style else ""
    inner = pstyle + ppr
    ppr = f"<w:pPr>{inner}</w:pPr>" if inner else ""
    run = f'<w:r><w:t xml:space="preserve">{text}</w:t></w:r>' if text else ""
    return f"<w:p>{ppr}{run}</w:p>"


def li(text, level=0):
    return p(text, "ListParagraph", f'<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="1"/></w:numPr>')


def table(*cell_blocks):
    borders = "".join(f'<w:{s} w:val="single" w:sz="4" w:space="0" w:color="000000"/>' for s in ("top", "left", "bottom", "right", "insideH", "insideV"))
    cells = "".join(f'<w:tc><w:tcPr><w:tcW w:w="4500" w:type="dxa"/></w:tcPr>{"".join(blocks)}</w:tc>' for blocks in cell_blocks)
    grid = "".join('<w:gridCol w:w="4500"/>' for _ in cell_blocks)
    return (f'<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/><w:tblBorders>{borders}</w:tblBorders><w:tblLayout w:type="fixed"/></w:tblPr>'
            f'<w:tblGrid>{grid}</w:tblGrid><w:tr>{cells}</w:tr></w:tbl>')


CASES = {
    "none": ([p("U1", "U"), p("U2", "U")], False),
    "same": ([p("S1", "S"), p("S2", "S"), p("S3", "S")], False),
    "diff": ([p("S1", "S"), p("T1", "T"), p("S2", "S")], False),
    "second_off": ([p("S1", "S"), p("S2", "S", CS_OFF)], False),
    "first_off": ([p("S1", "S", CS_OFF), p("S2", "S")], False),
    "unequal": ([p("S1", "S", '<w:spacing w:before="0" w:after="120"/>'), p("S2", "S", '<w:spacing w:before="360" w:after="0"/>'), p("U1", "U", '<w:spacing w:before="120" w:after="0"/>')], False),
    "unequal_off": ([p("U1", "U", '<w:spacing w:before="0" w:after="120"/>'), p("U2", "U", '<w:spacing w:before="360" w:after="0"/>')], False),
    "table_between": ([p("S1", "S"), table([p("C1")]), p("S2", "S")], False),
    "cell": ([table([p("S1", "S"), p("S2", "S"), p("S3", "S")], [p("C2")])], False),
    "cell_none": ([table([p("U1", "U"), p("U2", "U")], [p("C2")])], False),
    "lines": ([p("L1", "SL"), p("L2", "SL"), p("U1", "U")], False),
    "n13_list": ([p("N1"), li("I1"), li("I2"), li("I3", 1), li("I4"), p("N2"), p("N3")], True),
    "n13_list_none": ([p("N1"), p("I1", None, '<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:ind w:left="720"/>'), p("N2")], True),
    "empty_same": ([p("S1", "S"), p("", "S"), p("S2", "S")], False),
    "direct_normal": ([p("N1", None, '<w:spacing w:after="480"/>' + CS), p("N2", None, '<w:spacing w:before="240"/>' + CS), p("N3", None, '<w:spacing w:before="240"/>')], False),
    "based_on": ([p("S1", "S"), p("D1", "SD"), p("S2", "S")], False),
    "page_break": ([p("S1", "S"), p("S2", "S", "<w:pageBreakBefore/>")], False),
    "page_break_none": ([p("U1", "U"), p("U2", "U", "<w:pageBreakBefore/>")], False),
    # Second round (C3 was false): which paragraph's flag drops the space between two S paragraphs, by which side is larger.
    "off_small_on_large": ([p("S1", "S", '<w:spacing w:before="0" w:after="120"/>' + CS_OFF), p("S2", "S", '<w:spacing w:before="360" w:after="0"/>')], False),
    "on_small_off_large": ([p("S1", "S", '<w:spacing w:before="0" w:after="120"/>'), p("S2", "S", '<w:spacing w:before="360" w:after="0"/>' + CS_OFF)], False),
    "on_equal_off": ([p("S1", "S", '<w:spacing w:before="0" w:after="240"/>'), p("S2", "S", '<w:spacing w:before="240" w:after="0"/>' + CS_OFF)], False),
    "off_equal_on": ([p("S1", "S", '<w:spacing w:before="0" w:after="240"/>' + CS_OFF), p("S2", "S", '<w:spacing w:before="240" w:after="0"/>')], False),
    "off_large_on_small": ([p("S1", "S", '<w:spacing w:before="0" w:after="360"/>' + CS_OFF), p("S2", "S", '<w:spacing w:before="120" w:after="0"/>')], False),
    # Third round: C3'' predicted before measuring (gaps in pt).
    "r3_on_9_off_30": ([p("S1", "S", '<w:spacing w:before="0" w:after="180"/>'), p("S2", "S", '<w:spacing w:before="600" w:after="0"/>' + CS_OFF)], False),
    "r3_on_30_off_9": ([p("S1", "S", '<w:spacing w:before="0" w:after="600"/>'), p("S2", "S", '<w:spacing w:before="180" w:after="0"/>' + CS_OFF)], False),
    "r3_three": ([p("S1", "S", '<w:spacing w:before="0" w:after="120"/>' + CS_OFF), p("S2", "S", '<w:spacing w:before="480" w:after="120"/>'),
                  p("S3", "S", '<w:spacing w:before="360" w:after="0"/>' + CS_OFF)], False),
    "r3_cell": ([table([p("S1", "S", '<w:spacing w:before="0" w:after="120"/>'), p("S2", "S", '<w:spacing w:before="360" w:after="0"/>' + CS_OFF)], [p("C2")])], False),
}


def write(path, cid):
    blocks, n13 = CASES[cid]
    body = p("B01") + "".join(blocks) + p("B09")
    document = HEAD + f'<w:document {NS}><w:body>{body}<w:sectPr>{PG}</w:sectPr></w:body></w:document>'
    spacing = '<w:spacing w:after="160" w:line="259" w:lineRule="auto"/>' if n13 else '<w:spacing w:after="0" w:line="240" w:lineRule="auto"/>'
    style = lambda sid, ppr, based="Normal": (f'<w:style w:type="paragraph" w:styleId="{sid}"><w:name w:val="{sid}"/><w:basedOn w:val="{based}"/>'
                                               f'<w:pPr>{ppr}</w:pPr></w:style>')
    styles = HEAD + (f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" '
                     'w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>'
                     f'{spacing}</w:pPr></w:pPrDefault></w:docDefaults>'
                     '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
                     + style("S", SP + CS) + style("T", SP + CS) + style("U", SP)
                     + style("SL", '<w:spacing w:beforeLines="100" w:afterLines="200"/>' + CS)
                     + style("SD", "", "S")
                     + style("ListParagraph", '<w:ind w:left="720"/>' + CS) +
                     '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" '
                     'w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/>'
                     '<w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style></w:styles>')
    numbering = HEAD + (f'<w:numbering {NS}><w:abstractNum w:abstractNumId="0">'
                        + "".join(f'<w:lvl w:ilvl="{k}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%{k + 1}."/>'
                                  f'<w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{720 * (k + 1)}" w:hanging="360"/></w:pPr></w:lvl>' for k in range(2))
                        + '</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>')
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
        f'<Override PartName="/word/numbering.xml" ContentType="{ct}.numbering+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/></Types>',
        "_rels/.rels": rels(f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/>'),
        "word/_rels/document.xml.rels": rels(f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/>'
                                             f'<Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/>'
                                             f'<Relationship Id="rId3" Type="{rel}/numbering" Target="numbering.xml"/>'),
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/numbering.xml": numbering,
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
                    lines.append([number, round(spans[0]["origin"][0], 2), round(spans[0]["origin"][1], 2), "".join(s["text"] for s in line["spans"])[:30]])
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
            path = os.path.abspath(os.path.join(directory, f"cs_{cid}.docx"))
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
                    result = read_pdf(pdf)
                finally:
                    retry(lambda: doc.Close(SaveChanges=0))
            finally:
                word.Quit(0)
            results[cid] = result
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=0)
    finally:
        pythoncom.CoUninitialize()


def show(directory):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for cid, r in results.items():
        lines = " ".join(f"{t[:6]}@{'' if pg == 1 else f'p{pg} '}{x:.1f},{y:.2f}" for pg, x, y, t in r["lines"])
        rules = " ".join(f"{y:.2f}" for pg, y, a, b in r["rules"] if pg == 1)
        print(f"{cid}: {lines}" + (f" | rules {rules}" if rules else ""))


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
