# -*- coding: utf-8 -*-
"""Word 16 theme font references in a package without a theme part (docs/office/word-font-model.md §4.5, bug record 298).
Hypotheses are fixed here before measuring; `run` builds the cases, exports them with Word and prints hypothesis | hits/N.

    python -I tests/word-oracle/theme_missing_cases.py run DIR    build, export with Word (DIR/*.pdf), score
    python -I tests/word-oracle/theme_missing_cases.py score DIR  score the PDFs already in DIR

Found in the corpus line comparison (docs/office/word-corpus-roundtrip.md): 20 of the 128 files (pandoc's reference documents)
name their fonts only by theme reference (`w:asciiTheme="minorHAnsi"`) and have no theme part. Word (Korean UI) draws their
Latin text in Malgun Gothic; the product, finding no theme, draws it in its default font.

Each case is one paragraph `Sample text 가나다 12345` (11 pt) whose fonts come from w:docDefaults; one variable per case against
`base` (no theme part, `w:asciiTheme`/`w:hAnsiTheme="minorHAnsi"`, `w:eastAsiaTheme="minorEastAsia"`, no literal name):
  base       as above
  lit        base with literal `w:ascii`/`w:hAnsi="Arial"` beside the references
  major      base with `majorHAnsi` / `majorEastAsia`
  theme      base with a theme part whose minor Latin face is Calibri (control)
  literal    no theme part, literal `Arial` only, no reference (control)
The font of each character class in Word's PDF (Latin, Hangul).

Hypotheses (Latin face, Hangul face):
  H0   (product): an unresolved reference falls to the literal name, else the product's default
  H1   without a theme part the references resolve through Word's own theme, as Korean Word writes it into a new document: Latin
       and Hangul major and minor faces Malgun Gothic (base, lit, major: Malgun Gothic; theme: Calibri; literal: Arial)
(A theme part without a font scheme, planned as `noscheme` against H1a, is not a valid theme part: the font scheme is required.)
  H2   without a theme part references are ignored: the literal name, else Word's East Asian default Malgun Gothic (lit: Arial)
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
TEXT = "Sample text 가나다 12345"
REF = 'w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia"'
SLOTS = "".join(f'<a:{k}><a:srgbClr val="{v}"/></a:{k}>' for k, v in (("dk1", "000000"), ("lt1", "FFFFFF"), ("dk2", "44546A"), ("lt2", "E7E6E6"),
    ("accent1", "4472C4"), ("accent2", "ED7D31"), ("accent3", "A5A5A5"), ("accent4", "FFC000"), ("accent5", "5B9BD5"), ("accent6", "70AD47"),
    ("hlink", "0563C1"), ("folHlink", "954F72")))
FILL = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
FMT = (f'<a:fmtScheme name="f"><a:fillStyleLst>{FILL * 3}</a:fillStyleLst><a:lnStyleLst>{("<a:ln w=\"6350\">" + FILL + "</a:ln>") * 3}'
       '</a:lnStyleLst><a:effectStyleLst>' + '<a:effectStyle><a:effectLst/></a:effectStyle>' * 3 + f'</a:effectStyleLst><a:bgFillStyleLst>{FILL * 3}'
       '</a:bgFillStyleLst></a:fmtScheme>')
THEME_CAL = ('<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="t"><a:themeElements><a:clrScheme name="c">'
             + SLOTS + '</a:clrScheme><a:fontScheme name="f"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/>'
             '<a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont>'
             '</a:fontScheme>' + FMT + '</a:themeElements></a:theme>')
CASES = {  # id: (rFonts attributes, theme part or None)
    "base": (REF, None),
    "lit": (REF + ' w:ascii="Arial" w:hAnsi="Arial"', None),
    "major": (REF.replace("minor", "major"), None),
    "theme": (REF, THEME_CAL),
    "literal": ('w:ascii="Arial" w:hAnsi="Arial"', None),
}
MALGUN, ARIAL, CALIBRI, DEFAULT = "MalgunGothic", "Arial", "Calibri", "product default"
HYPS = {
    "H0 (product)": {"base": (DEFAULT, DEFAULT), "lit": (ARIAL, DEFAULT), "major": (DEFAULT, DEFAULT), "theme": (CALIBRI, MALGUN), "literal": (ARIAL, DEFAULT)},
    "H1 Word's own theme": {"base": (MALGUN, MALGUN), "lit": (MALGUN, MALGUN), "major": (MALGUN, MALGUN), "theme": (CALIBRI, MALGUN), "literal": (ARIAL, MALGUN)},
    "H2 ignored, EA default": {"base": (MALGUN, MALGUN), "lit": (ARIAL, MALGUN), "major": (MALGUN, MALGUN), "theme": (CALIBRI, MALGUN), "literal": (ARIAL, MALGUN)},
}


def write(path, rfonts, theme):
    styles = (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts {rfonts}/><w:sz w:val="22"/><w:szCs w:val="22"/>'
              '<w:lang w:val="en-US" w:eastAsia="ko-KR"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" '
              'w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal">'
              '<w:name w:val="Normal"/></w:style></w:styles>')
    document = (HEAD + f'<w:document {W_NS}><w:body><w:p><w:r><w:t xml:space="preserve">{TEXT}</w:t></w:r></w:p><w:sectPr><w:pgSz '
                'w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" '
                'w:gutter="0"/></w:sectPr></w:body></w:document>')
    settings = (HEAD + f'<w:settings {W_NS}><w:compat><w:compatSetting w:name="compatibilityMode" '
                'w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>')
    theme_ct = '<Override PartName="/word/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>' if theme else ""
    theme_rel = ('<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" '
                 'Target="theme/theme1.xml"/>') if theme else ""
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
        + theme_ct + "</Types>",
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
        + theme_rel + "</Relationships>",
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    if theme:
        parts["word/theme/theme1.xml"] = HEAD + theme
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


def export(directory):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance; a running Word is not touched
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for cid, (rfonts, theme) in CASES.items():
            path = os.path.abspath(os.path.join(directory, f"thm_{cid}.docx"))
            write(path, rfonts, theme)
            pdf = path[:-5] + ".pdf"
            doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                JB.retry(doc.ExportAsFixedFormat, OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False)
            finally:
                JB.retry(doc.Close, SaveChanges=0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


def faces(pdf):
    """(Latin face, Hangul face) of the paragraph in Word's PDF, subset prefix and style suffix off."""
    import pymupdf
    latin = hangul = None
    with pymupdf.open(pdf) as d:
        for b in d[0].get_text("rawdict")["blocks"]:
            for ln in b.get("lines", []):
                for s in ln["spans"]:
                    face = s["font"].split("+")[-1].split(",")[0].split("-")[0].replace("PSMT", "").replace("MT", "")
                    for ch in s["chars"]:
                        if "가" <= ch["c"] <= "힣":
                            hangul = hangul or face
                        elif ch["c"].isalpha():
                            latin = latin or face
    return latin, hangul


def score(directory):
    got = {cid: faces(os.path.join(directory, f"thm_{cid}.pdf")) for cid in CASES}
    for cid, f in got.items():
        print(f"{cid:9} Word: Latin {f[0]}, Hangul {f[1]}")
    print(f"{'hypothesis':28} hits/N")
    for name, pred in HYPS.items():
        hits = sum(1 for cid in CASES for k in (0, 1) if pred[cid][k] == got[cid][k])
        print(f"{name:28} {hits}/{2 * len(CASES)}")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "run":
        export(sys.argv[2])
        score(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "score":
        score(sys.argv[2])
    else:
        print(__doc__)
