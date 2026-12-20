"""What Word writes for 디자인 > 페이지 색 (record 436).

Synthetic DOCX of compatibility mode 15 (paragraph "Alpha beta."), opened in Word's own hidden instance (DispatchEx,
alerts off). Each case sets the document's background fill as Word's macro recorder writes the ribbon's page colour, saves a
copy, and prints the `w:background` element, the settings' `w:displayBackgroundShape`, and the document's root head:

  rgb_yellow      standard colour 노랑: Background.Fill.ForeColor.RGB = FFFF00, Visible, Solid
  rgb_dark_red    standard colour 진한 빨강 (C00000)
  theme_accent1   theme colour 강조 1 (ObjectThemeColor msoThemeColorAccent1)
  theme_tint80    강조 1, 80 % lighter (TintAndShade 0.8)
  theme_shade50   강조 1, 50 % darker (TintAndShade -0.5)
  none            rgb_yellow, then 색 없음 (Fill.Visible = False)
  view_flag       rgb_yellow with the window's View.DisplayBackgrounds read before and after

Usage: python -I page_color_cases.py OUT_FOLDER
"""
import os
import re
import subprocess
import sys
import time
import zipfile

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
DOCUMENT = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    f'<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:t xml:space="preserve">Alpha beta.</w:t></w:r></w:p>'
    '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
    'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>'
)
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
MSO_THEME_ACCENT1 = 5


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


def synthetic(path):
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
        z.writestr("word/document.xml", DOCUMENT)


def report(path, label):
    with zipfile.ZipFile(path) as z:
        document = z.read("word/document.xml").decode("utf-8")
        settings = z.read("word/settings.xml").decode("utf-8")
    background = re.search(r"<w:background\b.*?(?:/>|</w:background>)", document, re.S)
    head = document[document.find("<w:document"): document.find("<w:body")]
    head = re.sub(r' xmlns:\w+="[^"]*"| mc:Ignorable="[^"]*"', "", head)
    flag = re.search(r"<w:displayBackgroundShape\b[^>]*/>", settings)
    order = re.findall(r"<w:(\w+)", settings[settings.find("<w:settings"):])[1:8]
    print(f"{label}: background={background.group(0) if background else None} head={head!r} displayBackgroundShape={flag.group(0) if flag else None} settings_head={order}")


def fill(doc, rgb=None, theme=None, tint=None):
    background = doc.Background.Fill
    if theme is not None:
        background.ForeColor.ObjectThemeColor = theme
        if tint is not None:
            background.ForeColor.TintAndShade = tint
    else:
        background.ForeColor.RGB = rgb
    background.Visible = -1
    background.Solid()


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
        start = os.path.join(out, "start.docx")
        synthetic(start)
        bgr = lambda hex_rgb: int(hex_rgb[4:6] + hex_rgb[2:4] + hex_rgb[0:2], 16)
        cases = [
            ("rgb_yellow", lambda d: fill(d, rgb=bgr("FFFF00"))),
            ("rgb_dark_red", lambda d: fill(d, rgb=bgr("C00000"))),
            ("theme_accent1", lambda d: fill(d, theme=MSO_THEME_ACCENT1)),
            ("theme_tint80", lambda d: fill(d, theme=MSO_THEME_ACCENT1, tint=0.8)),
            ("theme_shade50", lambda d: fill(d, theme=MSO_THEME_ACCENT1, tint=-0.5)),
        ]
        for name, change in cases:
            doc = retry(word.Documents.Open, start, False, False, False)
            change(doc)
            target = os.path.join(out, f"{name}.docx")
            retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            report(target, name)
        doc = retry(word.Documents.Open, os.path.join(out, "rgb_yellow.docx"), False, False, False)
        doc.Background.Fill.Visible = 0
        target = os.path.join(out, "none.docx")
        retry(doc.SaveAs2, target, 16)
        doc.Close(0)
        report(target, "none")
        doc = retry(word.Documents.Open, start, False, False, False)
        view = doc.ActiveWindow.View
        shown = view.DisplayBackgrounds
        fill(doc, rgb=bgr("FFFF00"))
        print(f"view_flag: DisplayBackgrounds before {shown} after {view.DisplayBackgrounds}")
        doc.Close(0)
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
