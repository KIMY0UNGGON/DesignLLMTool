# -*- coding: utf-8 -*-
"""Word 16: which w:rFonts slot gives the font of ASCII text and of an empty paragraph's mark when the nearest w:rFonts
names only some slots (bug record 311).

    python -I tests/word-oracle/mark_slot_cases.py run DIR [ID_PREFIX]

Found in the corpus: kr-rheum__14 has empty paragraphs whose mark is <w:rFonts w:hAnsi="바탕" w:cs="굴림"/> under a Normal
style of 맑은 고딕 in every slot. Word draws them 26 pt apart at 1.5 lines (맑은 고딕 10 pt), the product 19.5 pt (바탕): the
product took the first named slot of the nearest w:rFonts as the run's Latin font.

Every case: B001 (TNR 12), the test paragraph (paragraph style Mal: 맑은 고딕 10 pt in every slot), AFTER (TNR 12); document
defaults TNR 12, single spacing, compatibility mode 15, A4, 1 in margins. Measured: AFTER - B001 (pt) from Word's PDF.
  e_none   empty, no mark rPr                         reference: one 맑은 고딕 10 line
  e_hansi  empty, mark rFonts hAnsi=바탕 cs=굴림       H1: = e_none (ascii slot inherited)   H1': = e_ascii
  e_ea     empty, mark rFonts eastAsia=바탕            H1: = e_none
  e_ascii  empty, mark rFonts ascii=바탕               reference: one 바탕 10 line
  t_none   run "T001 text", no rPr                     reference
  t_hansi  run rFonts hAnsi=바탕                       H2: = t_none (ASCII text takes the ascii slot)   H2': = t_ascii
  t_ascii  run rFonts ascii=바탕                       reference
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
TNR = "Times New Roman"
MAL = "맑은 고딕"
BAT = "바탕"
GUL = "굴림"


def run(text, rpr=""):
    return f'<w:r>{"<w:rPr>" + rpr + "</w:rPr>" if rpr else ""}<w:t xml:space="preserve">{text}</w:t></w:r>'


def token(text):
    """A TNR 12 pt token paragraph (the script `p6` of layout_model_cases.py with its TNR 12 mark)."""
    f = f'<w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/><w:sz w:val="24"/><w:szCs w:val="24"/>'
    return f"<w:p><w:pPr><w:rPr>{f}</w:rPr></w:pPr>{run(text, f)}</w:p>"


def test(mark="", runs="", style="Mal"):
    pstyle = f'<w:pStyle w:val="{style}"/>' if style else ""
    return f'<w:p><w:pPr>{pstyle}{"<w:rPr>" + mark + "</w:rPr>" if mark else ""}</w:pPr>{runs}</w:p>'


def cell(paragraph):
    """One 4000 twip cell without borders (Normal Table: cell top and bottom margins 0)."""
    return ('<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr>'
            f'<w:tcW w:w="4000" w:type="dxa"/></w:tcPr>{paragraph}</w:tc></w:tr></w:tbl>')


HANSI_MARK = f'<w:rFonts w:hAnsi="{BAT}" w:cs="{GUL}"/>'


CASES = {
    "e_none": test(),
    "e_hansi": test(f'<w:rFonts w:hAnsi="{BAT}" w:cs="{GUL}"/>'),
    "e_ea": test(f'<w:rFonts w:eastAsia="{BAT}"/>'),
    "e_ascii": test(f'<w:rFonts w:ascii="{BAT}"/>'),
    "t_none": test(runs=run("T001 text")),
    "t_hansi": test(runs=run("T001 text", f'<w:rFonts w:hAnsi="{BAT}"/>')),
    "t_ascii": test(runs=run("T001 text", f'<w:rFonts w:ascii="{BAT}"/>')),
    # Round 2: kr-rheum__14 page 1, a cell paragraph whose only run is " " with <w:rFonts w:hAnsi="바탕" w:cs="굴림" w:hint="eastAsia"/>
    # (mark hAnsi 바탕, cs 굴림): Word 19.5 pt at 1.5 lines (바탕), 6.4 pt less than 맑은 고딕.
    "s_plain": test(runs=run(" ")),
    "s_hansi": test(runs=run(" ", f'<w:rFonts w:hAnsi="{BAT}"/>')),
    "s_hint": test(runs=run(" ", f'<w:rFonts w:hAnsi="{BAT}" w:hint="eastAsia"/>')),
    "s_corpus": test(f'<w:rFonts w:hAnsi="{BAT}" w:cs="{GUL}"/>', run(" ", f'<w:rFonts w:hAnsi="{BAT}" w:cs="{GUL}" w:hint="eastAsia"/>')),
    "t_hint": test(runs=run("T001 text", f'<w:rFonts w:hAnsi="{BAT}" w:hint="eastAsia"/>')),
    "t_ea_hint": test(runs=run("T001 text", f'<w:rFonts w:eastAsia="{BAT}" w:hint="eastAsia"/>')),
    "e_hint": test(f'<w:rFonts w:hAnsi="{BAT}" w:hint="eastAsia"/>'),
    # Round 3: the same corpus paragraph in a table cell is a 바탕 line in Word. Cell vs body, style Mal vs Normal (name ending
    # in _n: Normal holds the 맑은 고딕 fonts, no w:pStyle, as in the corpus file).
    "c_none": cell(test()),
    "c_hansi": cell(test(HANSI_MARK)),
    "c_ascii": cell(test(f'<w:rFonts w:ascii="{BAT}"/>')),
    "e_none_n": test(style=None),
    "e_hansi_n": test(HANSI_MARK, style=None),
    "c_none_n": cell(test(style=None)),
    "c_hansi_n": cell(test(HANSI_MARK, style=None)),
    # Round 4: the corpus space paragraph in a cell; _c12: no compatibilityMode (Word 2007 mode, as the corpus file).
    "cs_plain": cell(test(runs=run(" "))),
    "cs_hint": cell(test(runs=run(" ", f'<w:rFonts w:hAnsi="{BAT}" w:hint="eastAsia"/>'))),
    "cs_corpus": cell(test(HANSI_MARK, run(" ", f'<w:rFonts w:hAnsi="{BAT}" w:cs="{GUL}" w:hint="eastAsia"/>'))),
    "s_corpus_c12": test(HANSI_MARK, run(" ", f'<w:rFonts w:hAnsi="{BAT}" w:cs="{GUL}" w:hint="eastAsia"/>')),
    "e_hansi_c12": test(HANSI_MARK),
    "cs_corpus_c12": cell(test(HANSI_MARK, run(" ", f'<w:rFonts w:hAnsi="{BAT}" w:cs="{GUL}" w:hint="eastAsia"/>'))),
    "c_hansi_c12": cell(test(HANSI_MARK)),
    # Round 6: the kr-rheum__14 cell paragraph holds U+00A0, not a space (bisection of the file's table). U+00A0 takes the hAnsi
    # slot (OI 2.1.88) and counts toward the line height (word-balance-model.md §7). H5: a line of U+00A0 is a line of the
    # nearest hAnsi face (바탕 26.78 when the run names it, else 맑은 고딕 31.10); a run with ASCII text keeps its ascii face.
    "n_none": test(runs=run("\u00a0")),
    "n_hansi": test(runs=run("\u00a0", f'<w:rFonts w:hAnsi="{BAT}"/>')),
    "n_hint": test(runs=run("\u00a0", f'<w:rFonts w:hAnsi="{BAT}" w:hint="eastAsia"/>')),
    "n_ascii": test(runs=run("\u00a0", f'<w:rFonts w:ascii="{BAT}"/>')),
    "n_mixed": test(runs=run("T001\u00a0text", f'<w:rFonts w:hAnsi="{BAT}"/>')),
}

# Round 5: a document built like kr-rheum__14 (`full`: compatibility flags without a mode, Normal 맑은 고딕 with cs TNR and the
# HWP-style paragraph settings, the cell paragraph of the file at 1.5 lines), then one thing taken away at a time.
FULL_PPR = '<w:widowControl/><w:wordWrap/><w:autoSpaceDE/><w:autoSpaceDN/><w:spacing w:line="360" w:lineRule="auto"/><w:jc w:val="left"/>'
FULL_MARK = f'<w:rPr><w:rFonts w:hAnsi="{BAT}" w:cs="{GUL}"/><w:color w:val="000000"/><w:kern w:val="0"/><w:szCs w:val="20"/></w:rPr>'
FULL_RUN = (f'<w:r><w:rPr><w:rFonts w:hAnsi="{BAT}" w:cs="{GUL}" w:hint="eastAsia"/><w:color w:val="000000"/><w:kern w:val="0"/><w:szCs w:val="20"/>'
            '</w:rPr><w:t xml:space="preserve"> </w:t></w:r>')


def full_cell(paragraph):
    borders = "".join(f'<w:{e} w:val="single" w:sz="8" w:space="0" w:color="000000"/>' for e in ("top", "left", "bottom", "right"))
    return ('<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/><w:tblLayout w:type="fixed"/><w:tblCellMar><w:left w:w="0" w:type="dxa"/><w:right w:w="0" '
            'w:type="dxa"/></w:tblCellMar><w:tblLook w:val="0000"/></w:tblPr><w:tblGrid><w:gridCol w:w="8524"/></w:tblGrid><w:tr>'
            f'<w:tc><w:tcPr><w:tcW w:w="8524" w:type="dxa"/><w:tcBorders>{borders}</w:tcBorders></w:tcPr>{paragraph}</w:tc></w:tr></w:tbl>')


def full_para(ppr=FULL_PPR, mark=FULL_MARK, runs=FULL_RUN):
    return f"<w:p><w:pPr>{ppr}{mark}</w:pPr>{runs}</w:p>"


FULL = {
    "full": (full_cell(full_para()), {}),
    "k_sp": (full_cell(full_para(ppr=FULL_PPR.replace('<w:spacing w:line="360" w:lineRule="auto"/>', ""))), {}),
    "k_flags": (full_cell(full_para()), {"flags": False}),
    "k_cs": (full_cell(full_para()), {"cs": MAL}),
    "k_ppr": (full_cell(full_para(ppr='<w:spacing w:line="360" w:lineRule="auto"/>')), {}),
    "k_cell": (full_para(), {}),
    "k_run": (full_cell(full_para(runs="")), {}),
    "k_mark": (full_cell(full_para(mark="")), {}),
    "k_text": (full_cell(full_para(runs=FULL_RUN + run("T001 text"))), {}),
}
FLAGS = ('<w:spaceForUL/><w:balanceSingleByteDoubleByteWidth/><w:doNotLeaveBackslashAlone/><w:ulTrailSpace/><w:doNotExpandShiftReturn/>'
         '<w:adjustLineHeightInTable/><w:useFELayout/>')


def write_full(path, body, flags=True, cs=TNR):
    """A package like kr-rheum__14's: no compatibility mode, its compatibility flags, document defaults 맑은 고딕 (kern, Korean
    language), Normal 맑은 고딕 with cs `cs` and the HWP-style paragraph settings, no size (10 pt), A4 with its margins."""
    write(path, body)
    rfonts = f'<w:rFonts w:ascii="{MAL}" w:eastAsia="{MAL}" w:hAnsi="{MAL}" w:cs="{cs}"/>'
    styles = (f'{HEAD}<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{MAL}" w:eastAsia="{MAL}" w:hAnsi="{MAL}" w:cs="{MAL}"/>'
              '<w:kern w:val="2"/><w:szCs w:val="22"/><w:lang w:val="en-US" w:eastAsia="ko-KR" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:pPr><w:widowControl w:val="0"/><w:wordWrap w:val="0"/>'
              f'<w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/><w:jc w:val="both"/></w:pPr><w:rPr>{rfonts}</w:rPr></w:style>'
              '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/>'
              '<w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/>'
              '</w:tblCellMar></w:tblPr></w:style></w:styles>')
    settings = f'{HEAD}<w:settings {W_NS}><w:compat>{FLAGS if flags else ""}</w:compat></w:settings>'
    with zipfile.ZipFile(path) as z:
        parts = {n: z.read(n) for n in z.namelist()}
    parts["word/styles.xml"] = styles.encode("utf-8")
    parts["word/settings.xml"] = settings.encode("utf-8")
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in parts.items():
            z.writestr(name, data)

STYLE_MAL = (f'<w:style w:type="paragraph" w:styleId="Mal"><w:name w:val="Mal"/><w:basedOn w:val="Normal"/><w:rPr><w:rFonts w:ascii="{MAL}" '
             f'w:hAnsi="{MAL}" w:eastAsia="{MAL}" w:cs="{MAL}"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>')


def write(path, body, normal=False, compat12=False):
    """The package of layout_model_tests.rs `package_compat(body, TNR, 12, STYLE_MAL, Some(15))`; `normal`: the Normal style
    holds the Mal style's fonts and size."""
    sect = ('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" '
            'w:footer="708" w:gutter="0"/></w:sectPr>')
    styles = (f'{HEAD}<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/>'
              '<w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US" w:eastAsia="ko-KR"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing '
              'w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" '
              'w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal '
              'Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom '
              f'w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>{STYLE_MAL}</w:styles>')
    if normal:
        styles = styles.replace('<w:name w:val="Normal"/></w:style>', '<w:name w:val="Normal"/>' + STYLE_MAL[STYLE_MAL.index("<w:rPr>"):])
    settings = (f'{HEAD}<w:settings {W_NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
                'w:val="15"/></w:compat></w:settings>')
    if compat12:
        settings = f'{HEAD}<w:settings {W_NS}><w:compat/></w:settings>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>',
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>',
        "word/document.xml": f"{HEAD}<w:document {W_NS}><w:body>{token('B001 before')}{body}{token('AFTER line')}{sect}</w:body></w:document>",
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


