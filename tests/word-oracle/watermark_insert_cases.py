"""What Word writes for a text watermark (디자인 > 워터마크) and for 워터마크 제거 (record 435).

Synthetic DOCX of compatibility mode 15 (paragraphs "Alpha beta." and "End."), opened in Word's own hidden instance
(DispatchEx, alerts off). Cases:

  gallery       the Watermarks building blocks Word offers (name, category) and the header part Word writes when the first
                one is inserted in the first section's header (a document without a header)
  entries       each building block in a header of its own: its `v:shape` (size, rotation, string)
  header_text   the first building block at the start of a header that has text ("Two")
  custom        the steps Word's macro recorder writes for 사용자 지정 워터마크 (text "초안", AddTextEffect, silver, 50 %
                transparent, 315 degrees, centred on the margins) in a document without a header
  remove        CommandBars.ExecuteMso("WatermarkRemove") on the gallery and custom documents: the header parts after it
  two_sections  a document of two sections whose second section has a header of its own with text "Two": the first building
                block in the first section's header, then WatermarkRemove

The gallery itself and the custom watermark dialog cannot be run in a hidden Word; which headers the gallery fills is not
measured here.

Usage: python -I watermark_insert_cases.py OUT_FOLDER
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
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
SECT = ('<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
        'w:header="720" w:footer="720" w:gutter="0"/>')
ONE = f'<w:p><w:r><w:t xml:space="preserve">Alpha beta.</w:t></w:r></w:p><w:p><w:r><w:t>End.</w:t></w:r></w:p><w:sectPr>{SECT}</w:sectPr>'
TWO = (f'<w:p><w:r><w:t>First.</w:t></w:r></w:p><w:p><w:pPr><w:sectPr>{SECT}</w:sectPr></w:pPr></w:p>'
       f'<w:p><w:r><w:t>Second.</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdH2"/>{SECT}</w:sectPr>')
HEADER = (f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n<w:hdr xmlns:w="{W}" xmlns:r="{R}">'
          '<w:p><w:r><w:t>Two</w:t></w:r></w:p></w:hdr>')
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
WD_SEEK_MAIN = 0
WD_SEEK_PRIMARY_HEADER = 1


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


def synthetic(path, body, header):
    types = ('<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
             '<Default Extension="xml" ContentType="application/xml"/>'
             '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
             '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
             '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>')
    rels = ('<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
            '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>')
    if header:
        types += '<Override PartName="/word/header2.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/>'
        rels += '<Relationship Id="rIdH2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header2.xml"/>'
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{types}</Types>')
        z.writestr("_rels/.rels", '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>')
        z.writestr("word/styles.xml", STYLES)
        z.writestr("word/settings.xml", SETTINGS)
        z.writestr("word/document.xml", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>')
        if header:
            z.writestr("word/header2.xml", HEADER)


def clean(xml):
    return re.sub(r' w14:\w+="[^"]*"| w:rsid\w*="[^"]*"| xmlns:\w+="[^"]*"| mc:Ignorable="[^"]*"', "", xml)


def dump(path, label):
    with zipfile.ZipFile(path) as z:
        names = sorted(n for n in z.namelist() if re.match(r"word/(header|footer)\d*\.xml$", n))
        document = z.read("word/document.xml").decode("utf-8")
        print(f"--- {label}: sectPr {[clean(s) for s in re.findall(r'<w:sectPr.*?</w:sectPr>', document, re.S)]}")
        for name in names:
            xml = z.read(name).decode("utf-8")
            body = xml[xml.find(">", xml.find("<w:hdr") if "<w:hdr" in xml else xml.find("<w:ftr")) + 1:]
            print(f"  {name}: {clean(body)}")


def watermark_entries(word):
    retry(word.Templates.LoadBuildingBlocks)
    found = []
    for template in word.Templates:
        try:
            entries = template.BuildingBlockEntries
            count = entries.Count
        except pythoncom.com_error:
            continue
        for index in range(1, count + 1):
            entry = entries.Item(index)
            kind = entry.Type.Name
            if "atermark" in kind or "워터마크" in kind:
                found.append((template.Name, entry.Name, entry.Category.Name, entry))
    return found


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
        entries = watermark_entries(word)
        for template, name, category, entry in entries:
            print(f"entry {template} / {category} / {name!r}")
        first = entries[0][3] if entries else None

        # gallery: the first entry in the first section's primary header.
        one = os.path.join(out, "one_in.docx")
        synthetic(one, ONE, False)
        two = os.path.join(out, "two_in.docx")
        doc = retry(word.Documents.Open, one, False, False, False)
        header = doc.Sections(1).Headers(1).Range
        if first is not None:
            retry(first.Insert, header, True)
        gallery = os.path.join(out, "gallery.docx")
        retry(doc.SaveAs2, gallery, 16)
        doc.Close(0)
        dump(gallery, f"gallery {entries[0][1] if entries else None}")

        # entries: each gallery entry in a header of its own; its shape and text path.
        for _, name, _, entry in entries:
            doc = retry(word.Documents.Open, one, False, False, False)
            retry(entry.Insert, doc.Sections(1).Headers(1).Range, True)
            target = os.path.join(out, "entry.docx")
            retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            with zipfile.ZipFile(target) as z:
                xml = "".join(z.read(n).decode("utf-8") for n in z.namelist() if re.match(r"word/header\d*\.xml$", n))
            shape = re.search(r"<v:shape .*?</v:shape>", xml, re.S)
            print(f"entry {name!r}: {clean(shape.group(0)) if shape else None}")

        # header_text: the first entry at the start of a header that has text ("Two").
        header_doc = os.path.join(out, "header_in.docx")
        synthetic(header_doc, ONE.replace("<w:sectPr>", '<w:sectPr><w:headerReference w:type="default" r:id="rIdH2"/>'), True)
        doc = retry(word.Documents.Open, header_doc, False, False, False)
        start = doc.Sections(1).Headers(1).Range
        start.Collapse(1)
        if first is not None:
            retry(first.Insert, start, True)
        target = os.path.join(out, "header_text.docx")
        retry(doc.SaveAs2, target, 16)
        doc.Close(0)
        dump(target, "header_text")

        # custom: the macro recorder's steps for a custom text watermark.
        doc = retry(word.Documents.Open, one, False, False, False)
        shapes = doc.Sections(1).Headers(1).Shapes
        shape = retry(shapes.AddTextEffect, 0, "초안", "맑은 고딕", 1, False, False, 0, 0)
        shape.Name = "PowerPlusWaterMarkObject1"
        shape.TextEffect.NormalizedHeight = False
        shape.Line.Visible = False
        shape.Fill.Visible = True
        shape.Fill.Solid()
        shape.Fill.ForeColor.RGB = 0xC0C0C0
        shape.Fill.Transparency = 0.5
        shape.Rotation = 315
        shape.LockAspectRatio = True
        shape.WrapFormat.AllowOverlap = True
        shape.WrapFormat.Side = 3
        shape.WrapFormat.Type = 3
        shape.RelativeHorizontalPosition = 0
        shape.RelativeVerticalPosition = 0
        shape.Left = -999995
        shape.Top = -999995
        custom = os.path.join(out, "custom.docx")
        retry(doc.SaveAs2, custom, 16)
        doc.Close(0)
        dump(custom, "custom")

        # remove: Word's own command on the gallery document.
        for source, label in ((gallery, "remove_gallery"), (custom, "remove_custom")):
            doc = retry(word.Documents.Open, source, False, False, False)
            try:
                retry(word.CommandBars.ExecuteMso, "WatermarkRemove")
                note = "ran"
            except pythoncom.com_error as error:
                note = f"failed {error.hresult}"
            target = os.path.join(out, f"{label}.docx")
            retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            dump(target, f"{label} ({note})")

        # two sections: the first entry in each header Word has, then WatermarkRemove.
        two = os.path.join(out, "two_in.docx")
        synthetic(two, TWO, True)
        doc = retry(word.Documents.Open, two, False, False, False)
        for index in (1, 2):
            print(f"two: section {index} header linked {doc.Sections(index).Headers(1).LinkToPrevious} exists {doc.Sections(index).Headers(1).Exists}")
        if first is not None:
            retry(first.Insert, doc.Sections(1).Headers(1).Range, True)
        target = os.path.join(out, "two_gallery_first.docx")
        retry(doc.SaveAs2, target, 16)
        try:
            retry(word.CommandBars.ExecuteMso, "WatermarkRemove")
            note = "ran"
        except pythoncom.com_error as error:
            note = f"failed {error.hresult}"
        removed = os.path.join(out, "two_removed.docx")
        retry(doc.SaveAs2, removed, 16)
        doc.Close(0)
        dump(target, "two_gallery_first")
        dump(removed, f"two_removed ({note})")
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
