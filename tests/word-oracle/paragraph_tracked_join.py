"""What Word writes when paragraphs are joined, or a range over paragraphs is edited, with track changes on (record 394).

Synthetic documents only, made in Word's own hidden instance (DispatchEx); only that instance is closed (its PID is killed if
Quit fails). Backspace is `Selection.TypeBackspace`, Delete `Selection.Delete(wdCharacter, 1)`, typing `Selection.TypeText`,
Enter `Selection.TypeParagraph`. Each case is saved as DOCX to a temporary folder and the `w:body` of `word/document.xml` is
printed, less `w:rsid*` / `w14:*Id` attributes, `w:lang`, `w:proofErr`, the `_GoBack` bookmark, and author/date.

Usage: python -I paragraph_tracked_join.py OUT_DIR
"""
import os
import re
import subprocess
import sys
import time
import zipfile

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
WD_CHARACTER = 1
HEADING_1 = -2
NORMAL = -1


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


def body_of(path):
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
    body = xml[xml.index("<w:body>") + 8: xml.index("<w:sectPr")]
    body = re.sub(r' (w:rsid\w*|w14:paraId|w14:textId|w:author|w:date)="[^"]*"', "", body)
    body = re.sub(r"<w:lang [^>]*/>|<w:proofErr [^>]*/>", "", body)
    body = re.sub(r'<w:bookmarkStart w:id="\d+" w:name="_GoBack"/><w:bookmarkEnd w:id="\d+"/>', "", body)
    body = re.sub(r"<w:rPr></w:rPr>|<w:pPr></w:pPr>", "", body)
    return body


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


    def new_doc(texts, styles=None):
        doc = retry(word.Documents.Add)
        doc.Content.Text = "\r".join(texts)
        for index, style in enumerate(styles or [], start=1):
            if style is not None:
                doc.Paragraphs(index).Style = style
        return doc

    def save(doc, name):
        path = os.path.join(out_dir, name + ".docx")
        doc.TrackRevisions = False
        retry(doc.SaveAs2, path, 16)
        doc.Close(0)
        print(f"{name}: {body_of(path)}")

    try:

        # 1, 2. "First" | "Second": Backspace at the start of Second, Delete at the end of First.
        for name, where, key in (("backspace", 6, "backspace"), ("delete", 5, "delete")):
            doc = new_doc(["First", "Second"])
            doc.TrackRevisions = True
            word.Selection.SetRange(where, where)
            word.Selection.TypeBackspace() if key == "backspace" else word.Selection.Delete(WD_CHARACTER, 1)
            word.Selection.TypeText("X")
            save(doc, f"join_{name}")
        # 3. A heading and a centred normal paragraph: Backspace at the start of the second.
        doc = new_doc(["Head", "Body"], [HEADING_1, NORMAL])
        doc.Paragraphs(2).Alignment = 1
        doc.TrackRevisions = True
        word.Selection.SetRange(5, 5)
        word.Selection.TypeBackspace()
        save(doc, "join_heading_body")
        # 4. An empty first paragraph: Backspace at the start of the second.
        doc = new_doc(["", "Body"])
        doc.TrackRevisions = True
        word.Selection.SetRange(1, 1)
        word.Selection.TypeBackspace()
        save(doc, "join_empty_first")
        # 5. A mark inserted while tracking ("one" + tracked Enter + "two"): Backspace at the start of "two".
        doc = new_doc(["onetwo"])
        doc.TrackRevisions = True
        word.Selection.SetRange(3, 3)
        word.Selection.TypeParagraph()
        word.Selection.TypeBackspace()
        save(doc, "join_inserted_mark")
        # 6-8. "First" | "Second" | "Third", "rst¶Sec" (2..9) selected: type X, Delete, Enter.
        for name in ("type", "delete", "enter"):
            doc = new_doc(["First", "Second", "Third"])
            doc.TrackRevisions = True
            word.Selection.SetRange(2, 9)
            if name == "type":
                word.Selection.TypeText("X")
            elif name == "delete":
                word.Selection.Delete(WD_CHARACTER, 1)
            else:
                word.Selection.TypeParagraph()
            save(doc, f"range_{name}")
        # 9. Over three paragraphs: "rst¶Second¶Th" (2..15) deleted.
        doc = new_doc(["First", "Second", "Third"])
        doc.TrackRevisions = True
        word.Selection.SetRange(2, 15)
        word.Selection.Delete(WD_CHARACTER, 1)
        save(doc, "range_delete_three")
        # 10. A whole paragraph with its mark ("Second¶", 6..13) deleted.
        doc = new_doc(["First", "Second", "Third"])
        doc.TrackRevisions = True
        word.Selection.SetRange(6, 13)
        word.Selection.Delete(WD_CHARACTER, 1)
        save(doc, "range_delete_whole_paragraph")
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
