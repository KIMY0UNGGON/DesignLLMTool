"""Word oracle: a framed paragraph (`w:framePr`) in a header or footer (record 374).

complex0/complex2010 page 4: the header holds a framed paragraph (`w:framePr w:w="4320" w:h="1440" w:hSpace="187" w:wrap="auto"
w:vAnchor="text" w:hAnchor="page" w:x="2881" w:y="30"`). Word draws it at x=162 in five lines of Arial 8 and starts the body
15 pt lower than the product, which lays the frame out as an ordinary paragraph of the header. These synthetic cases change one
thing at a time and read every line from Word's PDF.

Hypotheses (written before measuring):
  F0  (product) a framed paragraph is an ordinary paragraph of the header's flow.
  F1  Word takes the framed paragraph out of the header's flow: the next paragraph starts where it would have started.
  F2  the frame sits at hAnchor + x (page/margin) and, with vAnchor="text", at the top of its place in the flow + y; its text
      starts at the frame's left edge + its left indent, in a frame `w` wide.
  F3  `h` without `hRule` is a least height; `hRule="exact"` an exact one; no `h` makes the frame as tall as its text.
  F4  header text after the frame does not wrap around it (complex0: the "____" line runs under the frame text).
  F5  the body starts below the frame's bottom when that is lower than the header's flow (complex0: 125.5 pt, frame top + 72).
  F6  a frame anchored to the page (vAnchor="page") does not move the body (complex0 header1: a frame at y=504 pt).

Usage (Windows, Word installed; python -I):
  header_frame_cases.py run DIR [CASE...]   write the cases, open each in a new Word, export a PDF and read its lines
  header_frame_cases.py show DIR            print the lines of each case
"""
import json
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
WORDS = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon".split()
PG = ('<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" '
      'w:footer="720" w:gutter="0"/>')
FRAME = 'w:w="4320" w:h="1440" w:hSpace="187" w:wrap="auto" w:vAnchor="text" w:hAnchor="page" w:x="2881" w:y="30"'
PAGE_NUMBER = 'w:wrap="around" w:vAnchor="text" w:hAnchor="margin" w:xAlign="center" w:y="1"'

# case id -> (header frame attributes or None, footer frame attributes or None, where the frame goes, compat mode)
CASES = {
    "base": (FRAME, None, "header", 15),
    "c12": (FRAME, None, "header", None),
    "around": (FRAME.replace('"auto"', '"around"'), None, "header", 15),
    "exact": (FRAME + ' w:hRule="exact"', None, "header", 15),
    "noh": (FRAME.replace(' w:h="1440"', ""), None, "header", 15),
    "short": (FRAME.replace('w:h="1440"', 'w:h="360"'), None, "header", 15),
    "notbeside": (FRAME.replace('"auto"', '"notBeside"'), None, "header", 15),
    "page": (FRAME.replace('w:vAnchor="text"', 'w:vAnchor="page"').replace('w:y="30"', 'w:y="2160"'), None, "header", 15),
    "margin": (FRAME.replace('w:vAnchor="text"', 'w:vAnchor="margin"'), None, "header", 15),
    "body": (FRAME, None, "body", 15),
    "foot": (None, PAGE_NUMBER, "footer", 15),
    "foot_tall": (None, FRAME, "footer", 15),
    # Round 2, after F5 failed (the body starts below the header's flow and wraps around the frame; mode 12 keeps the header's
    # text from wrapping and puts body lines on one side only): a table under the frame, mode 14, and frames that leave the
    # left or the right side wider in mode 12.
    "tbl15": (FRAME, None, "table", 15),
    "tbl12": (FRAME, None, "table", None),
    "c14": (FRAME, None, "header", 14),
    "c12_x3600": (FRAME.replace('w:x="2881"', 'w:x="3600"'), None, "header", None),
    "c12_x4320": (FRAME.replace('w:x="2881"', 'w:x="4320"'), None, "header", None),
    "x4320": (FRAME.replace('w:x="2881"', 'w:x="4320"'), None, "header", 15),
    # Round 3: mode 12 left the 44.6 pt side empty and used 80.6 pt; these leave 54, 63 and 72 pt on the left.
    "c12_x3067": (FRAME.replace('w:x="2881"', 'w:x="3067"'), None, "header", None),
    "c12_x3247": (FRAME.replace('w:x="2881"', 'w:x="3247"'), None, "header", None),
    "c12_x3427": (FRAME.replace('w:x="2881"', 'w:x="3427"'), None, "header", None),
    # Round 4: 72 pt stayed empty, 80.6 pt was used; 74 and 77 pt.
    "c12_x3467": (FRAME.replace('w:x="2881"', 'w:x="3467"'), None, "header", None),
    "c12_x3527": (FRAME.replace('w:x="2881"', 'w:x="3527"'), None, "header", None),
    # Round 5: the first row of `tbl12` starts 0.57 pt below the frame with a 0.5 pt top border; no border, a 3 pt one, and no
    # table at the top of the page (no frame) for the reference.
    "tbl12_nob": (FRAME, None, "table_nob", None),
    "tbl12_b24": (FRAME, None, "table_b24", None),
    "tbl12_noframe": (FRAME, None, "table_noframe", None),
    "tbl15_nob": (FRAME, None, "table_nob", 15),
}


def text(prefix, words, start=0):
    return prefix + " " + " ".join(WORDS[(start + k) % len(WORDS)] for k in range(words))


def run(t, rpr=""):
    return f'<w:r>{f"<w:rPr>{rpr}</w:rPr>" if rpr else ""}<w:t xml:space="preserve">{t}</w:t></w:r>'


