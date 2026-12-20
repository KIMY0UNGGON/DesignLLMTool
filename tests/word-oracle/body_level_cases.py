# -*- coding: utf-8 -*-
"""Word 16 with body-level elements the product read as opaque or refused (bug records 306, 309).

    python -I tests/word-oracle/body_level_cases.py run DIR

Found in the corpus: lo_core__tdf108849 has two `w:sectPr` directly in `w:body` before its last paragraph (the product refuses
to open it); lo_core__tdf108714 has `w:br` directly in `w:body`, in `w:tc` and in `w:p` outside a run (Word 4 pages, product 1).

Measured per case from Word's PDF: page count, page sizes (pt), page and baseline of each one-word line; and the XML Word writes
when it saves the case again (body children in order).

Section cases (page sizes are distinct so the PDF says which sectPr a page took: X 283.45 x 425.2, Y 425.2 x 283.45,
Z 708.65 x 283.45, default = Word's Letter 612 x 792):
  s_mid      A, sectPr X, B, sectPr Y (last)
  s_mid_end  A, sectPr X, B                     (no last sectPr)
  s_two      A(pPr sectPr Y), sectPr X, sectPr Z, B   (the corpus file)
Hypotheses:
  H1  a body-level sectPr that is not last is ignored: s_mid 1 page Y; s_mid_end 1 page default; s_two 2 pages Y, default
  H2  it ends a section like a paragraph's sectPr: s_mid 2 pages X, Y; s_mid_end 2 pages X, default; s_two 3 pages
  H3  the last body-level sectPr gives the last section wherever it is: s_mid_end 1 page X; s_two 2 pages Y, Z

Break cases (control = same paragraphs without the w:br):
  br_page    A, <w:br w:type="page"/>, B        H4: B on page 2 at A's baseline (a page break, no line of its own)
  br_text    A, <w:br/> (textWrapping), B       H5: takes no room (B's offset 0)   H5': one empty line (offset 1 line)
  br_cell    cell: <w:br/>, <w:br/>, A          H6: takes no room                  H6': lines
  br_para    A, then a paragraph <w:br/><w:r>B</w:r> (w:br outside a run)  H7: ignored (B's offset 0)  H7': a line break
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
X = '<w:sectPr><w:pgSz w:w="5669" w:h="8504"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720" w:header="360" w:footer="360" w:gutter="0"/></w:sectPr>'
Y = '<w:sectPr><w:pgSz w:w="8504" w:h="5669" w:orient="landscape"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720" w:header="360" w:footer="360" w:gutter="0"/></w:sectPr>'
Z = '<w:sectPr><w:pgSz w:w="14173" w:h="5669" w:orient="landscape"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720" w:header="360" w:footer="360" w:gutter="0"/></w:sectPr>'
LAST = '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>'


def para(text, ppr=""):
    return f'<w:p>{ppr}<w:r><w:t>{text}</w:t></w:r></w:p>'


CELL = '<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>'
CASES = {
    "s_mid": para("A") + X + para("B") + Y,
    "s_mid_end": para("A") + X + para("B"),
    "s_two": para("A", "<w:pPr>" + Y + "</w:pPr>") + X + Z + para("B"),
    "br_page": para("A") + '<w:br w:type="page"/>' + para("B") + LAST,
    "br_page_ctrl": para("A") + para("B") + LAST,
    "br_text": para("A") + "<w:br/>" + para("B") + LAST,
    "br_text_ctrl": para("A") + para("B") + LAST,
    "br_cell": CELL.format("<w:br/><w:br/>" + para("A")) + para("B") + LAST,
    "br_cell_ctrl": CELL.format(para("A")) + para("B") + LAST,
    "br_para": para("A") + "<w:p><w:br/><w:r><w:t>B</w:t></w:r></w:p>" + para("C") + LAST,
    "br_para_ctrl": para("A") + para("B") + para("C") + LAST,
}


def write(path, body):
    styles = (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:eastAsia="Arial"/>'
              '<w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
              '</w:pPrDefault></w:docDefaults></w:styles>')
    document = HEAD + f'<w:document {W_NS}><w:body>{body}</w:body></w:document>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>',
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>',
        "word/document.xml": document,
        "word/styles.xml": styles,
    }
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
        for cid, body in CASES.items():
            path = os.path.abspath(os.path.join(directory, f"bl_{cid}.docx"))
            write(path, body)
            doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
                JB.retry(doc.SaveAs2, FileName=path[:-5] + "_saved.docx", FileFormat=16, AddToRecentFiles=False)
            finally:
                JB.retry(doc.Close, SaveChanges=0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


def lines(pdf):
    """Page sizes and (page, baseline) of each one-word line in Word's PDF, by its text."""
    import pymupdf
    out, sizes = {}, []
    with pymupdf.open(pdf) as d:
        for number, page in enumerate(d, 1):
            sizes.append((round(page.rect.width, 2), round(page.rect.height, 2)))
            for b in page.get_text("rawdict")["blocks"]:
                for ln in b.get("lines", []):
                    text = "".join(ch["c"] for s in ln["spans"] for ch in s["chars"]).strip()
                    if text:
                        out.setdefault(text, (number, round(ln["spans"][0]["chars"][0]["origin"][1], 2)))
    return sizes, out


def saved_body(path):
    import re
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
    body = xml[xml.index("<w:body>") + 8:xml.rindex("</w:body>")]
    return re.sub(r' w:rsid\w*="[^"]*"', "", body)


def score(directory):
    for cid in CASES:
        sizes, got = lines(os.path.join(directory, f"bl_{cid}.pdf"))
        print(f"{cid:13} pages {len(sizes)} sizes {sizes} lines {got}")
        print(f"{'':13} saved {saved_body(os.path.join(directory, f'bl_{cid}_saved.docx'))[:700]}")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "run":
        export(sys.argv[2])
        score(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "score":
        score(sys.argv[2])
    else:
        print(__doc__)
