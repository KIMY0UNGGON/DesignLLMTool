"""What Word writes for Insert > Shapes: rectangle, oval, line and arrow (record 470).

Uses textbox_cases.py's synthetic DOCX (compatibility mode 15, paragraphs "Alpha beta." and "End.") in Word's own hidden
instance (DispatchEx, alerts off). Each case adds one shape anchored to paragraph 1, as the ribbon's shapes gallery does through
the object model, saves a copy and prints the run Word wrote (Choice and Fallback, without o:gfxdata). Cases:

  rect     Shapes.AddShape(msoShapeRectangle = 1, 72, 72, 144, 72)
  oval     Shapes.AddShape(msoShapeOval = 9, 72, 72, 144, 72)
  line     Shapes.AddLine(72, 72, 216, 144)
  arrow    the same line with Line.EndArrowheadStyle = msoArrowheadTriangle (2)
  two      two rectangles (ids, names, z order)

Usage: python -I shape_cases.py OUT_FOLDER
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
    return re.sub(r' w14:\w+="[^"]*"| w:rsid\w*="[^"]*"| wp14:\w+="[^"]*"', "", xml)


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
        for case in ("rect", "oval", "line", "arrow", "two"):
            source = os.path.join(out, f"in_{case}.docx")
            synthetic(source)
            doc = retry(word.Documents.Open, source, False, False, False)
            anchor = doc.Paragraphs(1).Range
            if case in ("rect", "two"):
                for _ in range(2 if case == "two" else 1):
                    shape = retry(lambda: doc.Shapes.AddShape(1, 72, 72, 144, 72, anchor))
            elif case == "oval":
                shape = retry(lambda: doc.Shapes.AddShape(9, 72, 72, 144, 72, anchor))
            else:
                shape = retry(lambda: doc.Shapes.AddLine(72, 72, 216, 144, anchor))
                if case == "arrow":
                    shape.Line.EndArrowheadStyle = 2
            print(f"== {case}: wrap {shape.WrapFormat.Type} fill {shape.Fill.Visible} {shape.Fill.ForeColor.RGB:06X} line {shape.Line.Weight} {shape.Line.ForeColor.RGB:06X}")
            target = os.path.join(out, f"word_{case}.docx")
            retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            with zipfile.ZipFile(target) as z:
                xml = z.read("word/document.xml").decode("utf-8")
            for run in re.findall(r"<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent>.*?</mc:AlternateContent></w:r>", xml):
                print("  ", clean(run))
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
