"""Where Word's Ctrl+Left / Ctrl+Right (Selection.MoveLeft/MoveRight by wdWord) put the caret at a paragraph edge (record 385).

Synthetic document only: two paragraphs "alpha beta" and "gamma delta". Word runs in its own hidden instance (DispatchEx); only
the process this script started is closed. Prints one line per case: the start caret and where the move left it, as
(paragraph number, character offset in the paragraph).
"""
import sys
import time

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
WD_WORD = 2
WD_CHARACTER = 1


def retry(call, *args):
    for _ in range(100):
        try:
            return call(*args)
        except pythoncom.com_error as error:
            if error.hresult != RPC_E_CALL_REJECTED:
                raise
            time.sleep(0.1)
    raise RuntimeError("Word kept rejecting the call")


def where(doc, position):
    for index in range(1, doc.Paragraphs.Count + 1):
        paragraph = doc.Paragraphs(index).Range
        if paragraph.Start <= position < paragraph.End or (index == doc.Paragraphs.Count and position == paragraph.End):
            return (index, position - paragraph.Start)
    return (None, position)


def main():
    pythoncom.CoInitialize()
    word = win32com.client.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    try:
        doc = retry(word.Documents.Add)
        doc.Content.Text = "alpha beta\rgamma delta"
        p1 = doc.Paragraphs(1).Range
        p2 = doc.Paragraphs(2).Range
        cases = [
            ("ctrl+left at start of p2", p2.Start, "left", WD_WORD),
            ("ctrl+left at 'delta'", p2.Start + 6, "left", WD_WORD),
            ("ctrl+right at 'beta'", p1.Start + 6, "right", WD_WORD),
            ("ctrl+right at end of p1 text", p1.End - 1, "right", WD_WORD),
            ("left at start of p2", p2.Start, "left", WD_CHARACTER),
            ("right at end of p1 text", p1.End - 1, "right", WD_CHARACTER),
        ]
        for name, start, direction, unit in cases:
            selection = word.Selection
            selection.SetRange(start, start)
            if direction == "left":
                selection.MoveLeft(unit, 1)
            else:
                selection.MoveRight(unit, 1)
            print(f"{name}: from {where(doc, start)} to {where(doc, selection.Start)}")
        doc.Close(0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


if __name__ == "__main__":
    sys.exit(main())
