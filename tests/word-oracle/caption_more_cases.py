"""What Word writes for captions inside tables and text boxes and for caption number formats (record 441).

Uses caption_cases.py's synthetic DOCX (paragraph "Alpha beta.", paragraph "Pic", a 2x2 table a/b/c/d, paragraph "End."; no
picture is added to "Pic") in Word's own hidden instance (DispatchEx, alerts off), runs Selection.InsertCaption and prints the
paragraphs Word wrote (table rows and text box contents included). Cases:

  cellpic      a picture in cell (1,1), selected, caption below
  cellpicup    the same, caption above
  nested       a 2x2 table in cell (2,2), caret in its cell (1,1), 표 caption above
  nestedbelow  the same, caption below
  box          a caret after "Box" in a text box's text "Box text", Figure caption
  fmtN         a label of this script (added, then deleted) with NumberStyle N: two captions at the end of "End." and of "Alpha"
  change       that label's captions: one with NumberStyle 0, then NumberStyle 3 and a second one (is the first rewritten?)
  setonly      one caption with NumberStyle 2, then NumberStyle 0 and no further caption (does setting the style rewrite it?)
  box15/inline15/shape15  as box, in a document of compatibility mode 15: a floating box with the caret in its text, an
               inline box with the caret in its text, a floating box selected as a shape

Usage: python -I caption_more_cases.py OUT_FOLDER
"""
import os
import re
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from caption_cases import png, retry, synthetic, word_pids  # noqa: E402

LABEL = "XCap"


def compat15(path):
    """The synthetic DOCX with Word 2013+ compatibility (textbox_cases.py's settings part), so that shapes are DrawingML."""
    from textbox_cases import SETTINGS
    with zipfile.ZipFile(path) as z:
        parts = {name: z.read(name) for name in z.namelist()}
    parts["word/settings.xml"] = SETTINGS.encode("utf-8")
    types = parts["[Content_Types].xml"].decode("utf-8")
    if "settings+xml" not in types:
        types = types.replace("</Types>", '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>')
    parts["[Content_Types].xml"] = types.encode("utf-8")
    rels = parts["word/_rels/document.xml.rels"].decode("utf-8")
    if "settings.xml" not in rels:
        rels = rels.replace("</Relationships>", '<Relationship Id="rIdSettings" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>')
    parts["word/_rels/document.xml.rels"] = rels.encode("utf-8")
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in parts.items():
            z.writestr(name, data)


def strip(xml):
    xml = re.sub(r' w:rsid\w*="[0-9A-F]+"| w14:\w+="[^"]*"| wp14:\w+="[^"]*"', "", xml)
    xml = re.sub(r"<w:drawing>.*?</w:drawing>", "<w:drawing/>", xml)
    xml = re.sub(r"<mc:Fallback>.*?</mc:Fallback>", "", xml)
    xml = re.sub(r"<w:tblPr>.*?</w:tblPr>|<w:tblGrid>.*?</w:tblGrid>|<w:tcPr>.*?</w:tcPr>", "", xml)
    return xml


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
    added = False
    try:
        cases = ["cellpic", "cellpicup", "nested", "nestedbelow", "box"] + [f"fmt{n}" for n in (1, 2, 3, 4, 18, 24, 25)] + ["change", "setonly", "box15", "inline15", "shape15"]
        for case in cases:
            source = os.path.join(out, f"in_{case}.docx")
            synthetic(source)
            if case.endswith("15"):
                compat15(source)
            doc = retry(word.Documents.Open, source, False, False, False)
            try:
                if case.startswith("cellpic"):
                    cell = doc.Tables(1).Cell(1, 1).Range
                    retry(lambda: doc.InlineShapes.AddPicture(picture, False, True, doc.Range(cell.End - 1, cell.End - 1)))
                    doc.InlineShapes(1).Select()
                    retry(lambda: word.Selection.InsertCaption("Figure", "", "", 0 if case == "cellpicup" else 1, False))
                elif case.startswith("nested"):
                    cell = doc.Tables(1).Cell(2, 2).Range
                    retry(lambda: doc.Tables.Add(doc.Range(cell.End - 1, cell.End - 1), 2, 2))
                    inner = doc.Tables(1).Tables(1)
                    inner.Cell(1, 1).Range.Text = "n"
                    inner.Cell(1, 1).Range.Select()
                    word.Selection.Collapse(1)
                    retry(lambda: word.Selection.InsertCaption("표", "", "", 1 if case == "nestedbelow" else 0, False))
                elif case in ("box", "box15", "inline15", "shape15"):
                    box = retry(lambda: doc.Shapes.AddTextbox(1, 72, 72, 144, 72, doc.Paragraphs(1).Range))
                    box.TextFrame.TextRange.Text = "Box text"
                    if case == "inline15":
                        box.WrapFormat.Type = 7
                    text = box.TextFrame.TextRange
                    caret = text.Duplicate
                    caret.SetRange(text.Start + 3, text.Start + 3)
                    if case == "shape15":
                        box.Select()
                    else:
                        caret.Select()
                    retry(lambda: word.Selection.InsertCaption("Figure", "", "", 1, False))
                else:
                    if not added:
                        word.CaptionLabels.Add(LABEL)
                        added = True
                    label = word.CaptionLabels(LABEL)
                    style = {"change": 0, "setonly": 2}.get(case) or int(case[3:])
                    label.NumberStyle = style
                    for paragraph in (4, 1) if case not in ("change", "setonly") else (4,):
                        end = doc.Paragraphs(paragraph).Range.End - 1
                        doc.Range(end, end).Select()
                        retry(lambda: word.Selection.InsertCaption(LABEL, "", "", 1, False))
                    if case == "setonly":
                        label.NumberStyle = 0
                    if case == "change":
                        label.NumberStyle = 3
                        end = doc.Paragraphs(1).Range.End - 1
                        doc.Range(end, end).Select()
                        retry(lambda: word.Selection.InsertCaption(LABEL, "", "", 1, False))
                    print(f"   number style {style}: Word reads {label.NumberStyle}")
                target = os.path.join(out, f"word_{case}.docx")
                retry(doc.SaveAs2, target, 16)
            except Exception as error:  # noqa: BLE001
                print(f"== {case}: FAILED {error}")
                doc.Close(0)
                continue
            doc.Close(0)
            with zipfile.ZipFile(target) as z:
                xml = z.read("word/document.xml").decode("utf-8")
            body = strip(xml[xml.find("<w:body>") + 8 : xml.find("<w:sectPr")])
            print(f"== {case}")
            if case.startswith("fmt") or case in ("change", "setonly"):
                print("  ", re.findall(r"<w:instrText[^>]*>([^<]*)</w:instrText>", xml), re.findall(r'<w:fldSimple w:instr="([^"]*)"', xml))
                print("   results:", re.findall(r"<w:noProof/></w:rPr><w:t>([^<]*)</w:t>", xml))
            elif case.endswith("15"):
                raw = re.sub(r' w:rsid\w*="[0-9A-F]+"| w14:\w+="[^"]*"| wp14:\w+="[^"]*"', "", xml[xml.find("<w:body>") + 8 : xml.find("<w:sectPr")])
                raw = re.sub(r"<mc:Fallback>.*?</mc:Fallback>", "<mc:Fallback/>", raw)
                print("  ", raw[: raw.find("<w:tbl>")])
            else:
                print("  ", body)
    finally:
        if added:
            try:
                # Delete needs a document window.
                blank = word.Documents.Add()
                word.CaptionLabels(LABEL).Delete()
                blank.Close(0)
            except Exception as error:  # noqa: BLE001
                print("label not deleted:", error)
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
