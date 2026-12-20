"""What Word writes for a footnote, an endnote, a bookmark, a caption and a text box inserted while Track Changes is on.

Builds the synthetic DOCX of caption_cases.py (paragraph "Alpha beta.", paragraph "Pic" with a small inline picture added
through Word, a 2x2 table, paragraph "End."), opens it in Word's own hidden instance (DispatchEx, alerts off), turns
TrackRevisions on, runs one insertion, saves a copy and prints the body paragraphs Word wrote (rsids taken out), the note it
wrote, and Word's revisions (type, author, text). Cases, one variable each:

  foot     Footnotes.Add at the end of "Alpha beta." with the text "Note."
  end      Endnotes.Add at the same place with the text "Note."
  mark     Bookmarks.Add "Mark" over "Alpha", and "Point" (empty) after "beta"
  xref     Bookmark "Target" over "beta" (tracking off), then, tracking on, InsertCrossReference to it at the end of "End."
  xrefplain the same without the hyperlink box
  cap      InsertCaption "Figure", below, caret at the end of "Alpha beta."
  cappic   InsertCaption "Figure", below, the picture selected
  cappicjc the same with the picture's paragraph centred (tracking off): the properties the two paragraphs keep as old
  capabove InsertCaption "Figure", above, the picture selected
  captab   InsertCaption "Table", below, the table selected
  captababove InsertCaption "Table", above, the table selected
  captitle InsertCaption "Figure" with the title ": Title" at the caret of cap
  caporder a caption on the picture (tracking off), then, tracking on, one on "Alpha beta.": the later caption's number
  footdel  a footnote added with tracking off, then, tracking on, its reference deleted (Range.Delete)
  box      Shapes.AddTextbox anchored to paragraph 1, made inline, its text "상자 글" (the document of textbox_cases.py)
  boxfloat the same box left floating with square wrap (record 438)

Usage: python -I tracked_insert_cases.py OUT_FOLDER [CASE ...]
"""
import os
import re
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from caption_cases import body, png, retry, synthetic, word_pids  # noqa: E402
import textbox_cases  # noqa: E402

KINDS = {1: "ins", 2: "del", 3: "prop", 8: "parprop"}


def part(path, name, pattern):
    with zipfile.ZipFile(path) as z:
        if name not in z.namelist():
            return []
        xml = z.read(name).decode("utf-8")
    xml = re.sub(r' w:rsid\w*="[0-9A-F]+"', "", xml)
    return re.findall(pattern, xml, re.S)


def compact(p):
    p = re.sub(r' w14:\w+="[^"]*"| wp14:\w+="[^"]*"', "", p)
    p = re.sub(r"<wp:inline.*?<w:txbxContent>", "<wp:inline…><w:txbxContent>", p, flags=re.S)
    p = re.sub(r"</w:txbxContent>.*?</w:drawing>", "</w:txbxContent>…</w:drawing>", p, flags=re.S)
    p = re.sub(r"<mc:Fallback>.*?</mc:Fallback>", "<mc:Fallback>…</mc:Fallback>", p, flags=re.S)
    return re.sub(r"<w:drawing>(?:(?!txbxContent).)*?</w:drawing>", "<w:drawing>…</w:drawing>", p, flags=re.S)