# Round 7: kr-nts__13 has a styles part without w:docDefaults (bugs/docx-missing-styles-defaults.md: Word then takes the Normal
# template's defaults, theme minor fonts = 맑은 고딕) and runs of ①-⑫, ■ (hAnsi slot) under a style naming only ascii and eastAsia.
# Every paragraph sets its spacing (the template's spacing would apply otherwise). Style Bat: ascii and eastAsia 바탕, 10 pt.
SP = '<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>'


def nd_token(text):
    f = f'<w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/><w:sz w:val="24"/><w:szCs w:val="24"/>'
    return f"<w:p><w:pPr>{SP}<w:rPr>{f}</w:rPr></w:pPr>{run(text, f)}</w:p>"


def nd_test(text, rpr=""):
    return f'<w:p><w:pPr><w:pStyle w:val="Bat"/>{SP}</w:pPr>{run(text, rpr)}</w:p>'


NODD = {
    # H6: no level names hAnsi and there are no document defaults: ① and ■ take the template's hAnsi face 맑은 고딕 (31.10 as e_none)
    "h_circ": (nd_test("\u2460"), None),
    "h_square": (nd_test("\u25a0", f'<w:rFonts w:ascii="돋움"/>'), None),
    "h_ascii": (nd_test("T001 text"), None),  # reference: 바탕 (26.78)
    "h_named": (nd_test("\u2460", f'<w:rFonts w:hAnsi="{BAT}"/>'), None),  # reference: 바탕
    # H7: document defaults name hAnsi TNR: ① takes TNR (the nearest level naming hAnsi)
    "h_dd_tnr": (nd_test("\u2460"), f'<w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/>'),
    # Recorded only: document defaults without hAnsi (ascii TNR)
    "h_dd_noh": (nd_test("\u2460"), f'<w:rFonts w:ascii="{TNR}"/>'),
    "h_dd_noh_mal": (nd_test("\u2460"), f'<w:rFonts w:ascii="{MAL}"/>'),
    # ① is not in TNR: Word draws it in Cambria Math above. The same three with U+00A0, which TNR has.
    "h_dd_tnr_nb": (nd_test("\u00a0"), f'<w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/>'),
    "h_dd_noh_nb": (nd_test("\u00a0"), f'<w:rFonts w:ascii="{TNR}"/>'),
    "h_dd_noh_mal_nb": (nd_test("\u00a0"), f'<w:rFonts w:ascii="{MAL}"/>'),
    "h_nb": (nd_test("\u00a0"), None),
}


