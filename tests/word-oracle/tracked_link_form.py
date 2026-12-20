"""How Word reads a link deleted as `<w:hyperlink><w:del><w:r><w:delText>..</w:delText></w:r></w:del></w:hyperlink>`, the form
DesignLLMTool writes (record 414; Word itself writes a deleted `HYPERLINK` field instead, `tracked_object_delete.py`).

FILE is a DOCX that DesignLLMTool saved. It is opened twice, read-only, in Word's own hidden instance (DispatchEx, alerts
off): the first time the revisions (count and type: 2 is a deletion), the paragraph's text and the links are printed, then
`Revisions.AcceptAll` and the same, with the cleaned `w:body` of a copy saved to OUT_DIR; the second time `RejectAll` and the
same. Only that instance is closed (its PID is killed if Quit fails).

Usage: python -I -u tracked_link_form.py FILE OUT_DIR
"""
import os
import subprocess
import sys

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paragraph_range_objects import retry, word_pids, body_of  # noqa: E402


def main():
    source, out_dir = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    os.makedirs(out_dir, exist_ok=True)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0

    def state(doc):
        types = [doc.Revisions(i + 1).Type for i in range(doc.Revisions.Count)]
        return f"text={doc.Paragraphs(1).Range.Text!r} revisions={types} links={doc.Hyperlinks.Count}"

    try:
        for resolve in ("accept", "reject"):
            # Documents.Open(FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, PasswordDocument, PasswordTemplate,
            # Revert, WritePasswordDocument, WritePasswordTemplate, Format, Encoding, Visible, OpenAndRepair=False)
            # The document window must exist for Revisions.AcceptAll (the application stays hidden).
            doc = retry(word.Documents.Open, source, False, True, False, "", "", False, "", "", 0, 0, True, False)
            print(f"opened: {state(doc)}")
            if resolve == "accept":
                doc.Revisions.AcceptAll()
            else:
                doc.Revisions.RejectAll()
            path = os.path.join(out_dir, f"link_{resolve}.docx")
            retry(doc.SaveAs2, path, 16)
            body = body_of(path)
            print(f"{resolve}: {state(doc)} hyperlink_elements={body.count('<w:hyperlink')}\n  {body}")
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
