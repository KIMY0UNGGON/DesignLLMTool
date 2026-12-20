"""What Word writes when a picture, a link or a field is deleted while Track Changes is on, and what rejecting or accepting
the deletion leaves (record 414).

Each case is the paragraph "A" + object + "B" (and "Next"); `Document.TrackRevisions` is on (a property of the synthetic
document, not an application option). The object is deleted the way the keys do it:
- `sel`: the object selected (`Selection.SetRange` from after "A" to before "B"), then Delete (WordBasic `EditClear`);
- `bs`: the caret right after the object, then Backspace twice (`Selection.TypeBackspace`: the first selects, the second
  deletes).
After the deletion the paragraph's text, `Revisions.Count` and the cleaned `w:body` are printed and the file is saved; then
`Revisions.RejectAll` (and, on a fresh copy, `AcceptAll`) and the same again.

Synthetic documents only, made in Word's own hidden instance (DispatchEx, alerts off); only that instance is closed (its PID
is killed if Quit fails).

Usage: python -I -u tracked_object_delete.py OUT_DIR [picture field fldsimple link linkpart]
"""
import os
import subprocess
import sys

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paragraph_range_objects import png, retry, word_pids, body_of  # noqa: E402
from inline_object_keys import FLDSIMPLE_DOC, CONTENT_TYPES, RELS  # noqa: E402

FIELD_PAGE = 33


def main():
    import zipfile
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
        return retry(word.Documents.Open, simple, False, False)

    def link_doc():
        doc, r = base()
        doc.Hyperlinks.Add(r, "http://example.com/", "", "", "LM")
        return doc

    def edit_clear():
        basic = word.WordBasic._oleobj_
        retry(basic.Invoke, basic.GetIDsOfNames("EditClear"), 0, pythoncom.DISPATCH_METHOD, False)

    makers = [("picture", picture_doc), ("field", field_doc), ("fldsimple", fldsimple_doc), ("link", link_doc)]

    def save(doc, name):
        path = os.path.join(out_dir, f"{name}.docx")
        state = f"text={doc.Paragraphs(1).Range.Text!r} revisions={doc.Revisions.Count} links={doc.Hyperlinks.Count} pictures={doc.InlineShapes.Count} fields={doc.Fields.Count}"
        retry(doc.SaveAs2, path, 16)
        print(f"{name}: {state}\n  {body_of(path)}")

    def deleted(make, how):
        doc = make()
        p = doc.Paragraphs(1).Range
        before_object, after_object = p.Start + 1, p.End - 2
        doc.TrackRevisions = True
        if how == "sel":
            word.Selection.SetRange(before_object, after_object)
            edit_clear()
        else:
            word.Selection.SetRange(after_object, after_object)
            word.Selection.TypeBackspace()
            word.Selection.TypeBackspace()
        return doc

    def link3_doc():
        doc, r = base()
        doc.Hyperlinks.Add(r, "http://example.com/", "", "", "LMN")
        return doc

    def part_of_link(how):
        # Part of the link `LMN` (record 418): `M` selected and Delete, or the caret at L|M and Backspace (takes `L`).
        doc = link3_doc()
        result = doc.Fields(1).Result
        doc.TrackRevisions = True
        if how == "sel":
            word.Selection.SetRange(result.Start + 1, result.Start + 2)
            edit_clear()
        else:
            word.Selection.SetRange(result.Start + 1, result.Start + 1)
            word.Selection.TypeBackspace()
        return doc

    try:
        only = set(sys.argv[2:])
        if not only or "linkpart" in only:
            for how in ("sel", "bs"):
                doc = part_of_link(how)
                save(doc, f"linkpart_{how}")
                doc.Revisions.RejectAll()
                save(doc, f"linkpart_{how}_rejected")
                doc.Close(0)
            doc = part_of_link("sel")
            doc.Revisions.AcceptAll()
            save(doc, "linkpart_sel_accepted")
            doc.Close(0)
        for label, make in makers:
            if only and label not in only:
                continue
            doc = make()
            save(doc, f"{label}_original")
            doc.Close(0)
            for how in ("sel", "bs"):
                doc = deleted(make, how)
                save(doc, f"{label}_{how}")
                doc.Revisions.RejectAll()
                save(doc, f"{label}_{how}_rejected")
                doc.Close(0)
            doc = deleted(make, "sel")
            doc.Revisions.AcceptAll()
            save(doc, f"{label}_sel_accepted")
            doc.Close(0)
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