def write_nodd(path, body, defaults):
    """`write` with a styles part without w:docDefaults (or with an rPrDefault of `defaults` fonts only) and the style Bat."""
    write(path, body)
    dd = f"<w:docDefaults><w:rPrDefault><w:rPr>{defaults}</w:rPr></w:rPrDefault></w:docDefaults>" if defaults else ""
    styles = (f'{HEAD}<w:styles {W_NS}>{dd}<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
              '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/>'
              '<w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/>'
              f'</w:tblCellMar></w:tblPr></w:style><w:style w:type="paragraph" w:styleId="Bat"><w:name w:val="Bat"/><w:basedOn w:val="Normal"/><w:rPr>'
              f'<w:rFonts w:ascii="{BAT}" w:eastAsia="{BAT}"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style></w:styles>')
    with zipfile.ZipFile(path) as z:
        parts = {n: z.read(n) for n in z.namelist()}
    parts["word/styles.xml"] = styles.encode("utf-8")
    doc = parts["word/document.xml"].decode("utf-8")
    body_start = doc.index("<w:body>") + 8
    parts["word/document.xml"] = (doc[:body_start] + nd_token("B001 before") + body + nd_token("AFTER line") + doc[doc.index("<w:sectPr>"):]).encode("utf-8")
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in parts.items():
            z.writestr(name, data)


