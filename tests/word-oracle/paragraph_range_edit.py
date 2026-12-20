"""What Word does to paragraphs when a selection across paragraphs is typed over, deleted or replaced by Enter (record 388).

Synthetic documents only. The selection is `Selection.SetRange`; typing is `Selection.TypeText`, Delete `Selection.Delete()`,
Backspace `Selection.TypeBackspace()`, Enter `Selection.TypeParagraph()` (what the macro recorder records for the keys).
Word runs in its own hidden instance (DispatchEx); only that instance is closed. One line per case: the paragraphs after it
as text | style | alignment | list | first-line indent | bold of the paragraph mark, and the bold of the typed "X".
"""
import sys
import time

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
HEADING_1 = -2
NORMAL = -1
CENTER = 1
RIGHT = 2
LEFT = 0


def retry(call, *args):
    for _ in range(100):
        try:
            return call(*args)
        except pythoncom.com_error as error:
            if error.hresult != RPC_E_CALL_REJECTED:
                raise
            time.sleep(0.1)
    raise RuntimeError("Word kept rejecting the call")


def describe(doc):
    rows = []
    for index in range(1, doc.Paragraphs.Count + 1):
        p = doc.Paragraphs(index)
        r = p.Range
        text = r.Text.rstrip("\r\x07")
        mark = doc.Range(r.End - 1, r.End)
        rows.append(f"[{text!r} | {p.Style.NameLocal} | align={p.Alignment} | list={r.ListFormat.ListString!r} | first={p.FirstLineIndent:g} | markbold={mark.Font.Bold}]")
    found = doc.Content.Text.find("X")
    x_bold = doc.Range(found, found + 1).Font.Bold if found >= 0 else None
    return " ".join(rows) + f" X.bold={x_bold}"


def new_doc(word, paragraphs):
    """paragraphs: (text, style, align, bold, list, first_line_indent)."""
    doc = retry(word.Documents.Add)
    doc.Content.Text = "\r".join(p[0] for p in paragraphs)
    for index, (text, style, align, bold, listed, first) in enumerate(paragraphs, start=1):
        p = doc.Paragraphs(index)
        p.Style = style
        p.Alignment = align
        if bold:
            p.Range.Font.Bold = True
        if first:
            p.FirstLineIndent = first
    numbered = [i for i, p in enumerate(paragraphs, start=1) if p[4]]
    for i in numbered:
        doc.Paragraphs(i).Range.ListFormat.ApplyNumberDefault()
    return doc


def at(doc, paragraph, offset):
    r = doc.Paragraphs(paragraph).Range
    return r.Start + (offset if offset >= 0 else (r.End - r.Start - 1))


