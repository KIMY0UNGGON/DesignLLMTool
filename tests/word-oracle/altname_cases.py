# -*- coding: utf-8 -*-
"""Word 16 faces for a font that is not installed, by compatibility mode and font table entry (docs/office/word-font-model.md §4.7,
bug record 350). Hypotheses are fixed here before measuring; `run` builds the cases, exports them with Word and prints
hypothesis | hits/N.

    python -I tests/word-oracle/altname_cases.py run DIR [--fresh]  build, export with Word (DIR/*.pdf), score
    python -I tests/word-oracle/altname_cases.py score DIR  score the PDFs already in DIR

Found in the corpus line comparison (docs/office/word-corpus-roundtrip.md, round 9): `oxmlsdk__complex0`/`complex2010` name
`Bremen Bd BT` (not installed; font table `w:altName` Courier New) and Word draws Courier New; LibreOffice files name
`Liberation Serif` (not installed; `w:altName` Times New Roman) and Word draws MS Mincho. word-font-model.md §4.2 measured
compatibility mode 15 only: there the font table never changes the face (Cambria).

Each case is one paragraph `Sample text 12345 가나다` (11 pt) whose fonts come from w:docDefaults (as LibreOffice writes them):
ascii/hAnsi/cs the missing face, eastAsia Malgun Gothic. One variable per case against `base`:
  base           missing `Zq Missing Face`; font table: altName Courier New, panose Times New Roman, charset 00, roman, variable;
                 no compatibilityMode (Word 2007 mode 12)
  c15 c14 c11    compatibilityMode 15, 14, 11
  noalt          entry without w:altName
  noentry        no font table entry
  alt_tnr        altName Times New Roman
  alt_miss       altName a second missing face
  alt_batang     altName Batang (East Asian)
  cs80           charset 80 (Shift JIS)
  libserif       face `Liberation Serif`, altName Times New Roman (the LibreOffice entry)
  libserif_noent `Liberation Serif`, no font table entry
  libserif_c15   `Liberation Serif`, altName Times New Roman, mode 15
  libserif_simsun `libserif` with eastAsia SimSun, lang en-GB (the whole LibreOffice docDefaults)
  libsans        face `Liberation Sans`, altName Arial
  bremen         face `Bremen Bd BT`, altName Courier New, panose 0, decorative (the complex0 entry)
The Latin face of the paragraph in Word's PDF.

Hypotheses (Latin face):
  H0  (product, §4.2) the font table never counts: Cambria
  H1  below mode 15 Word draws the installed w:altName face; else (mode 15, no altName, altName not installed) Cambria
  H2  H1, but a `Liberation …` face is drawn in MS Mincho (Word's own table for it, whatever the entry)
  H3  H1, but MS Mincho comes from the LibreOffice docDefaults (eastAsia SimSun, lang en-GB): only `libserif_simsun`

Round 1 (one Word process for all cases, in the order above): `Zq Missing Face` was Courier New in every case, even mode 15
and without a font table entry; `Liberation Serif` Times New Roman in every case. The first document that names a missing face
seems to fix its face for the rest of the Word process. Round 2 (`run --fresh`: a new Word process per case) adds:
  cs80_noalt     charset 80 (Shift JIS), no altName
  cs81_noalt     charset 81 (Hangul), no altName
  H4  per document, the installed w:altName in any mode, else Cambria; one Word process keeps the first face it chose for a name
  H5  as H4, and without a usable altName the charset picks the face: 80 MS Mincho, 81 Batang, else Cambria
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
TEXT = "Sample text 12345 가나다"
MISS = "Zq Missing Face"
TNR_PANOSE = "02020603050405020304"


def entry(name, alt="Courier New", panose=TNR_PANOSE, charset="00", family="roman"):
    alt_el = f'<w:altName w:val="{alt}"/>' if alt else ""
    return (f'<w:font w:name="{name}">{alt_el}<w:panose1 w:val="{panose}"/><w:charset w:val="{charset}"/>'
            f'<w:family w:val="{family}"/><w:pitch w:val="variable"/></w:font>')


# id: (face, font table entries, compatibilityMode or None, eastAsia face, lang)
CASES = {
    "base": (MISS, entry(MISS), None, "Malgun Gothic", "en-US"),
    "c15": (MISS, entry(MISS), 15, "Malgun Gothic", "en-US"),
    "c14": (MISS, entry(MISS), 14, "Malgun Gothic", "en-US"),
    "c11": (MISS, entry(MISS), 11, "Malgun Gothic", "en-US"),
    "noalt": (MISS, entry(MISS, alt=None), None, "Malgun Gothic", "en-US"),
    "noentry": (MISS, "", None, "Malgun Gothic", "en-US"),
    "alt_tnr": (MISS, entry(MISS, alt="Times New Roman"), None, "Malgun Gothic", "en-US"),
    "alt_miss": (MISS, entry(MISS, alt="Zq Other Missing"), None, "Malgun Gothic", "en-US"),
    "alt_batang": (MISS, entry(MISS, alt="Batang"), None, "Malgun Gothic", "en-US"),
    "cs80": (MISS, entry(MISS, charset="80"), None, "Malgun Gothic", "en-US"),
    "libserif": ("Liberation Serif", entry("Liberation Serif", alt="Times New Roman"), None, "Malgun Gothic", "en-US"),
    "libserif_noent": ("Liberation Serif", "", None, "Malgun Gothic", "en-US"),
    "libserif_c15": ("Liberation Serif", entry("Liberation Serif", alt="Times New Roman"), 15, "Malgun Gothic", "en-US"),
    "libserif_simsun": ("Liberation Serif", entry("Liberation Serif", alt="Times New Roman"), None, "SimSun", "en-GB"),
    "libsans": ("Liberation Sans", entry("Liberation Sans", alt="Arial", panose="020B0604020202020204", family="swiss"), None, "Malgun Gothic", "en-US"),
    "cs80_noalt": (MISS, entry(MISS, alt=None, charset="80"), None, "Malgun Gothic", "en-US"),
    "cs81_noalt": (MISS, entry(MISS, alt=None, charset="81"), None, "Malgun Gothic", "en-US"),
    "bremen": ("Bremen Bd BT", entry("Bremen Bd BT", panose="00000000000000000000", family="decorative"), None, "Malgun Gothic", "en-US"),
}
CAMBRIA, COURIER, TNR, ARIAL, BATANG, MINCHO = "Cambria", "CourierNew", "TimesNewRoman", "Arial", "Batang", "MSMincho"


def h1(cid):
    face, table, mode, _, _ = CASES[cid]
    if mode == 15 or 'w:altName' not in table:
        return CAMBRIA
    alt = table.split('w:altName w:val="')[1].split('"')[0]
    return {"Courier New": COURIER, "Times New Roman": TNR, "Arial": ARIAL, "Batang": BATANG}.get(alt, CAMBRIA)


def h4(cid):
    face, table, mode, _, _ = CASES[cid]
    alt = table.split('w:altName w:val="')[1].split('"')[0] if 'w:altName' in table else None
    return {"Courier New": COURIER, "Times New Roman": TNR, "Arial": ARIAL, "Batang": BATANG}.get(alt, CAMBRIA)


def h5(cid):
    got = h4(cid)
    if got == CAMBRIA and 'w:charset w:val="80"' in CASES[cid][1]:
        return MINCHO
    if got == CAMBRIA and 'w:charset w:val="81"' in CASES[cid][1]:
        return BATANG
    return got


HYPS = {
    "H0 (product) Cambria": lambda cid: CAMBRIA,
    "H1 altName below mode 15": h1,
    "H2 H1 + Liberation -> MS Mincho": lambda cid: MINCHO if CASES[cid][0].startswith("Liberation") else h1(cid),
    "H3 H1 + LO docDefaults -> MS Mincho": lambda cid: MINCHO if cid == "libserif_simsun" else h1(cid),
    "H4 altName any mode": h4,
    "H5 H4 + charset 80/81": h5,
}


def write(path, face, table, mode, ea, lang):
    styles = (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{face}" w:eastAsia="{ea}" w:hAnsi="{face}" '
              f'w:cs="{face}"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="{lang}" w:eastAsia="{lang if lang != "en-US" else "ko-KR"}"/>'
              '</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault>'
              '</w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    document = (HEAD + f'<w:document {W_NS}><w:body><w:p><w:r><w:t xml:space="preserve">{TEXT}</w:t></w:r></w:p><w:sectPr><w:pgSz '
                'w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" '
                'w:gutter="0"/></w:sectPr></w:body></w:document>')
    compat = (f'<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{mode}"/></w:compat>'
              if mode else "")
    settings = HEAD + f'<w:settings {W_NS}>{compat}</w:settings>'
    fonts = HEAD + f'<w:fonts {W_NS}>{table}</w:fonts>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
        '<Override PartName="/word/fontTable.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml"/>'
        "</Types>",
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
        '<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable" Target="fontTable.xml"/>'
        "</Relationships>",
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
        "word/fontTable.xml": fonts,
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


def export(directory, fresh=False, cases=None):
    """Export the cases with Word: one Word process for all, or (`fresh`) a new Word process per case."""
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = None
    try:
        for cid in cases or CASES:
            if word is None:
                word = wc.DispatchEx("Word.Application")  # our own instance; a running Word is not touched
                word.Visible = False
                word.DisplayAlerts = 0
            path = os.path.abspath(os.path.join(directory, f"alt_{cid}.docx"))
            write(path, *CASES[cid])
            pdf = path[:-5] + ".pdf"
            doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                JB.retry(doc.ExportAsFixedFormat, OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False)
            finally:
                JB.retry(doc.Close, SaveChanges=0)
            if fresh:
                word.Quit(0)
                word = None
    finally:
        if word is not None:
            word.Quit(0)
        pythoncom.CoUninitialize()


def latin_face(pdf):
    """The face of the first Latin letter in Word's PDF, subset prefix, style suffix and PS/MT suffixes off."""
    import pymupdf
    with pymupdf.open(pdf) as d:
        for b in d[0].get_text("rawdict")["blocks"]:
            for ln in b.get("lines", []):
                for s in ln["spans"]:
                    for ch in s["chars"]:
                        if ch["c"].isascii() and ch["c"].isalpha():
                            return s["font"].split("+")[-1].split(",")[0].split("-")[0].replace("PSMT", "").replace("MT", "")
    return None


def score(directory):
    got = {cid: latin_face(os.path.join(directory, f"alt_{cid}.pdf")) for cid in CASES}
    for cid, f in got.items():
        print(f"{cid:16} Word: {f}  " + "  ".join(f"{n.split()[0]}={'ok' if h(cid) == f else h(cid)}" for n, h in HYPS.items()))
    print(f"{'hypothesis':36} hits/N")
    for name, pred in HYPS.items():
        print(f"{name:36} {sum(1 for cid in CASES if pred(cid) == got[cid])}/{len(CASES)}")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "run":
        export(sys.argv[2], fresh="--fresh" in sys.argv)
        score(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "score":
        score(sys.argv[2])
    else:
        print(__doc__)
