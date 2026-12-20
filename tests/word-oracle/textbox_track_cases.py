"""What Word writes inside a text box when its text is edited with Track Changes on (record 450).

The start documents are those of `textbox_edit_cases.py` (Word makes them: a synthetic DOCX, a text box added through
Shapes.AddTextbox, made inline, with the text TEXT). Each case opens one in Word's own hidden instance (DispatchEx, alerts
off), turns Track Changes on (Document.TrackRevisions), makes one edit inside the box through the selection as a person
types, saves a copy and prints the paragraphs of the `w:txbxContent` of the choice and of the fallback (rsids, w14 ids,
dates and authors left out) and whether they are the same. Cases, one variable each:

  type_mid        "Box text": the caret after "Box", type "X"
  delete_char     "Box text": the caret after "Box", Delete
  delete_range    "Box text": "Box " selected, Delete
  enter_mid       "Box text": the caret after "Box", Enter
  backspace_join  "One" / "Two": the caret at the start of "Two", Backspace

Usage: python -I textbox_track_cases.py OUT_FOLDER
Word's user name is not changed; the author Word writes is printed as AUTHOR.
"""
import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import pythoncom  # noqa: E402
import win32com.client  # noqa: E402

from textbox_edit_cases import WD_CHARACTER, caret, contents, make_start, retry, word_pids  # noqa: E402

WD_EXTEND = 1


def neutral(xml):
    """Leaves out what changes between runs: dates and authors of revisions, and their ids."""
    xml = re.sub(r' w:date="[^"]*"', "", xml)
    xml = re.sub(r' w:author="[^"]*"', ' w:author="AUTHOR"', xml)
    return re.sub(r' w:id="\d+"', ' w:id="N"', xml)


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

        def select(d, start, length):
            caret(word, d, start)
            word.Selection.MoveRight(WD_CHARACTER, length, WD_EXTEND)

        cases = [
            ("type_mid", one, lambda d: (caret(word, d, 3), word.Selection.TypeText("X"))),
            ("delete_char", one, lambda d: (caret(word, d, 3), word.Selection.Delete(WD_CHARACTER, 1))),
            ("delete_range", one, lambda d: (select(d, 0, 4), word.Selection.Delete())),
            ("enter_mid", one, lambda d: (caret(word, d, 3), word.Selection.TypeParagraph())),
            ("backspace_join", two, lambda d: (caret(word, d, 4), word.Selection.TypeBackspace())),
        ]
        for name, source, edit in cases:
            doc = retry(word.Documents.Open, source, False, False, False)
            doc.TrackRevisions = True
            edit(doc)
            text = doc.Shapes(1).TextFrame.TextRange.Text if doc.Shapes.Count else None
            revisions = doc.StoryRanges(5).Revisions.Count if doc.Shapes.Count else None
            target = os.path.join(out, f"{name}.docx")
            retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            found, xml = contents(target)
            same = len({neutral(inner) for _, inner in found}) == 1
            print(f"{name}: box text {text!r}; box revisions {revisions}; contents {[b for b, _ in found]}; same={same}")
            for branch, inner in found:
                print(f"   {branch}: {neutral(inner)}")
            settings = re.search(r"<w:trackRevisions[^>]*>", xml)
            print("   body has revisions:", bool(re.search(r"<w:(ins|del) ", xml.split("<w:txbxContent>")[0])), settings is not None)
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