def all_cases(prefix=""):
    out = [(cid, ("plain", body)) for cid, body in CASES.items()] + [(cid, ("full", body)) for cid, body in FULL.items()]
    out += [(cid, ("nodd", body)) for cid, body in NODD.items()]
    return [(cid, case) for cid, case in out if cid.startswith(prefix)]


def export(directory, prefix=""):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance; a running Word is not touched
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for cid, (kind, body) in all_cases(prefix):
            path = os.path.abspath(os.path.join(directory, f"ms_{cid}.docx"))
            if kind == "full":
                write_full(path, body[0], **body[1])
            elif kind == "nodd":
                write_nodd(path, *body)
            else:
                write(path, body, cid.endswith("_n"), cid.endswith("_c12"))
            doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
            finally:
                JB.retry(doc.Close, SaveChanges=0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


def baselines(pdf):
    import pymupdf
    out = {}
    with pymupdf.open(pdf) as d:
        for number, page in enumerate(d, 1):
            for b in page.get_text("rawdict")["blocks"]:
                for ln in b.get("lines", []):
                    text = "".join(ch["c"] for s in ln["spans"] for ch in s["chars"]).strip()
                    if text:
                        out.setdefault(text.split()[0], round(ln["spans"][0]["chars"][0]["origin"][1], 2))
    return out


def score(directory, prefix=""):
    for cid, _ in all_cases(prefix):
        got = baselines(os.path.join(directory, f"ms_{cid}.pdf"))
        print(f"{cid:8} B001 {got.get('B001')} AFTER {got.get('AFTER')} AFTER-B001 {round(got['AFTER'] - got['B001'], 2)}")


if __name__ == "__main__":
    if len(sys.argv) in (3, 4) and sys.argv[1] == "run":
        export(sys.argv[2], *sys.argv[3:])
        score(sys.argv[2], *sys.argv[3:])
    elif len(sys.argv) in (3, 4) and sys.argv[1] == "score":
        score(sys.argv[2], *sys.argv[3:])
    else:
        print(__doc__)
