# -*- coding: utf-8 -*-
"""Word 16 lists that a paragraph takes from its paragraph style's `w:numPr` (ECMA-376 Part 1 §17.3.1.19, §17.9.22; bug record
371). Hypotheses are fixed here before measuring; `run` builds the cases, exports them with Word (a new Word per case) and prints
hypothesis | hits/N.

    python -I tests/word-oracle/style_list_cases.py run DIR [CASE...]   build, export with Word (DIR/*.pdf), score
    python -I tests/word-oracle/style_list_cases.py score DIR           score the PDFs already in DIR

Found in the corpus line comparison (docs/office/word-corpus-roundtrip.md, round 10): `pandoc__enumerated_headings`,
`lo_import__tdf154319-ToC_with_s_and_d`, `pythondocx__num-having-numbering-part` and `pandoc__german_styled_lists` number their
paragraphs only through the paragraph style (`Heading1` … with `w:numPr`); Word draws "1", "1.1", "1." and the product draws none.

A4, margins 1440 twips, 12 pt Times New Roman, single spacing. List 1: level 0 `%1.` decimal at left 720 hanging 360, level 1
`%2)` lowerLetter at left 1440 hanging 360. Three paragraphs "Alpha", "Beta", "Gamma" in the form of the case (one variable each):
  direct      the paragraphs' own `w:numPr` (numId 1, ilvl 0), style Normal (control)
  style       style `ListA` has `w:numPr` numId 1 without `w:ilvl`; the paragraphs have `w:pStyle ListA`
  style_off   as `style`, each paragraph also has `<w:numPr><w:numId w:val="0"/></w:numPr>`
  style_ilvl  as `style`, each paragraph also has `<w:numPr><w:ilvl w:val="1"/></w:numPr>`
  based       style `ListB` based on `ListA`, without a `w:numPr` of its own; the paragraphs have `w:pStyle ListB`
  style_zero  style `ListZ` based on `ListA` with `w:numId` 0 (`pandoc3__0_level_headers` `Heading0`, added after round 1)
  style_lvl   style `ListL` based on `ListA` with only `w:ilvl` 1 (that file's `Heading7`, added after round 1)
Measured: each paragraph's line in the PDF, its first word (the marker) and the x of the word "Alpha"/"Beta"/"Gamma".

Hypotheses:
  H0  (product) only a paragraph's own `w:numPr` makes it a list paragraph
  H1  a paragraph style's `w:numPr` makes its paragraphs list paragraphs, at level 0 without `w:ilvl` (`style`, `based`: 1. 2. 3.)
  H2  a paragraph's `w:numId` 0 takes the style's list away (`style_off`: no marker)
  H3  a paragraph's `w:ilvl` alone sets the level of the style's list (`style_ilvl`: a) b) c))
  H4  a style's `w:numId` 0 takes away the list of the style it is based on (`style_zero`: no marker)
  H5  a style's `w:ilvl` alone sets the level of the list of the style it is based on (`style_lvl`: a) b) c))
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
SECT = '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>'
WORDS = ("Alpha", "Beta", "Gamma")

CASES = {
    "direct": ("", '<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>'),
    "style": ("ListA", ""),
    "style_off": ("ListA", '<w:numPr><w:numId w:val="0"/></w:numPr>'),
    "style_ilvl": ("ListA", '<w:numPr><w:ilvl w:val="1"/></w:numPr>'),
    "based": ("ListB", ""),
    "style_zero": ("ListZ", ""),
    "style_lvl": ("ListL", ""),
}
# The markers and the x of the paragraph's word (pt) each hypothesis predicts, per case.
LEVEL0 = (["1.", "2.", "3."], 108.0)
LEVEL1 = (["a)", "b)", "c)"], 144.0)
NONE = ([None, None, None], 72.0)
PREDICT = {
    "H0": {"direct": LEVEL0, "style": NONE, "style_off": NONE, "style_ilvl": NONE, "based": NONE, "style_zero": NONE, "style_lvl": NONE},
    "H1": {"style": LEVEL0, "based": LEVEL0},
    "H2": {"style_off": NONE},
    "H3": {"style_ilvl": LEVEL1},
    "H4": {"style_zero": NONE},
    "H5": {"style_lvl": LEVEL1},
}

NUMBERING = (HEAD + f'<w:numbering {W_NS}><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/>'
             '<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/>'
             '<w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>'
             '<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/><w:lvlJc w:val="left"/>'
             '<w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum>'
             '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>')


def styles_xml():
    return (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" '
            'w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US"/></w:rPr>'
            '</w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
            '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
            '<w:style w:type="paragraph" w:styleId="ListA"><w:name w:val="List A"/><w:basedOn w:val="Normal"/>'
            '<w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style>'
            '<w:style w:type="paragraph" w:styleId="ListB"><w:name w:val="List B"/><w:basedOn w:val="ListA"/></w:style>'
            '<w:style w:type="paragraph" w:styleId="ListZ"><w:name w:val="List Z"/><w:basedOn w:val="ListA"/>'
            '<w:pPr><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr></w:style>'
            '<w:style w:type="paragraph" w:styleId="ListL"><w:name w:val="List L"/><w:basedOn w:val="ListA"/>'
            '<w:pPr><w:numPr><w:ilvl w:val="1"/></w:numPr></w:pPr></w:style>'
            '</w:styles>')


def body(case):
    style, num = CASES[case]
    pstyle = f'<w:pStyle w:val="{style}"/>' if style else ""
    return "".join(f'<w:p><w:pPr>{pstyle}{num}</w:pPr><w:r><w:t>{w}</w:t></w:r></w:p>' for w in WORDS) + SECT


def write(path, case):
    document = HEAD + f"<w:document {W_NS}><w:body>{body(case)}</w:body></w:document>"
    settings = HEAD + f'<w:settings {W_NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
        '<Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>'
        "</Types>",
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
        '<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>'
        "</Relationships>",
        "word/document.xml": document,
        "word/styles.xml": styles_xml(),
        "word/settings.xml": settings,
        "word/numbering.xml": NUMBERING,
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
        for case in CASES:
            if only and case not in only:
                continue
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                path = os.path.abspath(os.path.join(directory, f"sl_{case}.docx"))
                write(path, case)
                doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
                try:
                    JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
                finally:
                    JB.retry(doc.Close, SaveChanges=0)
            finally:
                word.Quit(0)
    finally:
        pythoncom.CoUninitialize()


def measure(pdf):
    """[(marker or None, x of the paragraph's word)] for "Alpha", "Beta", "Gamma"."""
    import pymupdf
    with pymupdf.open(pdf) as d:
        words = d[0].get_text("words")
    out = []
    for name in WORDS:
        w = next(w for w in words if w[4] == name)
        before = [v for v in words if abs(v[3] - w[3]) < 1 and v[0] < w[0]]
        out.append((before[0][4] if before else None, round(w[0], 2)))
    return out


def score(directory, only=None):
    hits = {h: [0, 0] for h in PREDICT}
    for case in CASES:
        if only and case not in only:
            continue
        pdf = os.path.join(directory, f"sl_{case}.pdf")
        if not os.path.exists(pdf):
            continue
        got = measure(pdf)
        print(f"{case:10} {got}")
        for h, cases in PREDICT.items():
            if case in cases:
                markers, x = cases[case]
                ok = [m for m, _ in got] == markers and all(abs(gx - x) <= 0.5 for _, gx in got)
                hits[h][0] += ok
                hits[h][1] += 1
    for h, (k, n) in hits.items():
        print(f"{h} | {k}/{n}")


if __name__ == "__main__":
    if len(sys.argv) < 3 or sys.argv[1] not in ("run", "score"):
        print(__doc__)
        sys.exit(2)
    only = sys.argv[3:] or None
    if sys.argv[1] == "run":
        export(sys.argv[2], only)
    score(sys.argv[2], only)
