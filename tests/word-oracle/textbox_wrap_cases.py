"""What Word writes for a floating text box and its text wrapping (record 438).

Uses textbox_cases.py's synthetic DOCX (compatibility mode 15, paragraphs "Alpha beta." and "End.") and Word's own hidden
instance (DispatchEx, alerts off). Each case adds text boxes with Shapes.AddTextbox anchored to paragraph 1 (text "상자 글"),
sets one variable, saves a copy and prints the drawing Word wrote, the VML fallback (without o:gfxdata) and the document
element's namespaces. Cases:

  wrapN    one floating box, WrapFormat.Type = N (0 square, 1 tight, 3 in front of text, 4 top and bottom, 5 behind text)
  two      two floating boxes as AddTextbox makes them (ids, z order, spid, shapetype repeated or not)
  twoin    two inline boxes (WrapFormat.Type = 7)
  pos      one floating box, square, moved 36 pt right and 18 pt down of its column and paragraph

Usage: python -I textbox_wrap_cases.py OUT_FOLDER
"""
import os
import re
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from textbox_cases import retry, synthetic, word_pids  # noqa: E402


def clean(xml):
    xml = re.sub(r'o:gfxdata="[^"]*"', "o:gfxdata=…", xml)
    xml = re.sub(r' w14:\w+="[^"]*"| w:rsid\w*="[^"]*"| wp14:\w+="[^"]*"', "", xml)
    xml = re.sub(r"<w:txbxContent>.*?</w:txbxContent>", "<w:txbxContent>…</w:txbxContent>", xml)
    xml = re.sub(r"<a:graphic .*?</a:graphic>", "<a:graphic>…</a:graphic>", xml)
    return xml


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
    cases = [("wrap0", 1, 0), ("wrap1", 1, 1), ("wrap3", 1, 3), ("wrap4", 1, 4), ("wrap5", 1, 5), ("two", 2, None), ("twoin", 2, 7), ("pos", 1, 0)]
    try:
        for case, count, wrap in cases:
            source = os.path.join(out, f"in_{case}.docx")
            synthetic(source)
            doc = retry(word.Documents.Open, source, False, False, False)
            anchor = doc.Paragraphs(1).Range
            for _ in range(count):
                box = retry(lambda: doc.Shapes.AddTextbox(1, 72, 72, 144, 36, anchor))
                box.TextFrame.TextRange.Text = "상자 글"
                if wrap is not None:
                    box.WrapFormat.Type = wrap
                if case == "pos":
                    box.RelativeHorizontalPosition = 2  # wdRelativeHorizontalPositionColumn
                    box.RelativeVerticalPosition = 2  # wdRelativeVerticalPositionParagraph
                    box.Left = 36
                    box.Top = 18
            target = os.path.join(out, f"word_{case}.docx")
            retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            with zipfile.ZipFile(target) as z:
                xml = z.read("word/document.xml").decode("utf-8")
            root = re.search(r"<w:document[^>]*>", xml).group(0)
            print(f"== {case}")
            print("   root:", " ".join(sorted(re.findall(r"xmlns:(\w+)=", root))))
            for drawing in re.findall(r"<w:drawing>.*?</w:drawing>", xml):
                print("   choice:", clean(drawing))
            for fallback in re.findall(r"<mc:Fallback>.*?</mc:Fallback>", xml):
                print("   fallback:", clean(fallback))
            print("   paragraph 1 ends:", clean(xml[xml.find("</mc:AlternateContent>") :][:200]))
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