def para(t, rpr="", ppr=""):
    return f'<w:p>{f"<w:pPr>{ppr}</w:pPr>" if ppr else ""}{run(t, rpr) if t else ""}</w:p>'


SMALL = '<w:sz w:val="16"/><w:szCs w:val="16"/>'
BOLD14 = '<w:b/><w:sz w:val="28"/><w:szCs w:val="28"/>'


def framed(attrs, t):
    return para(t, SMALL, f'<w:framePr {attrs}/><w:ind w:left="360"/><w:rPr>{SMALL}</w:rPr>')


def header_xml(attrs):
    body = (para("HT title of the header", BOLD14) + framed(attrs, text("FR", 34)) + para(text("HP", 14, 3))
            + para("HE end of the header"))
    return HEAD + f"<w:hdr {W_NS}>{body}</w:hdr>"


def footer_xml(attrs):
    if attrs == PAGE_NUMBER:
        body = framed(attrs, "FN 7") + para("FE end of the footer")
    else:
        body = framed(attrs, text("FR", 34)) + para("FE end of the footer")
    return HEAD + f"<w:ftr {W_NS}>{body}</w:ftr>"


def document_xml(cid):
    attrs, _, where, _ = CASES[cid]
    paras = []
    if where == "body":
        paras += [para("BT title of the body", BOLD14), framed(attrs, text("FR", 34)), para(text("BP", 14, 3))]
    if where.startswith("table"):
        cell = lambda t: f'<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>{para(t)}</w:tc>'
        rows = "".join(f"<w:tr>{cell(f'T{r}A cell')}{cell(f'T{r}B cell')}</w:tr>" for r in range(1, 4))
        size = {"table_nob": None, "table_b24": 24}.get(where, 4)
        borders = (f'<w:tblBorders><w:top w:val="single" w:sz="{size}"/><w:bottom w:val="single" w:sz="{size}"/></w:tblBorders>'
                   if size else "")
        paras.append(f'<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/>{borders}</w:tblPr><w:tblGrid><w:gridCol w:w="2000"/>'
                     f'<w:gridCol w:w="2000"/></w:tblGrid>{rows}</w:tbl>')
    paras += [para(f"B{k:02d} " + " ".join(WORDS[k % 7:k % 7 + 4])) for k in range(1, 61)]
    refs = ""
    if where in ("header", "table", "table_nob", "table_b24"):
        refs = '<w:headerReference w:type="default" r:id="rIdH"/>'
    elif where == "footer":
        refs = '<w:footerReference w:type="default" r:id="rIdF"/>'
    return HEAD + f'<w:document {W_NS}><w:body>{"".join(paras)}<w:sectPr>{refs}{PG}<w:cols w:space="720"/></w:sectPr></w:body></w:document>'


def write(path, cid):
    header, footer, where, compat = CASES[cid]
    styles = (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:eastAsia="Arial" '
              'w:cs="Arial"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>'
              '<w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    setting = (f'<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{compat}"/>'
               if compat else "")
    settings = HEAD + f"<w:settings {W_NS}><w:compat>{setting}</w:compat></w:settings>"
    ct = "application/vnd.openxmlformats-officedocument.wordprocessingml"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        f'<Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/>'
        f'<Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/>'
        f'<Override PartName="/word/header1.xml" ContentType="{ct}.header+xml"/>'
        f'<Override PartName="/word/footer1.xml" ContentType="{ct}.footer+xml"/></Types>',
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        f'Type="{rel}/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/>'
        f'<Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/>'
        f'<Relationship Id="rIdH" Type="{rel}/header" Target="header1.xml"/>'
        f'<Relationship Id="rIdF" Type="{rel}/footer" Target="footer1.xml"/></Relationships>',
        "word/document.xml": document_xml(cid),
        "word/styles.xml": styles,
        "word/settings.xml": settings,
        "word/header1.xml": header_xml(header or FRAME),
        "word/footer1.xml": footer_xml(footer or PAGE_NUMBER),
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


def pdf_lines(pdf):
    """Every text line of the PDF's first page: (x0, x1, top, bottom, baseline, size, text)."""
    import pymupdf
    page = pymupdf.open(pdf)[0]
    out = []
    for block in page.get_text("dict")["blocks"]:
        for line in block.get("lines", []):
            spans = [s for s in line["spans"] if s["text"].strip()]
            if not spans:
                continue
            x0, top, x1, bottom = line["bbox"]
            out.append([round(x0, 2), round(x1, 2), round(top, 2), round(bottom, 2), round(spans[0]["origin"][1], 2),
                        round(spans[0]["size"], 1), "".join(s["text"] for s in line["spans"])[:40]])
    return sorted(out, key=lambda r: (r[4], r[0]))


def run_cases(directory, only=None):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    out_path = os.path.join(directory, "result.json")
    results = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}
    pythoncom.CoInitialize()
    try:
        for cid in CASES:
            if only and cid not in only:
                continue
            path = os.path.abspath(os.path.join(directory, f"hf_{cid}.docx"))
            write(path, cid)
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
                try:
                    JB.retry(doc.Repaginate)
                    JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
                finally:
                    JB.retry(doc.Close, SaveChanges=0)
            finally:
                word.Quit(0)
            results[cid] = pdf_lines(path[:-5] + ".pdf")
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=0)
    finally:
        pythoncom.CoUninitialize()


def show(directory):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for cid, lines in results.items():
        print("==", cid)
        for x0, x1, top, bottom, base, size, t in lines:
            if t[:1] in "HF" or t.startswith(("B01", "BT", "BP", "T")) or t == lines[-1][6] or base > 700:
                print(f"  x{x0:6.2f}-{x1:6.2f} top {top:6.2f} base {base:6.2f} {size:4.1f} {t[:28]}")


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
