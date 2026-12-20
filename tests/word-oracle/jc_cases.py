"""What Word writes for 홈 > 균등 분할 (record 471).

Uses caption_cases.py's synthetic DOCX (paragraph "Alpha beta.", paragraph "Pic", a 2x2 table a/b/c/d, paragraph "End.") in Word's
own hidden instance (DispatchEx, alerts off) and prints the w:jc Word saves. Cases:

  set        paragraph 1 Alignment = wdAlignParagraphDistribute (4)
  back       the same, then Alignment = wdAlignParagraphJustify (3)
  cell       the paragraph of table cell (1,1) set to 4
  style      a new paragraph style XDist with Alignment 4, given to paragraph 4
  reopen     the saved "set" file opened again: paragraph 1's Alignment as Word reads it

It also prints the command Word binds to Ctrl+Shift+J (FindKey).

Usage: python -I jc_cases.py OUT_FOLDER
"""
import os
import re
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from caption_cases import retry, synthetic, word_pids  # noqa: E402


def part(path, name):
    with zipfile.ZipFile(path) as z:
        return z.read(name).decode("utf-8")


def jcs(xml):
    return re.findall(r'<w:jc w:val="([^"]+)"/>', xml)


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
        key = word.BuildKeyCode(512, 256, 74)  # wdKeyControl, wdKeyShift, wdKeyJ
        print("Ctrl+Shift+J:", word.FindKey(key).Command)
        for case in ("set", "back", "cell", "style"):
            source = os.path.join(out, f"in_{case}.docx")
            synthetic(source)
            doc = retry(word.Documents.Open, source, False, False, False)
            if case in ("set", "back"):
                doc.Paragraphs(1).Alignment = 4
                if case == "back":
                    doc.Paragraphs(1).Alignment = 3
            elif case == "cell":
                doc.Tables(1).Cell(1, 1).Range.Paragraphs(1).Alignment = 4
            elif case == "style":
                style = doc.Styles.Add("XDist", 1)
                style.ParagraphFormat.Alignment = 4
                doc.Paragraphs(doc.Paragraphs.Count).Style = "XDist"
            alignments = [doc.Paragraphs(i).Alignment for i in range(1, doc.Paragraphs.Count + 1)]
            target = os.path.join(out, f"word_{case}.docx")
            retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            print(f"{case}: Alignment={alignments} document jc={jcs(part(target, 'word/document.xml'))}")
            if case == "style":
                styles = part(target, "word/styles.xml")
                found = re.search(r'<w:style [^>]*w:styleId="XDist".*?</w:style>', styles, re.S)
                print("   XDist:", re.sub(r' w:rsid\w*="[0-9A-F]+"', "", found.group(0)) if found else None)
        doc = retry(word.Documents.Open, os.path.join(out, "word_set.docx"), False, True, False)
        print("reopen: Alignment of paragraph 1 =", doc.Paragraphs(1).Alignment)
        doc.Close(0)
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
