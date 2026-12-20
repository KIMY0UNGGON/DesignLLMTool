"""Opens DOCX files that DesignLLMTool saved in Word and prints what Word reads (records 393-396).

Each file of FOLDER is opened read-only in Word's own hidden instance (DispatchEx, alerts off; only that instance is closed and
its PID killed if Quit fails). A file Word cannot open, or opens only by repairing it, raises an error on `Documents.Open`
with `OpenAndRepair=False`; it is printed as FAILED. For each file: the paragraphs' texts, links, inline pictures and tracked
changes Word counts, its footnotes and endnotes (each endnote's text and reference position, record 430), its bookmarks and
fields (name and text, code and result, record 431), the paragraphs of the caption style (record 432), its text boxes (text, wrap type, width and height in pt, record 433), its other shapes (name, width and height in pt,
record 470),
and the
`w:id`s of `w:ins`/`w:del` that the file uses more than once.

Usage: python -I open_saved.py FOLDER
"""
import collections
import os
import re
import subprocess
import sys
import time
import zipfile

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


def repeated_revision_ids(path):
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
    ids = re.findall(r"<w:(?:ins|del) w:id=\"(\d+)\"", xml)
    return sorted(i for i, n in collections.Counter(ids).items() if n > 1)


def main():
    folder = os.path.abspath(sys.argv[1])
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    try:
        for name in sorted(os.listdir(folder)):
            if not name.endswith(".docx"):
                continue
            path = os.path.join(folder, name)
            try:
                # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, ..., OpenAndRepair (13th).
                doc = retry(word.Documents.Open, path, False, True, False, "", "", False, "", "", 0, 0, False, False)
            except pythoncom.com_error as error:
                print(f"{name}: FAILED {error.excepinfo[2] if error.excepinfo else error}")
                continue
            texts = [doc.Paragraphs(i).Range.Text.rstrip("\r\x07") for i in range(1, doc.Paragraphs.Count + 1)]
            endnotes = [(doc.Endnotes(i).Range.Text, doc.Endnotes(i).Reference.Start) for i in range(1, doc.Endnotes.Count + 1)]
            bookmarks = [(doc.Bookmarks(i).Name, doc.Bookmarks(i).Range.Text) for i in range(1, doc.Bookmarks.Count + 1)]
            fields = [(doc.Fields(i).Code.Text, doc.Fields(i).Result.Text) for i in range(1, doc.Fields.Count + 1)]
            boxes, drawn = [], []
            for i in range(1, doc.Shapes.Count + 1):
                shape = doc.Shapes(i)
                # A document opened hidden does not answer Shape.Type; a line has no text frame (record 470).
                seen = (shape.Name, round(shape.Width), round(shape.Height))
                try:
                    text = shape.TextFrame.TextRange.Text.strip() if shape.TextFrame.HasText else None
                except pythoncom.com_error:
                    text = None
                if text is not None:
                    boxes.append((text, shape.WrapFormat.Type, seen[1], seen[2]))
                else:
                    drawn.append(seen)
            captions = [doc.Paragraphs(i).Range.Text.strip() for i in range(1, doc.Paragraphs.Count + 1) if doc.Paragraphs(i).Style.NameLocal in ("캡션", "Caption")]
            # The watermarks of the headers (record 435): text, rotation, width and height in pt, and the header's story type.
            marks = []
            shapes = doc.Sections(1).Headers(1).Shapes
            for i in range(1, shapes.Count + 1):
                shape = shapes(i)
                if shape.Name.startswith("PowerPlusWaterMarkObject"):
                    marks.append((shape.TextEffect.Text, round(shape.Rotation), round(shape.Width, 2), round(shape.Height, 2), shape.Anchor.StoryType))
            # The page colour (record 436): RRGGBB of the background fill, or None when it is not shown.
            fill = doc.Background.Fill
            rgb = fill.ForeColor.RGB if fill.Visible else None
            page_color = f"{rgb & 0xFF:02X}{(rgb >> 8) & 0xFF:02X}{(rgb >> 16) & 0xFF:02X}" if rgb is not None else None
            # The first section's page border (record 437): line style, width (eighths of a point), colour and 0 from the
            # text or 1 from the page edge, or None.
            border = doc.Sections(1).Borders
            page_border = (border.OutsideLineStyle, border.OutsideLineWidth, border.OutsideColor, border.DistanceFrom) if border.Enable else None
            headers = [(s, k, doc.Sections(s).Headers(k).Range.Text.strip()) for s in range(1, doc.Sections.Count + 1) for k in (1, 2, 3) if doc.Sections(s).Headers(k).Exists and not doc.Sections(s).Headers(k).LinkToPrevious]
            print(f"{name}: paragraphs={texts} links={doc.Hyperlinks.Count} pictures={doc.InlineShapes.Count} "
                  f"revisions={doc.Revisions.Count} repeated_ids={repeated_revision_ids(path)} "
                  f"footnotes={doc.Footnotes.Count} endnotes={endnotes} bookmarks={bookmarks} fields={fields} captions={captions} text_boxes={boxes} shapes={drawn} watermarks={marks} headers={headers} page_color={page_color} page_border={page_border}")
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
