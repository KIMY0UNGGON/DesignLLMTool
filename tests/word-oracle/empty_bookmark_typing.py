"""Where Word puts text typed at an empty bookmark between two runs, and in which formatting (record 419).

Each case is a synthetic DOCX with the paragraph bold "A", a bookmark `mark`, italic "B", and the paragraph "Next". The
bookmark is empty between A and B (`w:bookmarkStart` and `w:bookmarkEnd` next to each other), holds B, or holds A. The caret is set after "A" with `Selection.SetRange` (or at the
paragraph's start or end), or brought after "A" from the paragraph's start with `Selection.MoveRight` (one character, as the
arrow key), and "X" is typed
(`Selection.TypeText`), with Track Changes off and on (`Document.TrackRevisions`, a property of the document). The paragraph's
cleaned XML, its text and the bookmark's range (start and end against the paragraph) are printed.

Synthetic documents only, opened in Word's own hidden instance (DispatchEx, alerts off); only that instance is closed (its PID
is killed if Quit fails).

Usage: python -I -u empty_bookmark_typing.py OUT_DIR
"""
import os
import re
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paragraph_range_objects import retry, word_pids  # noqa: E402
from inline_object_keys import CONTENT_TYPES, RELS  # noqa: E402

NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
START = '<w:bookmarkStart w:id="0" w:name="mark"/>'
END = '<w:bookmarkEnd w:id="0"/>'
A = '<w:r><w:rPr><w:b/></w:rPr><w:t>A</w:t></w:r>'
B = '<w:r><w:rPr><w:i/></w:rPr><w:t>B</w:t></w:r>'
# (name, paragraph, caret): the bookmark is empty between A and B, holds B, or holds A, with the caret after A; or the
# caret is at the paragraph's start (the bookmark holds A) or end (it holds B).
LAYOUTS = [
    ("empty", A + START + END + B, 1),
    ("holds_b", A + START + B + END, 1),
    ("holds_a", START + A + END + B, 1),
    ("start_holds_a", START + A + END + B, 0),
    ("end_holds_b", A + START + B + END, 2),
]


def document(paragraph):
    return (
        f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>'
        f'<w:p>{paragraph}</w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p><w:sectPr/></w:body></w:document>'
    )


def first_paragraph(path):
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
    p = re.search(r"<w:p[ >].*?</w:p>", xml[xml.index("<w:body>"):], re.S).group(0)
    p = re.sub(r' w:rsid\w*="[^"]*"| w14:\w+Id="[^"]*"| w:date="[^"]*"| w:author="[^"]*"', "", p)
    return re.sub(r"<w:proofErr[^>]*/>|<w:lang [^>]*/>", "", p)


def main():
    out_dir = os.path.abspath(sys.argv[1])
    os.makedirs(out_dir, exist_ok=True)
    sources = {}
    for layout, paragraph, _ in LAYOUTS:
        sources[layout] = os.path.join(out_dir, f"bookmark_{layout}.docx")
        with zipfile.ZipFile(sources[layout], "w") as z:
            z.writestr("[Content_Types].xml", CONTENT_TYPES)
            z.writestr("_rels/.rels", RELS)
            z.writestr("word/document.xml", document(paragraph))
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    try:
        cases = [(layout, at, track, how) for layout, _, at in LAYOUTS for track in (False, True) for how in ("set", "right")]
        for layout, at, track, how in cases:
            if layout != "empty" and how == "right":
                continue
            if True:
                doc = retry(word.Documents.Open, sources[layout], False, False)
                doc.TrackRevisions = track
                p = doc.Paragraphs(1).Range
                s = word.Selection
                if how == "set":
                    s.SetRange(p.Start + at, p.Start + at)
                else:
                    s.SetRange(p.Start, p.Start)
                    s.MoveRight(1, 1)
                caret = s.Start - p.Start
                s.TypeText("X")
                mark = doc.Bookmarks("mark").Range
                name = f"{layout}_{'track' if track else 'plain'}_{how}"
                path = os.path.join(out_dir, f"{name}.docx")
                text = doc.Paragraphs(1).Range.Text.rstrip("\r")
                retry(doc.SaveAs2, path, 16)
                print(f"{name}: caret={caret} text={text!r} bookmark=({mark.Start - p.Start},{mark.End - p.Start})\n  {first_paragraph(path)}")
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
