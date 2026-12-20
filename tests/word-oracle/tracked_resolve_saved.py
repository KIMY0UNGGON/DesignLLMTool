"""Rejects and accepts, in Word, the tracked changes of DOCX files that DesignLLMTool saved (record 414b).

Each file of FOLDER that has tracked changes is opened twice, read-only, in Word's own hidden instance (DispatchEx, alerts
off; the document window exists, which `Revisions.AcceptAll` needs, while the application stays hidden): once for
`Revisions.RejectAll`, once for `Revisions.AcceptAll`. For the file as opened and after each, the first paragraph's text,
`Revisions.Count`, `Hyperlinks.Count` and the field codes Word reads are printed; after each, a copy is saved to OUT_DIR and
the number of `w:hyperlink`, `w:fldChar` and `w:fldSimple` elements of its first paragraph is printed (an empty `w:hyperlink`
left by Accept All shows as a link without text). A file Word cannot open, or opens only by repairing it, is printed as FAILED.
Only that instance is closed (its PID is killed if Quit fails).

Usage: python -I -u tracked_resolve_saved.py FOLDER OUT_DIR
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


def first_paragraph(path):
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
    match = re.search(r"<w:p[ >].*?</w:p>", xml[xml.index("<w:body>"):], re.S)
    return match.group(0) if match else ""


def main():
    folder, out_dir = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    os.makedirs(out_dir, exist_ok=True)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0

    def state(doc):
        codes = [doc.Fields(i).Code.Text for i in range(1, doc.Fields.Count + 1)]
        return f"text={doc.Paragraphs(1).Range.Text.rstrip(chr(13))!r} revisions={doc.Revisions.Count} links={doc.Hyperlinks.Count} codes={codes}"

    try:
        for name in sorted(os.listdir(folder)):
            if not name.endswith(".docx"):
                continue
            path = os.path.join(folder, name)
            for resolve in ("reject", "accept"):
                try:
                    # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, ..., Visible (12th), OpenAndRepair (13th).
                    doc = retry(word.Documents.Open, path, False, True, False, "", "", False, "", "", 0, 0, True, False)
                except pythoncom.com_error as error:
                    print(f"{name}: FAILED {error.excepinfo[2] if error.excepinfo else error}")
                    break
                if doc.Revisions.Count == 0:
                    doc.Close(0)
                    break
                opened = state(doc)
                if resolve == "reject":
                    doc.Revisions.RejectAll()
                else:
                    doc.Revisions.AcceptAll()
                copy = os.path.join(out_dir, f"{name[:-5]}_{resolve}.docx")
                retry(doc.SaveAs2, copy, 16)
                p = first_paragraph(copy)
                counts = f"hyperlink={p.count('<w:hyperlink')} fldChar={p.count('<w:fldChar')} fldSimple={p.count('<w:fldSimple')}"
                if resolve == "reject":
                    print(f"{name}: opened {opened}")
                print(f"  {resolve}: {state(doc)} {counts}")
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
