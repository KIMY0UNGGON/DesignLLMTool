"""What Word's keys do next to an inline object in a paragraph: a picture, a field (Word's own complex field and a
`w:fldSimple` read from a file), a hyperlink, a bookmark and a footnote reference (record 410).

Each case is the paragraph "A" + object + "B" (and "Next"). The caret is set with `Selection.SetRange` right after the
object (before "B") or right before it (after "A"); Backspace is `Selection.TypeBackspace`, Delete
WordBasic `EditClear`, typing `Selection.TypeText`, Enter `Selection.TypeParagraph`. After the key the
selection (start, end, type: 1 caret, 2 selection) and the cleaned `w:body` are printed, and the document is saved to OUT_DIR.

Synthetic documents only, made in Word's own hidden instance (DispatchEx, alerts off); only that instance is closed (its PID
is killed if Quit fails).

Usage: python -I -u inline_object_keys.py OUT_DIR [picture field fldsimple link bookmark footnote]
"""
import os
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paragraph_range_objects import png, retry, word_pids, body_of  # noqa: E402

FIELD_PAGE = 33

FLDSIMPLE_DOC = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>'
    '<w:p><w:r><w:t>A</w:t></w:r><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple><w:r><w:t>B</w:t></w:r></w:p>'
    '<w:p><w:r><w:t>Next</w:t></w:r></w:p><w:sectPr/></w:body></w:document>'
)
CONTENT_TYPES = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="xml" ContentType="application/xml"/>'
    '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
    '</Types>'
)
RELS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
    '</Relationships>'
)


def main():
    out_dir = os.path.abspath(sys.argv[1])
    os.makedirs(out_dir, exist_ok=True)
    picture = os.path.join(out_dir, "dot.png")
    with open(picture, "wb") as f:
        f.write(png())
    simple = os.path.join(out_dir, "fldsimple_source.docx")
    with zipfile.ZipFile(simple, "w") as z:
        z.writestr("[Content_Types].xml", CONTENT_TYPES)
        z.writestr("_rels/.rels", RELS)
        z.writestr("word/document.xml", FLDSIMPLE_DOC)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    sel = lambda: word.Selection

    def base():
        doc = retry(word.Documents.Add)
        doc.Content.Text = "AB\rNext"
        return doc, doc.Range(1, 1)

    def picture_doc():
        doc, r = base()
        doc.InlineShapes.AddPicture(picture, False, True, r)
        return doc

    def field_doc():
        doc, r = base()
        doc.Fields.Add(r, FIELD_PAGE, "", False)
        return doc

    def fldsimple_doc():
        return retry(word.Documents.Open, simple, False, True)

    def link_doc():
        doc, r = base()
        doc.Hyperlinks.Add(r, "http://example.com/", "", "", "LM")
        return doc

    def link3_doc():
        doc, r = base()
        doc.Hyperlinks.Add(r, "http://example.com/", "", "", "LMN")
        return doc

    def quote_doc():
        # A field whose result has three letters (QUOTE "LMN"), to type and delete inside a field result.
        doc, r = base()
        doc.Fields.Add(r, -1, 'QUOTE "LMN"', False)
        return doc

    def bookmark_doc():
        doc, r = base()
        doc.Bookmarks.Add("mark", r)
        return doc

    def note_doc():
        doc, r = base()
        doc.Footnotes.Add(Range=r, Text="note")
        return doc

    def edit_clear():
        # The command the Delete key runs (WordBasic EditClear by DISPID: this Korean Word hides WordBasic's names from pywin32).
        basic = word.WordBasic._oleobj_
        retry(basic.Invoke, basic.GetIDsOfNames("EditClear"), 0, pythoncom.DISPATCH_METHOD, False)

    makers = [("picture", picture_doc), ("field", field_doc), ("fldsimple", fldsimple_doc), ("link", link_doc), ("link3", link3_doc), ("quote", quote_doc), ("bookmark", bookmark_doc), ("footnote", note_doc)]

    def edges(doc):
        r = doc.Paragraphs(1).Range
        return r.Start + 1, r.End - 2

    def save(doc, name):
        path = os.path.join(out_dir, f"{name}.docx")
        s = sel()
        state = f"sel=({s.Start},{s.End},type={s.Type}) text={doc.Paragraphs(1).Range.Text!r}"
        retry(doc.SaveAs2, path, 16)
        doc.Close(0)
        print(f"{name}: {state}\n  {body_of(path)}")

    try:
        only = set(sys.argv[2:])
        for label, make in makers:
            if only and label not in only:
                continue
            keys = ["backspace_after", "backspace_after_twice", "delete_before", "delete_before_twice", "type_after", "type_before", "enter_after", "enter_before"]
            if label in ("link3", "quote"):
                keys = ["delete_inside", "backspace_inside", "type_inside", "delete_inside_end", "backspace_inside_start", "backspace_after", "type_after"]
            if label == "link":
                keys += ["type_inside", "enter_inside", "backspace_inside", "delete_inside", "seldelete_inside", "type_inside_start", "type_inside_end"]
            for key in keys:
                doc = make()
                # Paragraph is "A" + object + "B": Start + 1 is after "A" (before the object), End - 2 before "B" (after it).
                before_object, after_object = edges(doc)
                if "inside" in key:
                    # In the link's display text (the paragraph range also counts the field code): between "L" and "M",
                    # at its start, or at its end.
                    result = doc.Fields(1).Result
                    caret = {"inside": result.Start + 1, "inside_start": result.Start, "inside_end": result.End}[key.split("_", 1)[1]]
                    if key == "delete_inside_end":
                        caret = result.End - 1
                else:
                    caret = after_object if key.endswith("after") or key.endswith("after_twice") else before_object
                sel().SetRange(caret, caret)
                if key.startswith("backspace"):
                    sel().TypeBackspace()
                    if key.endswith("twice"):
                        sel().TypeBackspace()
                elif key.startswith("seldelete"):
                    # Selection.Delete next to EditClear: the two differ inside a link's display text.
                    sel().Delete(1, 1)
                elif key.startswith("delete"):
                    edit_clear()
                    if key.endswith("twice"):
                        edit_clear()
                elif key.startswith("type"):
                    sel().TypeText("X")
                else:
                    sel().TypeParagraph()
                save(doc, f"{label}_{key}")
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