def main():
    out = os.path.abspath(sys.argv[1])
    os.makedirs(out, exist_ok=True)
    picture = os.path.join(out, "grey.png")
    png(picture)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    try:
        cases = sys.argv[2:] or ["foot", "end", "mark", "xref", "xrefplain", "cap", "cappic", "caporder", "footdel", "box"]
        for case in cases:
            source = os.path.join(out, f"in_{case}.docx")
            # The box goes in a document of compatibility mode 15, as textbox_cases.py measured it: Word writes DrawingML (wps).
            (textbox_cases.synthetic if case in ("box", "boxfloat") else synthetic)(source)
            doc = retry(word.Documents.Open, source, False, False, False)
            pic_para = doc.Paragraphs(2).Range
            retry(lambda: doc.InlineShapes.AddPicture(picture, False, True, doc.Range(pic_para.End - 1, pic_para.End - 1)))
            end1 = doc.Paragraphs(1).Range.End - 1
            if case in ("xref", "xrefplain"):
                doc.Bookmarks.Add("Target", doc.Range(6, 10))
            if case == "footdel":
                retry(lambda: doc.Footnotes.Add(Range=doc.Range(end1, end1), Text="Note."))
            if case == "cappicjc":
                doc.Paragraphs(2).Alignment = 1
            if case == "caporder":
                doc.InlineShapes(1).Select()
                retry(lambda: word.Selection.InsertCaption("Figure", "", "", 1, False))
            doc.TrackRevisions = True
            if case == "foot":
                retry(lambda: doc.Footnotes.Add(Range=doc.Range(end1, end1), Text="Note."))
            elif case == "end":
                retry(lambda: doc.Endnotes.Add(Range=doc.Range(end1, end1), Text="Note."))
            elif case == "mark":
                retry(lambda: doc.Bookmarks.Add("Mark", doc.Range(0, 5)))
                retry(lambda: doc.Bookmarks.Add("Point", doc.Range(10, 10)))
            elif case in ("xref", "xrefplain"):
                last = doc.Paragraphs(doc.Paragraphs.Count).Range.End - 1
                doc.Range(last, last).Select()
                retry(lambda: word.Selection.InsertCrossReference(2, -1, "Target", case == "xref", False))
            elif case == "cap" or case == "caporder":
                doc.Range(end1, end1).Select()
                retry(lambda: word.Selection.InsertCaption("Figure", "", "", 1, False))
            elif case in ("cappic", "cappicjc", "capabove"):
                doc.InlineShapes(1).Select()
                above = case == "capabove"
                retry(lambda: word.Selection.InsertCaption("Figure", "", "", 0 if above else 1, False))
            elif case in ("captab", "captababove"):
                doc.Tables(1).Select()
                retry(lambda: word.Selection.InsertCaption("Table", "", "", 0 if case == "captababove" else 1, False))
            elif case == "captitle":
                doc.Range(end1, end1).Select()
                retry(lambda: word.Selection.InsertCaption("Figure", ": Title", "", 1, False))
            elif case == "footdel":
                retry(lambda: doc.Footnotes(1).Reference.Delete())
            elif case in ("box", "boxfloat"):
                box = retry(lambda: doc.Shapes.AddTextbox(1, 72, 72, 144, 36, doc.Paragraphs(1).Range))
                # box: in line with text (7); boxfloat: floating, square wrap (0), record 438.
                box.WrapFormat.Type = 7 if case == "box" else 0
                box.TextFrame.TextRange.Text = "상자 글"
            revisions = []
            for story in doc.StoryRanges:
                for i in range(1, story.Revisions.Count + 1):
                    r = story.Revisions(i)
                    try:
                        revisions.append((story.StoryType, KINDS.get(r.Type, r.Type), r.Range.Text))
                    except pythoncom.com_error:  # a revision of a shape has no range
                        revisions.append((story.StoryType, "unreadable"))
            fields = [(doc.Fields(i).Code.Text, doc.Fields(i).Result.Text) for i in range(1, doc.Fields.Count + 1)]
            target = os.path.join(out, f"word_{case}.docx")
            retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            print(f"{case}: revisions={revisions} fields={fields}")
            for p in body(target):
                if p.startswith("<w:p") and ("w:ins" in p or "w:del" in p or "bookmark" in p or "Reference" in p or "txbx" in p):
                    print("   body:", p if case == "boxfloat" else compact(p))
            for name, tag in (("word/footnotes.xml", "footnote"), ("word/endnotes.xml", "endnote")):
                for note in part(target, name, rf'<w:{tag} w:id="[1-9]\d*">.*?</w:{tag}>'):
                    print(f"   {tag}:", note)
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