def main():
    pythoncom.CoInitialize()
    word = win32com.client.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    P = lambda text, style=NORMAL, align=LEFT, bold=False, listed=False, first=0: (text, style, align, bold, listed, first)
    two = [P("Body"), P("Head", HEADING_1, CENTER)]
    two_rev = [P("Head", HEADING_1, CENTER), P("Body", NORMAL, RIGHT)]
    three = [P("Body"), P("Item", listed=True), P("Head", HEADING_1, CENTER)]
    bold_first = [P("Bold", bold=True), P("Plain", NORMAL, CENTER)]
    # (name, paragraphs, (paragraph, offset) start, (paragraph, offset) end, action); offset -1 = before the mark.
    cases = [
        ("type: normal[2] .. heading[2]", two, (1, 2), (2, 2), "type"),
        ("type: heading[2] .. normal-right[2]", two_rev, (1, 2), (2, 2), "type"),
        ("delete: normal[2] .. heading[2]", two, (1, 2), (2, 2), "delete"),
        ("delete: heading[2] .. normal-right[2]", two_rev, (1, 2), (2, 2), "delete"),
        ("backspace: heading[2] .. normal-right[2]", two_rev, (1, 2), (2, 2), "backspace"),
        ("enter: heading[2] .. normal-right[2]", two_rev, (1, 2), (2, 2), "enter"),
        ("type: normal[2] .. list .. heading[2]", three, (1, 2), (3, 2), "type"),
        ("type: heading[0] .. normal-right[2]", two_rev, (1, 0), (2, 2), "type"),
        ("type: heading[2] .. normal-right end", two_rev, (1, 2), (2, -1), "type"),
        ("type: heading[2] .. start of normal-right", two_rev, (1, 2), (2, 0), "type"),
        ("type: bold[2] .. plain-center[2]", bold_first, (1, 2), (2, 2), "type"),
        ("type: heading end-mark .. normal-right[2]", two_rev, (1, -1), (2, 2), "type"),
        ("delete: normal[2] .. normal[2] (same)", [P("Body"), P("Next")], (1, 2), (2, 2), "delete"),
        ("delete: normal[2] .. normal-center[2]", [P("Body"), P("Next", NORMAL, CENTER)], (1, 2), (2, 2), "delete"),
        ("delete: normal[2] .. normal .. normal[2]", [P("Body"), P("Mid"), P("Next")], (1, 2), (3, 2), "delete"),
        ("backspace: normal[2] .. normal[2] (same)", [P("Body"), P("Next")], (1, 2), (2, 2), "backspace"),
        ("enter: normal[2] .. normal[2] (same)", [P("Body"), P("Next")], (1, 2), (2, 2), "enter"),
        ("delete-key: heading[2] .. normal-right[2]", two_rev, (1, 2), (2, 2), "deletekey"),
    ]
    try:
        for name, paragraphs, start, end, action in cases:
            doc = new_doc(word, paragraphs)
            selection = word.Selection
            selection.SetRange(at(doc, *start), at(doc, *end))
            if action == "type":
                selection.TypeText("X")
            elif action == "delete":
                selection.Delete()
                selection.TypeText("X")
            elif action == "deletekey":
                selection.Delete(1, 1)
                selection.TypeText("X")
            elif action == "backspace":
                selection.TypeBackspace()
                selection.TypeText("X")
            else:
                selection.TypeParagraph()
                selection.TypeText("X")
            print(f"{name}: {describe(doc)}")
            doc.Close(0)
        # The built-in command the Delete key runs (WordBasic EditClear, invoked by DISPID: pywin32 does not find WordBasic's
        # names in a Korean Word), with no argument, -1 (Backspace) and 1, and through Application.Run.
        print(f"SmartParaSelection={word.Options.SmartParaSelection} SmartCutPaste={word.Options.SmartCutPaste}")
        for label, args in (("EditClear", ()), ("EditClear -1", (-1,)), ("EditClear 1", (1,)), ("Run EditClear", None)):
            doc = new_doc(word, [P("Body"), P("Next")])
            word.Selection.SetRange(at(doc, 1, 2), at(doc, 2, 2))
            selected = word.Selection.Text
            if args is None:
                word.Run("EditClear")
            else:
                basic = word.WordBasic._oleobj_
                basic.Invoke(basic.GetIDsOfNames("EditClear"), 0, pythoncom.DISPATCH_METHOD, False, *args)
            print(f"{label} over {selected!r}: {describe(doc)}")
            doc.Close(0)
        # 모두 선택 (Ctrl+A, the whole story) typed over, and deleted.
        for action in ("type", "delete", "enter"):
            doc = new_doc(word, two_rev + [P("Tail", NORMAL, CENTER)])
            word.Selection.WholeStory()
            if action == "type":
                word.Selection.TypeText("X")
            elif action == "delete":
                word.Selection.Delete()
                word.Selection.TypeText("X")
            else:
                word.Selection.TypeParagraph()
                word.Selection.TypeText("X")
            print(f"select all + {action}: {describe(doc)}")
            doc.Close(0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


if __name__ == "__main__":
    sys.exit(main())
