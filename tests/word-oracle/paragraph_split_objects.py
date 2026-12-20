"""What Word writes when Enter splits a paragraph that holds a link, inline pictures, a bookmark or tracked changes (record 393).

Synthetic documents only, made in Word's own hidden instance (DispatchEx); only that instance is closed (its PID is killed if
Quit fails). Enter is `Selection.TypeParagraph`. Each case is saved as DOCX to a temporary folder and the `w:body` of
`word/document.xml` is printed, less the `w:rsid*` / `w14:*Id` attributes, `w:lang` and `w:proofErr`.

Usage: python -I paragraph_split_objects.py OUT_DIR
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
        """The start of the first `text` in the document's shown text (Find skips field codes)."""
        r = doc.Content
        if not r.Find.Execute(text, True):
            raise RuntimeError(f"{text!r} not found")
        return r.Start

    def enter_at(doc, where, track=False):
        doc.TrackRevisions = track
        word.Selection.SetRange(where, where)
        word.Selection.TypeParagraph()
        doc.TrackRevisions = False

    try:
        # 1. A link element (`w:hyperlink`, as other producers write it) "LINKTEXT" in "plain LINKTEXT tail"; Enter after "LINK".
        link = '<w:hyperlink r:id="rIdL" w:history="1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>LINKTEXT</w:t></w:r></w:hyperlink>'
        doc = open_xml(f'<w:p><w:r><w:t xml:space="preserve">plain </w:t></w:r>{link}<w:r><w:t xml:space="preserve"> tail</w:t></w:r></w:p>', "link_in")
        enter_at(doc, found(doc, "LINKTEXT") + 4)
        save(doc, "link_split")

        # 2. Two pictures: "A[pic]B[pic]C"; Enter after "B" (between the pictures).
        doc = retry(word.Documents.Add)
        doc.Content.Text = "ABC"
        doc.InlineShapes.AddPicture(picture, False, True, doc.Range(2, 2))
        doc.InlineShapes.AddPicture(picture, False, True, doc.Range(1, 1))
        enter_at(doc, 3)
        save(doc, "pictures_split")

        # 3. A tracked insertion "INSERTED" in "Hello world"; Enter after "INSE" with tracking off, then with it on.
        for track in (False, True):
            doc = retry(word.Documents.Add)
            doc.Content.Text = "Hello world"
            doc.TrackRevisions = True
            word.Selection.SetRange(6, 6)
            word.Selection.TypeText("INSERTED")
            doc.TrackRevisions = False
            enter_at(doc, 10, track)
            save(doc, f"insertion_split_track{int(track)}")

        # 4. A tracked deletion "lo wo" in "Hello world"; Enter after "Hel" (before the deletion) and inside it ("Hello" | " world").
        for where in (3, 5):
            doc = retry(word.Documents.Add)
            doc.Content.Text = "Hello world"
            doc.TrackRevisions = True
            doc.Range(3, 8).Delete()
            doc.TrackRevisions = False
            enter_at(doc, where)
            save(doc, f"deletion_split_at{where}")

        # 5. A bookmark over "BOOK" in "x BOOK y"; Enter inside it (after "BO").
        doc = retry(word.Documents.Add)
        doc.Content.Text = "x BOOK y"
        doc.Bookmarks.Add("mark", doc.Range(2, 6))
        enter_at(doc, 4)
        save(doc, "bookmark_split")

        # 6. A paragraph whose mark is a tracked insertion ("one" + tracked Enter + "two"); Enter in "one" with tracking off and on.
        for track in (False, True):
            doc = retry(word.Documents.Add)
            doc.Content.Text = "onetwo"
            doc.TrackRevisions = True
            word.Selection.SetRange(3, 3)
            word.Selection.TypeParagraph()
            doc.TrackRevisions = False
            enter_at(doc, 1, track)
            save(doc, f"inserted_mark_split_track{int(track)}")

        # 7. A link element around text, a picture and text: "a" + link("L[pic]K") + "b"; Enter between the picture and "K".
        pic = ('<w:r><w:drawing><wp:inline><wp:extent cx="190500" cy="190500"/><wp:docPr id="7" name="p"/><a:graphic><a:graphicData '
               'uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="7" name="p"/><pic:cNvPicPr/>'
               '</pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdP"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm>'
               '<a:off x="0" y="0"/><a:ext cx="190500" cy="190500"/></a:xfrm><a:prstGeom prst="rect"/></pic:spPr></pic:pic></a:graphicData>'
               '</a:graphic></wp:inline></w:drawing></w:r>')
        doc = open_xml(f'<w:p><w:r><w:t>a</w:t></w:r><w:hyperlink r:id="rIdL"><w:r><w:t>L</w:t></w:r>{pic}<w:r><w:t>K</w:t></w:r></w:hyperlink><w:r><w:t>b</w:t></w:r></w:p>', "link_picture_in")
        enter_at(doc, found(doc, "K") )
        save(doc, "link_picture_split")
    finally:
        try:
            word.Quit(0)
        except Exception:
            if pid:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        pythoncom.CoUninitialize()
        if pid and pid in word_pids():
            subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)


if __name__ == "__main__":
    sys.exit(main())
