# -*- coding: utf-8 -*-
"""Word 16 page margins and header distance of a page that a continuous section runs onto (bug record 372). Hypotheses are fixed
here before measuring; `run` builds the cases, exports them with Word (a new Word per case) and prints hypothesis | hits/N.

    python -I tests/word-oracle/continuous_page_cases.py run DIR [CASE...]   build, export with Word (DIR/*.pdf), score
    python -I tests/word-oracle/continuous_page_cases.py score DIR           score the PDFs already in DIR

Found in the corpus line comparison (docs/office/word-corpus-roundtrip.md, round 10): `kr-allergy__04` section 1 (top margin
1900, header 1700 twips) is followed by continuous sections with top 1040 and header 720. Word draws page 2, which only the
continuous sections fill, with the header at 1700 and the body below it; the product uses 720 and 1040.

A4, 12 pt Times New Roman, single spacing (13.8 pt lines), left and right margins 1440. Section A: top `S1_TOP`, header `S1_HDR`,
bottom 1440; section B: `w:type` continuous, top `S2_TOP`, header `S2_HDR`, bottom 2880. One header part "HEADER" for both. Body
lines `Lnnn`. One variable per case against `mid`:
  mid      A holds 20 lines, B 80 lines (B starts mid-page 1 and runs onto page 2)
  full     A holds 51 lines and ends at the bottom of page 1 (B starts at the top of page 2)
  long     as mid, B holds 140 lines (pages 2 and 3 are all B)
  next     B is `nextPage` instead of continuous (control: page 2 is B's own)
  colbr    as mid with B 10 lines, and A's last paragraph (the one holding its `w:sectPr`) starts with `<w:br w:type="column"/>`
           and holds "A999 line" (kr-allergy__04): a column break in a one-column section
  pagebr   as colbr with `w:type="page"` (control)
Measured per page: the header baseline, the first and last body line baselines. References: page 1 of `mid` (A's settings) and
page 2 of `next` (B's).

Hypotheses for the pages after page 1:
  H0  (product) a page takes the margins and header distance of the section whose text starts it
  H1  a continuous section does not change them: the page takes the last non-continuous section's (A's)
  H2  (ECMA-376 Part 1 §17.3.3.1) a column break in a one-column section breaks the page: "A999" starts page 2 (colbr, pagebr)
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
S1_TOP, S1_HDR, S2_TOP, S2_HDR = 1900, 1700, 1040, 720
CASES = {
    "mid": {"a": 20, "b": 80, "kind": "continuous"},
    "full": {"a": 51, "b": 80, "kind": "continuous"},
    "long": {"a": 20, "b": 140, "kind": "continuous"},
    "next": {"a": 20, "b": 80, "kind": "nextPage"},
    "colbr": {"a": 20, "b": 10, "kind": "continuous", "br": "column"},
    "pagebr": {"a": 20, "b": 10, "kind": "continuous", "br": "page"},
}


def sect(top, hdr, bottom, kind=None):
    t = f'<w:type w:val="{kind}"/>' if kind else ""
    return (f'<w:sectPr><w:headerReference w:type="default" r:id="rIdH"/>{t}<w:pgSz w:w="11906" w:h="16838"/>'
            f'<w:pgMar w:top="{top}" w:right="1440" w:bottom="{bottom}" w:left="1440" w:header="{hdr}" w:footer="720" w:gutter="0"/></w:sectPr>')


def body(c):
    a = "".join(f'<w:p><w:r><w:t>A{i:03d} line</w:t></w:r></w:p>' for i in range(1, c["a"]))
    if c.get("br"):
        a += f'<w:p><w:r><w:t>A{c["a"]:03d} line</w:t></w:r></w:p>'
        a += f'<w:p><w:pPr>{sect(S1_TOP, S1_HDR, 1440)}</w:pPr><w:r><w:br w:type="{c["br"]}"/></w:r><w:r><w:t>A999 line</w:t></w:r></w:p>'
    else:
        a += f'<w:p><w:pPr>{sect(S1_TOP, S1_HDR, 1440)}</w:pPr><w:r><w:t>A{c["a"]:03d} line</w:t></w:r></w:p>'
    b = "".join(f'<w:p><w:r><w:t>B{i:03d} line</w:t></w:r></w:p>' for i in range(1, c["b"] + 1))
    return a + b + sect(S2_TOP, S2_HDR, 2880, c["kind"])


def write(path, c):
    styles = (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" '
              'w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US"/></w:rPr>'
              '</w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    document = HEAD + f"<w:document {W_NS}><w:body>{body(c)}</w:body></w:document>"
    header = HEAD + f'<w:hdr {W_NS}><w:p><w:r><w:t>HEADER</w:t></w:r></w:p></w:hdr>'
    settings = HEAD + f'<w:settings {W_NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
        '<Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/>'
        "</Types>",
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
        '<Relationship Id="rIdH" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>'
        "</Relationships>",
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
        "word/header1.xml": header,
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
        for cid, c in CASES.items():
            if only and cid not in only:
                continue
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                path = os.path.abspath(os.path.join(directory, f"cp_{cid}.docx"))
                write(path, c)
                doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
                try:
                    JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
                finally:
                    JB.retry(doc.Close, SaveChanges=0)
            finally:
                word.Quit(0)
    finally:
        pythoncom.CoUninitialize()


def pages(pdf):
    """Per page: (header baseline, first body baseline, its text, last body baseline, its text)."""
    import pymupdf
    out = []
    with pymupdf.open(pdf) as d:
        for page in d:
            words = sorted(page.get_text("words"), key=lambda w: w[3])
            hdr = next((w[3] for w in words if w[4] == "HEADER"), None)
            lines = [w for w in words if w[4][:1] in "AB" and w[4][1:].isdigit()]
            out.append((hdr, lines[0][3], lines[0][4], lines[-1][3], lines[-1][4]) if lines else (hdr, None, None, None, None))
    return out


def score(directory, only=None):
    hits = {"H0": [0, 0], "H1": [0, 0], "H2": [0, 0]}
    ref = {}
    for cid, n in (("mid", 0), ("next", 1)):
        pdf = os.path.join(directory, f"cp_{cid}.pdf")
        if os.path.exists(pdf):
            ref["A" if cid == "mid" else "B"] = pages(pdf)[n][:2]
    for cid, c in CASES.items():
        if only and cid not in only:
            continue
        pdf = os.path.join(directory, f"cp_{cid}.pdf")
        if not os.path.exists(pdf) or len(ref) < 2:
            continue
        ps = pages(pdf)
        print(cid, [tuple(round(v, 2) if isinstance(v, float) else v for v in p) for p in ps])
        if c.get("br"):
            ok = len(ps) > 1 and ps[1][2] == "A999"
            hits["H2"][0] += ok
            hits["H2"][1] += 1
        for n, (hdr, first, text, last, ltext) in enumerate(ps[1:], start=2):
            h0 = ref["A"] if text[0] == "A" else ref["B"]
            h1 = ref["B"] if c["kind"] != "continuous" else ref["A"]
            for h, want in (("H0", h0), ("H1", h1)):
                ok = abs(hdr - want[0]) <= 0.5 and abs(first - want[1]) <= 0.5
                hits[h][0] += ok
                hits[h][1] += 1
            print(f"  page {n}: header {hdr:.2f} first {first:.2f} ({text}) last {last:.2f} ({ltext})")
    print("references A", ref.get("A"), "B", ref.get("B"))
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
