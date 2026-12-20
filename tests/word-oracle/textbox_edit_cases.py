"""What Word writes after the text of a text box is edited (record 434).

Word makes the start documents itself: a synthetic DOCX of compatibility mode 15 (paragraphs "Alpha beta." and "End."), a
text box added through Shapes.AddTextbox, made inline (WrapFormat.Type = 7) with the text TEXT, saved as Word saves it (one
run, `mc:AlternateContent` with the `wps` choice and a VML fallback). Each case opens such a document in Word's own hidden
instance (DispatchEx, alerts off), makes one edit inside the box through the selection as a person types, saves a copy and
prints the paragraphs of the `w:txbxContent` of the choice and of the fallback, and whether they are the same. Cases, one
variable each:

  type_mid        "Box text": the caret after "Box", type "X"
  type_korean     "Box text": the caret after "Box", type "가"
  enter_end       "Box text": the caret at the end, Enter, type "Two"
  enter_mid       "Box text": the caret after "Box", Enter
  backspace_join  "One" / "Two": the caret at the start of "Two", Backspace
  delete_char     "Box text": the caret after "Box", Delete
  no_fallback     the start document without its `mc:Fallback` (as record 433 writes): the caret after "Box", type "X"
  vml_only        the start document with the run's `mc:AlternateContent` replaced by its fallback's `w:pict`: type "X"

Usage: python -I textbox_edit_cases.py OUT_FOLDER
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
    '<w:p><w:r><w:t xml:space="preserve">Alpha beta.</w:t></w:r></w:p>'
    '<w:p><w:r><w:t xml:space="preserve">End.</w:t></w:r></w:p>'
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
    '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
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
    '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
    '</Relationships>'
)
SETTINGS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    f'<w:settings xmlns:w="{W}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
    'w:val="15"/></w:compat></w:settings>'
)
WD_COLLAPSE_START = 1
WD_CHARACTER = 1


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
        z.writestr("word/settings.xml", SETTINGS)


def rewrite_document(source, target, change):
    """Copies the package `source` to `target` with its document part passed through `change`."""
    with zipfile.ZipFile(source) as zin, zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as zout:
        for item in zin.infolist():
            data = zin.read(item.filename)
            if item.filename == "word/document.xml":
                data = change(data.decode("utf-8")).encode("utf-8")
            zout.writestr(item, data)


def clean(xml):
    return re.sub(r' w14:\w+="[^"]*"| w:rsid\w*="[^"]*"', "", xml)


def contents(path):
    """The inner XML of each `w:txbxContent` of the document part, in order, and the branch it is in."""
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
    out = []
    for match in re.finditer(r"<w:txbxContent>(.*?)</w:txbxContent>", xml, re.S):
        before = xml[: match.start()]
        branch = "fallback" if before.rfind("<mc:Fallback") > before.rfind("<mc:Choice") else "choice"
        if "<mc:AlternateContent" not in before:
            branch = "vml" if before.rfind("<w:pict") > before.rfind("<w:drawing") else "drawing"
        out.append((branch, clean(match.group(1))))
    return out, xml


def make_start(word, folder, name, text):
    path = os.path.join(folder, f"{name}_in.docx")
    synthetic(path)
    doc = retry(word.Documents.Open, path, False, False, False)
    box = retry(lambda: doc.Shapes.AddTextbox(1, 72, 72, 144, 36, doc.Paragraphs(1).Range))
    box.TextFrame.TextRange.Text = text
    box.WrapFormat.Type = 7
    start = os.path.join(folder, f"{name}_start.docx")
    retry(doc.SaveAs2, start, 16)
    doc.Close(0)
    return start


def caret(word, doc, offset):
    """Puts the selection, collapsed, `offset` characters into the first text box's text."""
    doc.Shapes(1).TextFrame.TextRange.Select()
    word.Selection.Collapse(WD_COLLAPSE_START)
    if offset:
        word.Selection.MoveRight(WD_CHARACTER, offset)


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
        one = make_start(word, out, "one", "Box text")
        two = make_start(word, out, "two", "One\rTwo")
        for branch, inner in contents(one)[0]:
            print(f"start one {branch}: {inner}")
        for branch, inner in contents(two)[0]:
            print(f"start two {branch}: {inner}")
        no_fallback = os.path.join(out, "nofb_start.docx")
        rewrite_document(one, no_fallback, lambda x: re.sub(r"<mc:Fallback>.*?</mc:Fallback>", "", x, flags=re.S))
        vml_only = os.path.join(out, "vml_start.docx")
        rewrite_document(one, vml_only, lambda x: re.sub(r"<mc:AlternateContent><mc:Choice.*?</mc:Choice><mc:Fallback>(.*?)</mc:Fallback></mc:AlternateContent>", r"\1", x, flags=re.S))
        cases = [
            ("type_mid", one, lambda d: (caret(word, d, 3), word.Selection.TypeText("X"))),
            ("type_korean", one, lambda d: (caret(word, d, 3), word.Selection.TypeText("가"))),
            ("enter_end", one, lambda d: (caret(word, d, 8), word.Selection.TypeParagraph(), word.Selection.TypeText("Two"))),
            ("enter_mid", one, lambda d: (caret(word, d, 3), word.Selection.TypeParagraph())),
            ("backspace_join", two, lambda d: (caret(word, d, 4), word.Selection.TypeBackspace())),
            ("delete_char", one, lambda d: (caret(word, d, 3), word.Selection.Delete(WD_CHARACTER, 1))),
            ("no_fallback", no_fallback, lambda d: (caret(word, d, 3), word.Selection.TypeText("X"))),
            ("vml_only", vml_only, lambda d: (caret(word, d, 3), word.Selection.TypeText("X"))),
        ]
        for name, source, edit in cases:
            doc = retry(word.Documents.Open, source, False, False, False)
            edit(doc)
            text = doc.Shapes(1).TextFrame.TextRange.Text if doc.Shapes.Count else None
            target = os.path.join(out, f"{name}.docx")
            retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            found, xml = contents(target)
            same = len({inner for _, inner in found}) == 1
            print(f"{name}: box text {text!r}; contents {[b for b, _ in found]}; same={same}")
            for branch, inner in found:
                print(f"   {branch}: {inner}")
            run = re.search(r"<w:r>(?:(?!<w:r>).)*?<(?:mc:AlternateContent|w:pict)", xml, re.S)
            print("   run head:", clean(run.group(0))[:200] if run else None)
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
