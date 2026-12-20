"""What Word does with a footnote's or an endnote's text when its reference is deleted (record 417).

Each case is the paragraph "A" + reference + "B" (and "Next"); the document has two notes of the kind ("note1" at the
reference, "note2" in "Next"), so the one left shows how Word renumbers. The reference is deleted:
- `sel`: selected (`Selection.SetRange` over it), then Delete (WordBasic `EditClear`);
- `bs`: the caret right after it, then Backspace twice (`Selection.TypeBackspace`: the first selects, the second deletes);
- `del`: the caret right before it, then Delete once.
`track` repeats `sel` with `Document.TrackRevisions` on (then Reject All). For each, the paragraph's text, the notes' count,
the body and the `w:footnote`/`w:endnote` elements of the saved notes part (separators left out) are printed.

Synthetic documents only, made in Word's own hidden instance (DispatchEx, alerts off); only that instance is closed (its PID
is killed if Quit fails).

Usage: python -I -u note_reference_delete.py OUT_DIR
"""
import os
import re
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paragraph_range_objects import retry, word_pids, body_of  # noqa: E402


def notes_of(path, kind):
    with zipfile.ZipFile(path) as z:
        name = f"word/{kind}s.xml"
        if name not in z.namelist():
            return "(no part)"
        xml = z.read(name).decode("utf-8")
    notes = re.findall(rf"<w:{kind} (?:(?!w:type=)[^>])*>.*?</w:{kind}>", xml, re.S)
    texts = [(re.search(r'w:id="(-?\d+)"', n).group(1), "".join(re.findall(r"<w:t(?: [^>]*)?>([^<]*)</w:t>", n)), "w:del" in n) for n in notes]
    return texts


def main():
    out_dir = os.path.abspath(sys.argv[1])
    os.makedirs(out_dir, exist_ok=True)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0

    def edit_clear():
        basic = word.WordBasic._oleobj_
        retry(basic.Invoke, basic.GetIDsOfNames("EditClear"), 0, pythoncom.DISPATCH_METHOD, False)

    def make(kind):
        doc = retry(word.Documents.Add)
        doc.Content.Text = "AB\rNext"
        notes = doc.Footnotes if kind == "footnote" else doc.Endnotes
        notes.Add(Range=doc.Range(1, 1), Text="note1")
        p2 = doc.Paragraphs(2).Range
        notes.Add(Range=doc.Range(p2.End - 1, p2.End - 1), Text="note2")
        return doc, notes

    try:
        for kind in ("footnote", "endnote"):
            for how in ("sel", "bs", "del", "track"):
                doc, notes = make(kind)
                p = doc.Paragraphs(1).Range
                before_ref, after_ref = p.Start + 1, p.End - 2
                if how == "track":
                    doc.TrackRevisions = True
                if how in ("sel", "track"):
                    word.Selection.SetRange(before_ref, after_ref)
                    edit_clear()
                elif how == "bs":
                    word.Selection.SetRange(after_ref, after_ref)
                    word.Selection.TypeBackspace()
                    word.Selection.TypeBackspace()
                else:
                    word.Selection.SetRange(before_ref, before_ref)
                    edit_clear()
                name = f"{kind}_{how}"
                path = os.path.join(out_dir, f"{name}.docx")
                state = f"text={doc.Paragraphs(1).Range.Text!r} count={notes.Count} revisions={doc.Revisions.Count}"
                retry(doc.SaveAs2, path, 16)
                body = body_of(path)
                body = body[: body.find("<w:sectPr")]
                print(f"{name}: {state} notes={notes_of(path, kind)}\n  {body}")
                if how == "track":
                    doc.Revisions.RejectAll()
                    path = os.path.join(out_dir, f"{name}_rejected.docx")
                    retry(doc.SaveAs2, path, 16)
                    print(f"{name}_rejected: count={notes.Count} notes={notes_of(path, kind)}")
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
