"""What Word writes when a copy that holds a link, an inline picture, a bookmark or bold text is pasted, in a paragraph and in a table cell (record 395).

Synthetic documents only, made in Word's own hidden instance (DispatchEx); only that instance is closed (its PID is killed if
Quit fails). The paste is `Range.FormattedText = source.FormattedText` (the clipboard is not used). Each case is saved as DOCX to a temporary folder and the `w:body` of
`word/document.xml` is printed, less the `w:rsid*` / `w14:*Id` attributes, `w:lang` and `w:proofErr`.

Usage: python -I paragraph_copy_objects.py OUT_DIR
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


def png(path):
    """A 2x2 red PNG."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    raw = b"".join(b"\x00" + b"\xff\x00\x00" * 2 for _ in range(2))
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(data)


def body_of(path):
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
    body = xml[xml.index("<w:body>") + 8: xml.index("<w:sectPr")]
    body = re.sub(r' (w:rsid\w*|w14:paraId|w14:textId)="[^"]*"', "", body)
    body = re.sub(r"<w:lang [^>]*/>|<w:proofErr [^>]*/>", "", body)
    body = re.sub(r"<w:rPr></w:rPr>", "", body)
    # Pictures: keep the run, shorten the drawing.
    body = re.sub(r"<w:drawing>.*?<wp:docPr id=\"(\d+)\".*?</w:drawing>", r"<drawing docPr=\1/>", body, flags=re.S)
    return body


NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
      'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
      'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
      'xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"')


def write_docx(path, body, picture):
    """A minimal package: `body` in `word/document.xml`, a link relationship `rIdL` and a picture relationship `rIdP`."""
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("[Content_Types].xml", '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
                   '<Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" '
                   'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>')
        z.writestr("_rels/.rels", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rIdL" Type="{rel}/hyperlink" Target="http://example.com/" TargetMode="External"/>'
                   f'<Relationship Id="rIdP" Type="{rel}/image" Target="media/red.png"/></Relationships>')
        z.writestr("word/document.xml", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>{body}'
                   '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>')
        with open(picture, "rb") as f:
            z.writestr("word/media/red.png", f.read())



def main():
    out_dir = os.path.abspath(sys.argv[1])
    os.makedirs(out_dir, exist_ok=True)
    picture = os.path.join(out_dir, "red.png")
    png(picture)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0

    def open_xml(body, name):
        path = os.path.join(out_dir, name + ".docx")
        write_docx(path, body, picture)
        return retry(word.Documents.Open, path, False, True)

    def save(doc, name):
        path = os.path.join(out_dir, name + ".docx")
        retry(doc.SaveAs2, path, 16)
        doc.Close(0)
        print(f"{name}: {body_of(path)}")

    def found(doc, text):
        r = doc.Content
        if not r.Find.Execute(text, True):
            raise RuntimeError(f"{text!r} not found")
        return r.Start, r.End

    link = '<w:hyperlink r:id="rIdL" w:history="1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>LINK</w:t></w:r></w:hyperlink>'
    pic = ('<w:r><w:drawing><wp:inline><wp:extent cx="190500" cy="190500"/><wp:docPr id="1" name="Picture 1"/><a:graphic><a:graphicData '
           'uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="red.png"/><pic:cNvPicPr/>'
           '</pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdP"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/>'
           '<a:ext cx="190500" cy="190500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>'
           '</wp:inline></w:drawing></w:r>')
    source = (f'<w:p><w:bookmarkStart w:id="0" w:name="mark"/><w:r><w:t xml:space="preserve">ab </w:t></w:r><w:bookmarkEnd w:id="0"/>'
              f'<w:r><w:rPr><w:b/></w:rPr><w:t>BOLD</w:t></w:r>{link}{pic}<w:r><w:t>z</w:t></w:r></w:p>')
    try:
        # 1. "ab BOLD LINK [pic] z", bookmark "mark" over "ab "; copy from "b" to the end ("b BOLDLINK[pic]z") to the end of "Second".
        doc = open_xml(source + '<w:p><w:r><w:t>Second</w:t></w:r></w:p>', "copy_in")
        start, _ = found(doc, "b BOLD")
        end = doc.Paragraphs(1).Range.End - 1
        _, second_end = found(doc, "Second")
        doc.Range(second_end, second_end).FormattedText = doc.Range(start, end).FormattedText
        save(doc, "copy_to_paragraph")

        # 2. The same copy into the first cell of a 1x2 table ("" | "cell2").
        table = '<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid><w:tr>' \
                '<w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>cell2</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>'
        doc = open_xml(source + table, "copy_cell_in")
        start, _ = found(doc, "b BOLD")
        end = doc.Paragraphs(1).Range.End - 1
        cell_start, cell_end = found(doc, "cell")
        doc.Range(cell_end, cell_end).FormattedText = doc.Range(start, end).FormattedText
        save(doc, "copy_to_cell")

        # 3. Two paragraphs ("One" centred, "Two") copied from inside "One" to inside "Two" into the cell after "ce".
        two = '<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>One</w:t></w:r></w:p><w:p><w:r><w:t>Two</w:t></w:r></w:p>'
        doc = open_xml(two + table, "copy_paragraphs_cell_in")
        start, _ = found(doc, "ne")
        _, end = found(doc, "Tw")
        cell_start, _ = found(doc, "cell")
        doc.Range(cell_start + 2, cell_start + 2).FormattedText = doc.Range(start, end).FormattedText
        save(doc, "copy_paragraphs_to_cell")
    finally:
        try:
            for d in list(word.Documents):
                d.Close(0)
            word.Quit()
        except Exception:
            pass
        if pid is not None and pid in word_pids():
            subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)


if __name__ == "__main__":
    main()
