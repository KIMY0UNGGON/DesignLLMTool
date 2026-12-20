"""What Word writes for References > Insert Caption (record 432).

Builds a synthetic DOCX (paragraph "Alpha beta.", paragraph "Pic" holding a small inline picture added through Word, a 2x2
table, paragraph "End."), opens it in Word's own hidden instance (DispatchEx, alerts off), runs Selection.InsertCaption,
saves a copy and prints the paragraphs Word wrote and its caption style. Cases, one variable each:

  caret     label Figure (this Word's figure label), below, caret at the end of "Alpha beta." (no object selected)
  mid       the same with the caret inside "Alpha" (Al|pha)
  pic       the picture selected, label 그림, below
  picabove  the picture selected, label 그림, above
  tbl       caret in the first cell, label 표, above
  tblbelow  caret in the first cell, label 표, below
  order     a caption on the picture, then one on "Alpha beta." before it: are the numbers renumbered?
  title     the picture, label 그림, title ": 설명"
  exclude   the picture, label 그림, label excluded

Usage: python -I caption_cases.py OUT_FOLDER
"""
import os
import re
import struct
import subprocess
import sys
import time
import zipfile
import zlib

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
CELL = '<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:tc>'
DOCUMENT = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    f'<w:document xmlns:w="{W}"><w:body>'
    '<w:p><w:r><w:t>Alpha beta.</w:t></w:r></w:p>'
    '<w:p><w:r><w:t>Pic</w:t></w:r></w:p>'
    '<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>'
    + "<w:tr>" + CELL.format("a") + CELL.format("b") + "</w:tr><w:tr>" + CELL.format("c") + CELL.format("d") + "</w:tr></w:tbl>"
    + '<w:p><w:r><w:t>End.</w:t></w:r></w:p>'
    '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
    'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>'
)
STYLES = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    f'<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>'
    '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>'
)
CONTENT_TYPES = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="xml" ContentType="application/xml"/>'
    '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
    '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
    '</Types>'
)
ROOT_RELS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
    '</Relationships>'
)
DOC_RELS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
    '</Relationships>'
)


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
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", CONTENT_TYPES)
        z.writestr("_rels/.rels", ROOT_RELS)
        z.writestr("word/_rels/document.xml.rels", DOC_RELS)
        z.writestr("word/styles.xml", STYLES)
        z.writestr("word/document.xml", DOCUMENT)


def body(path):
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
    xml = re.sub(r' w:rsid\w*="[0-9A-F]+"', "", xml)
    return re.findall(r"<w:p[ >].*?</w:p>|<w:tbl>|</w:tbl>", xml[xml.find("<w:body>"):])


def png(path):
    """A 16x16 grey PNG."""
    raw = b"".join(b"\x00" + b"\x80" * 16 for _ in range(16))
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 16, 16, 8, 0, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def caption_style(path):
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/styles.xml").decode("utf-8")
    return re.findall(r'<w:style [^>]*>(?:(?!</w:style>).)*<w:name w:val="caption"/>.*?</w:style>', xml)


def main():
    out = os.path.abspath(sys.argv[1])
    os.makedirs(out, exist_ok=True)
    picture = os.path.join(out, "grey.png")
    png(picture)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    try:
        print("caption labels:", [word.CaptionLabels(i).Name for i in range(1, word.CaptionLabels.Count + 1)])
        for case in ("caret", "mid", "pic", "picabove", "tbl", "tblbelow", "order", "title", "exclude"):
            source = os.path.join(out, f"in_{case}.docx")
            synthetic(source)
            doc = retry(word.Documents.Open, source, False, False, False)
            pic_para = doc.Paragraphs(2).Range
            retry(lambda: doc.InlineShapes.AddPicture(picture, False, True, doc.Range(pic_para.End - 1, pic_para.End - 1)))
            if case == "caret":
                end = doc.Paragraphs(1).Range.End - 1
                doc.Range(end, end).Select()
            elif case == "mid":
                doc.Range(2, 2).Select()
            elif case in ("pic", "picabove", "title", "exclude", "order"):
                doc.InlineShapes(1).Select()
            elif case in ("tbl", "tblbelow"):
                doc.Tables(1).Cell(1, 1).Range.Select()
                word.Selection.Collapse(1)
            if case == "pic" and doc is not None:
                try:
                    dialog = word.Dialogs(357)  # wdDialogInsertCaption, read without showing it
                    print("caption dialog defaults:", {k: getattr(dialog, k, None) for k in ("Label", "Position", "ExcludeLabel")})
                except Exception as error:  # noqa: BLE001
                    print("caption dialog unreadable:", error)
            label = "표" if case.startswith("tbl") else "Figure"  # this Word lists Figure, 표, 수식
            position = 0 if case in ("picabove", "tbl") else 1
            title = ": 설명" if case == "title" else ""
            retry(lambda: word.Selection.InsertCaption(label, title, "", position, case == "exclude"))
            if case == "order":
                end = doc.Paragraphs(1).Range.End - 1
                doc.Range(end, end).Select()
                retry(lambda: word.Selection.InsertCaption("Figure", "", "", 1, False))
            fields = [(doc.Fields(i).Code.Text, doc.Fields(i).Result.Text) for i in range(1, doc.Fields.Count + 1)]
            paragraphs = [(doc.Paragraphs(i).Range.Text, doc.Paragraphs(i).Style.NameLocal) for i in range(1, doc.Paragraphs.Count + 1)]
            target = os.path.join(out, f"word_{case}.docx")
            retry(doc.SaveAs2, target, 16)
            print(f"{case}: fields={fields}")
            print("   paragraphs:", paragraphs)
            doc.Close(0)
            for p in body(target):
                if "drawing" in p:
                    p = re.sub(r"<w:drawing>.*?</w:drawing>", "<w:drawing>…</w:drawing>", p)
                print("  ", p)
            if case == "caret":
                print("   style:", caption_style(target))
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
