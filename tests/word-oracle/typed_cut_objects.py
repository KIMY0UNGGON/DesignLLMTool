"""What Word does when text typed in a paragraph is followed at once by a cut of a link and a picture, and the cut is pasted
(record 416).

The paragraph is "A" + link "LINK" + picture + "B" (and "Next"). `X` is typed at the paragraph's start
(`Selection.TypeText`), then the link and the picture are cut and pasted at the paragraph's end. The clipboard is not used:
the cut is `hold.FormattedText = range.FormattedText` into a second document, then `range.Delete()`; the paste is
`range.FormattedText = hold.FormattedText` (as `paragraph_copy_objects.py`, record 395). For each step the paragraph's text,
the counts of links and inline pictures, and the cleaned `w:body` of the saved file are printed. `undo` takes the cut back
with `Document.Undo(1)` once, then once more.

Synthetic documents only, made in Word's own hidden instance (DispatchEx, alerts off); only that instance is closed (its PID
is killed if Quit fails).

Usage: python -I -u typed_cut_objects.py OUT_DIR
"""
import os
import subprocess
import sys

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paragraph_range_objects import png, retry, word_pids, body_of  # noqa: E402


def main():
    out_dir = os.path.abspath(sys.argv[1])
    os.makedirs(out_dir, exist_ok=True)
    picture = os.path.join(out_dir, "dot.png")
    with open(picture, "wb") as f:
        f.write(png())
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0

    def make():
        doc = retry(word.Documents.Add)
        doc.Content.Text = "AB\rNext"
        doc.InlineShapes.AddPicture(picture, False, True, doc.Range(1, 1))
        doc.Hyperlinks.Add(doc.Range(1, 1), "http://example.com/", "", "", "LINK")
        return doc

    def state(doc):
        p = doc.Paragraphs(1).Range
        return f"text={p.Text!r} links={doc.Hyperlinks.Count} pictures={doc.InlineShapes.Count}"

    def save(doc, name):
        path = os.path.join(out_dir, f"{name}.docx")
        line = state(doc)
        retry(doc.SaveAs2, path, 16)
        print(f"{name}: {line}\n  {body_of(path)}")

    def typed_and_cut():
        doc = make()
        word.Selection.SetRange(0, 0)
        word.Selection.TypeText("X")
        p = doc.Paragraphs(1).Range
        # "XA" + link + picture + "B": the link and the picture are after "XA" and before "B".
        cut = doc.Range(p.Start + 2, p.End - 2)
        hold = retry(word.Documents.Add)
        hold.Range(0, 0).FormattedText = cut.FormattedText
        cut.Delete()
        return doc, hold

    try:
        doc, hold = typed_and_cut()
        save(doc, "typed_cut")
        held = hold.Range(0, hold.Content.End - 1)
        print(f"held: text={held.Text!r} links={hold.Hyperlinks.Count} pictures={hold.InlineShapes.Count}")
        p = doc.Paragraphs(1).Range
        doc.Range(p.End - 1, p.End - 1).FormattedText = held.FormattedText
        save(doc, "typed_cut_paste")
        doc.Close(0)
        hold.Close(0)

        doc, hold = typed_and_cut()
        print(f"undo once: {retry(doc.Undo, 1)} {state(doc)}")
        print(f"undo twice: {retry(doc.Undo, 1)} {state(doc)}")
        doc.Close(0)
        hold.Close(0)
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
