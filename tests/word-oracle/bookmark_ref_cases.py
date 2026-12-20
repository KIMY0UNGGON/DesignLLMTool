"""What Word writes for Insert > Bookmark and References > Cross-reference to a bookmark's text (record 431).

Builds a synthetic DOCX (paragraph 1 "Alpha beta gamma." with "beta" bold, paragraph 2 "See "), opens it in Word's own hidden
instance (DispatchEx, alerts off), runs the command, saves a copy and prints the body XML Word wrote. Cases, one variable each:

  sel      a bookmark "Target" on the selected "beta"
  caret    a bookmark "Point" at a caret (no selection)
  names    which names Bookmarks.Add takes (digits first, space, hyphen, Korean, leading underscore, 40 and 41 characters)
  again    "Target" added again on "gamma" (an existing name)
  xref     References > Cross-reference: bookmark "Target", bookmark text, as hyperlink (the dialog's default), at the end of
           paragraph 2
  xplain   the same without "insert as hyperlink"

Usage: python -I bookmark_ref_cases.py OUT_FOLDER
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
    f'<w:document xmlns:w="{W}"><w:body>'
    '<w:p><w:r><w:t xml:space="preserve">Alpha </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>beta</w:t></w:r>'
    '<w:r><w:t xml:space="preserve"> gamma.</w:t></w:r></w:p>'
    '<w:p><w:r><w:t xml:space="preserve">See </w:t></w:r></w:p>'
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
    return re.findall(r"<w:p[ >].*?</w:p>", xml[xml.find("<w:body>"):])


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
        try:
            dialog = word.Dialogs(367)  # wdDialogInsertCrossReference, read without showing it
            print("cross-reference dialog defaults: InsertAsHyperlink =", dialog.InsertAsHyperlink)
        except Exception as error:  # noqa: BLE001
            print("cross-reference dialog defaults unreadable:", error)
        for case in ("sel", "caret", "names", "again", "xref", "xplain"):
            source = os.path.join(out, f"in_{case}.docx")
            synthetic(source)
            doc = retry(word.Documents.Open, source, False, False, False)
            note = ""
            if case in ("sel", "again", "xref", "xplain"):
                doc.Range(6, 10).Select()
                retry(lambda: doc.Bookmarks.Add("Target", word.Selection.Range))
            if case == "caret":
                doc.Range(6, 6).Select()
                retry(lambda: doc.Bookmarks.Add("Point", word.Selection.Range))
            if case == "names":
                results = []
                for name in ("1abc", "a b", "a-b", "책갈피1", "_hidden", "a" * 40, "b" * 41, "Ab_9"):
                    try:
                        doc.Bookmarks.Add(name, doc.Range(0, 5))
                        results.append((name[:12], "ok", doc.Bookmarks.Exists(name)))
                    except pythoncom.com_error as error:
                        results.append((name[:12], "refused", (error.excepinfo or [None, None, ""])[2]))
                note = f" names={results}"
            if case == "again":
                retry(lambda: doc.Bookmarks.Add("Target", doc.Range(11, 16)))
                note = f" count={doc.Bookmarks.Count} target={doc.Bookmarks('Target').Range.Text!r}"
            if case in ("xref", "xplain"):
                end = doc.Paragraphs(2).Range.End - 1
                doc.Range(end, end).Select()
                # wdRefTypeBookmark = 2, wdContentText = -1.
                retry(lambda: word.Selection.InsertCrossReference(2, -1, "Target", case == "xref", False))
                field = doc.Fields(1)
                note = f" code={field.Code.Text!r} result={field.Result.Text!r} bold={field.Result.Bold} links={doc.Hyperlinks.Count}"
            target = os.path.join(out, f"word_{case}.docx")
            retry(doc.SaveAs2, target, 16)
            print(f"{case}: bookmarks={[doc.Bookmarks(i).Name for i in range(1, doc.Bookmarks.Count + 1)]}{note}")
            doc.Close(0)
            for p in body(target):
                print("  ", p)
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
