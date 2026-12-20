"""What Word writes and draws for 디자인 > 페이지 테두리 (record 437).

Synthetic DOCX of compatibility mode 15 (A4, 1 in margins, paragraph "Alpha beta."), opened in Word's own hidden instance
(DispatchEx, alerts off). Each case sets the first section's page borders through `Section.Borders` (as the macro recorder
writes the 테두리 및 음영 > 페이지 테두리 dialog), saves a copy and exports a PDF, and prints the `w:pgBorders` element of each
`w:sectPr` with its place among the `w:sectPr` children, and every line and rectangle Word drew on page 1 (pt, from the top
left corner):

  box_default     Borders.Enable = True (상자, the dialog's first style)
  box_double      상자, double, 1.5 pt (OutsideLineWidth wdLineWidth150pt), red
  box_thick       상자, single, 3 pt (wdLineWidth300pt): where the line's width goes
  box_text        상자, measured from the text (DistanceFrom = wdBorderDistanceFromText)
  box_space       상자, from the page edge, DistanceFromTop/Left/Bottom/Right = 10/20/15/5 pt
  none            box_default, then Enable = False
  two_sections    two sections, Enable on the first section only

Usage: python -I page_border_cases.py OUT_FOLDER
"""
import os
import re
import subprocess
import sys
import time
import zipfile

import pymupdf
import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
SECT = ('<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
        'w:header="720" w:footer="720" w:gutter="0"/>')
ONE = f'<w:p><w:r><w:t xml:space="preserve">Alpha beta.</w:t></w:r></w:p><w:sectPr>{SECT}</w:sectPr>'
TWO = (f'<w:p><w:r><w:t>First.</w:t></w:r></w:p><w:p><w:pPr><w:sectPr>{SECT}</w:sectPr></w:pPr></w:p>'
       f'<w:p><w:r><w:t>Second.</w:t></w:r></w:p><w:sectPr>{SECT}</w:sectPr>')
STYLES = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    f'<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>'
    '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>'
)
SETTINGS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    f'<w:settings xmlns:w="{W}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
    'w:val="15"/></w:compat></w:settings>'
)
WD_LINE_STYLE_DOUBLE = 7
WD_LINE_WIDTH_150 = 12
WD_LINE_WIDTH_300 = 24
WD_COLOR_RED = 255
WD_FROM_TEXT = 0


def word_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq WINWORD.EXE", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(line.split('","')[1]) for line in out.splitlines() if line.startswith('"WINWORD')}


def retry(call, *args):
    for _ in range(100):
        try:
            return call(*args)
        except pythoncom.com_error as error:
            if error.hresult != RPC_E_CALL_REJECTED:
                raise
            time.sleep(0.1)
    raise RuntimeError("Word kept rejecting the call")


def synthetic(path, body):
    types = ('<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
             '<Default Extension="xml" ContentType="application/xml"/>'
             '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
             '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
             '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>')
    rels = ('<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
            '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{types}</Types>')
        z.writestr("_rels/.rels", '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>')
        z.writestr("word/styles.xml", STYLES)
        z.writestr("word/settings.xml", SETTINGS)
        z.writestr("word/document.xml", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>')


def report(path, pdf, label):
    with zipfile.ZipFile(path) as z:
        document = z.read("word/document.xml").decode("utf-8")
    sects = re.findall(r"<w:sectPr\b.*?</w:sectPr>", document, re.S)
    for index, sect in enumerate(sects):
        borders = re.search(r"<w:pgBorders\b.*?(?:</w:pgBorders>|/>)", sect, re.S)
        children = re.findall(r"<w:(\w+)", sect)[1:]
        top = [c for c in children if c not in ("top", "left", "bottom", "right")]
        print(f"{label} sect{index}: {re.sub(r' w:rsid[A-Za-z]*=\"[^\"]*\"', '', borders.group(0)) if borders else None} children={top}")
    if pdf:
        page = pymupdf.open(pdf)[0]
        shapes = []
        for drawing in page.get_drawings():
            for item in drawing["items"]:
                if item[0] == "re":
                    r = item[1]
                    shapes.append(("re", round(r.x0, 2), round(r.y0, 2), round(r.x1, 2), round(r.y1, 2), drawing.get("fill"), drawing.get("width")))
                elif item[0] == "l":
                    a, b = item[1], item[2]
                    shapes.append(("l", round(a.x, 2), round(a.y, 2), round(b.x, 2), round(b.y, 2), drawing.get("color"), drawing.get("width")))
        print(f"{label} drawn ({round(page.rect.width, 2)} x {round(page.rect.height, 2)}): {shapes}")


def main():
    out = os.path.abspath(sys.argv[1])
    os.makedirs(out, exist_ok=True)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    try:
        one = os.path.join(out, "one.docx")
        synthetic(one, ONE)
        two = os.path.join(out, "two.docx")
        synthetic(two, TWO)

        def box(doc, style=None, width=None, color=None, from_text=False, spaces=None):
            borders = doc.Sections(1).Borders
            borders.Enable = True
            if style is not None:
                borders.OutsideLineStyle = style
            if width is not None:
                borders.OutsideLineWidth = width
            if color is not None:
                borders.OutsideColor = color
            if from_text:
                borders.DistanceFrom = WD_FROM_TEXT
            if spaces:
                borders.DistanceFromTop, borders.DistanceFromLeft, borders.DistanceFromBottom, borders.DistanceFromRight = spaces

        cases = [
            ("box_default", one, lambda d: box(d)),
            ("box_double", one, lambda d: box(d, WD_LINE_STYLE_DOUBLE, WD_LINE_WIDTH_150, WD_COLOR_RED)),
            ("box_thick", one, lambda d: box(d, None, WD_LINE_WIDTH_300)),
            ("box_text", one, lambda d: box(d, from_text=True)),
            ("box_space", one, lambda d: box(d, spaces=(10, 20, 15, 5))),
            ("two_sections", two, lambda d: box(d)),
        ]
        for name, source, change in cases:
            doc = retry(word.Documents.Open, source, False, False, False)
            change(doc)
            target = os.path.join(out, f"{name}.docx")
            pdf = os.path.join(out, f"{name}.pdf")
            retry(doc.SaveAs2, target, 16)
            retry(doc.ExportAsFixedFormat, pdf, 17)
            doc.Close(0)
            report(target, pdf, name)
        doc = retry(word.Documents.Open, os.path.join(out, "box_default.docx"), False, False, False)
        doc.Sections(1).Borders.Enable = False
        target = os.path.join(out, "none.docx")
        retry(doc.SaveAs2, target, 16)
        doc.Close(0)
        report(target, None, "none")
    finally:
        try:
            word.Quit(0)
        except Exception:  # noqa: BLE001
            if pid:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        pythoncom.CoUninitialize()
        if pid and pid in word_pids():
            subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)


if __name__ == "__main__":
    sys.exit(main())
