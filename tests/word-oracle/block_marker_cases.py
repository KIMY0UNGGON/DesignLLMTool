# -*- coding: utf-8 -*-
"""Word 16 range markers that stand between blocks (bug record 299, docs/office/word-corpus-roundtrip.md).
Hypotheses are fixed here before measuring; `run` builds the cases, exports them with Word and prints the measured offsets.

    python -I tests/word-oracle/block_marker_cases.py run DIR

Found in the corpus line comparison: Word documents keep a `w:bookmarkStart` / `w:bookmarkEnd` (often `_GoBack`) between two
paragraphs of the body, a header or a table cell. The product reads such a marker as an opaque block and draws a placeholder
about 22 pt tall; in kr-allergy__06 the header's placeholder moves the body 22 pt down and the last paragraph to a second page.

One variable per pair: the same story with and without the markers between its two paragraphs (`A`, then `B`; 11 pt, single
spacing, no space after). Measured: the baseline of `B` in Word's PDF; the offset is the marked case minus the control.
  body     body: A, bookmarkStart, bookmarkEnd, B
  proof    body: A, proofErr, permStart, permEnd, B
  header   header: A, bookmarkEnd, B; body: one paragraph `Body`, whose baseline is measured as well
  cell     one-cell table: A, bookmarkEnd, B

Hypotheses (offset of B, and of `Body` in `header`):
  H0  (product) each marker group takes a placeholder's height, about 22 pt
  H1  a marker between blocks takes no room: every offset 0 (|offset| < 0.1 pt)
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
BM = '<w:bookmarkStart w:id="0" w:name="_GoBack"/><w:bookmarkEnd w:id="0"/>'
END = '<w:bookmarkEnd w:id="0"/>'
PROOF = '<w:proofErr w:type="spellStart"/><w:permStart w:id="1" w:edGrp="everyone"/><w:permEnd w:id="1"/>'


def para(text):
    return f'<w:p><w:r><w:t>{text}</w:t></w:r></w:p>'


def story(marker):
    return para("A") + marker + para("B")


CELL = '<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>'
CASES = {  # id: (body, header or None)
    "body": (story(BM), None),
    "body_ctrl": (story(""), None),
    "proof": (story(PROOF), None),
    "proof_ctrl": (story(""), None),
    "header": (para("Body"), '<w:bookmarkStart w:id="0" w:name="_GoBack"/>' + story(END)),
    "header_ctrl": (para("Body"), story("")),
    "cell": (CELL.format(story(END)) + para("Z"), None),
    "cell_ctrl": (CELL.format(story("")) + para("Z"), None),
}


def write(path, body, header):
    styles = (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:eastAsia="Arial"/>'
              '<w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
              '</w:pPrDefault></w:docDefaults></w:styles>')
    href = '<w:headerReference w:type="default" r:id="rId3"/>' if header else ""
    document = (HEAD + f'<w:document {W_NS}><w:body>{body}<w:sectPr>{href}<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" '
                'w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>')
    settings = (HEAD + f'<w:settings {W_NS}><w:compat><w:compatSetting w:name="compatibilityMode" '
                'w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>')
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
        + ('<Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/>'
           if header else "") + "</Types>",
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
        + ('<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>'
           if header else "") + "</Relationships>",
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    if header:
        parts["word/header1.xml"] = HEAD + f'<w:hdr {W_NS}>{header}</w:hdr>'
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
        for cid, (body, header) in CASES.items():
            path = os.path.abspath(os.path.join(directory, f"mk_{cid}.docx"))
            write(path, body, header)
            doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
            finally:
                JB.retry(doc.Close, SaveChanges=0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


def baselines(pdf):
    """Baseline of each one-word line in Word's PDF, by its text."""
    import pymupdf
    out = {}
    with pymupdf.open(pdf) as d:
        for b in d[0].get_text("rawdict")["blocks"]:
            for ln in b.get("lines", []):
                text = "".join(ch["c"] for s in ln["spans"] for ch in s["chars"]).strip()
                if text:
                    out.setdefault(text, round(ln["spans"][0]["chars"][0]["origin"][1], 2))
    return out


def score(directory):
    hits = n = 0
    for cid in ("body", "proof", "header", "cell"):
        got, ctrl = baselines(os.path.join(directory, f"mk_{cid}.pdf")), baselines(os.path.join(directory, f"mk_{cid}_ctrl.pdf"))
        for key in ("B", "Body", "Z"):
            if key in got and key in ctrl:
                dy = got[key] - ctrl[key]
                n += 1
                hits += abs(dy) < 0.1
                print(f"{cid:7} {key:5} control {ctrl[key]:7.2f} marked {got[key]:7.2f} offset {dy:+.2f}")
    print(f"H1 no room: {hits}/{n}; H0 placeholder: {n - hits}/{n}")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "run":
        export(sys.argv[2])
        score(sys.argv[2])
    else:
        print(__doc__)
