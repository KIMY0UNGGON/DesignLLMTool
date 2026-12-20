"""What Word's Enter, Backspace at a paragraph's start and Delete at its end do to paragraphs and their properties (record 386).

Synthetic documents only. Enter is `Selection.TypeParagraph`, Backspace `Selection.TypeBackspace`, Delete
`Selection.Delete(wdCharacter, 1)` (what the macro recorder records for the keys). Word runs in its own hidden instance
(DispatchEx); only that instance is closed. One line per case: the paragraphs after the key as
text | style | alignment | list | first-line indent | bold of the paragraph mark, and the text typed after the key lands in.
"""
import sys
import time

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
WD_CHARACTER = 1
HEADING_1 = -2
NORMAL = -1
CENTER = 1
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
        rows.append(f"[{text!r} | {p.Style.NameLocal} | align={p.Alignment} | list={r.ListFormat.ListString!r} type={r.ListFormat.ListType} | first={p.FirstLineIndent:g} left={p.LeftIndent:g} | markbold={mark.Font.Bold}]")
    return " ".join(rows)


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
    if numbered:
        r = doc.Range(doc.Paragraphs(numbered[0]).Range.Start, doc.Paragraphs(numbered[-1]).Range.End)
        r.ListFormat.ApplyNumberDefault()
        # Word leaves an empty paragraph out of a numbered range: it joins the list from its neighbour.
        template = doc.Paragraphs(numbered[0]).Range.ListFormat.ListTemplate
        for i in numbered:
            q = doc.Paragraphs(i).Range
            if q.ListFormat.ListType == 0:
                q.ListFormat.ApplyListTemplate(template, True)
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
    cases = [
        ("enter end of heading", [P("Head", HEADING_1)], 1, -1, "enter"),
        ("enter middle of heading", [P("Head", HEADING_1)], 1, 2, "enter"),
        ("enter start of heading", [P("Head", HEADING_1)], 1, 0, "enter"),
        ("enter end of centered bold normal", [P("Body", NORMAL, CENTER, True)], 1, -1, "enter"),
        ("enter end of centered heading", [P("Head", HEADING_1, CENTER)], 1, -1, "enter"),
        ("enter end of list item", [P("one", listed=True), P("two", listed=True)], 1, -1, "enter"),
        ("enter middle of list item", [P("one", listed=True), P("two", listed=True)], 1, 1, "enter"),
        ("enter in empty last list item", [P("one", listed=True), P("", listed=True)], 2, 0, "enter"),
        ("enter in empty middle list item", [P("one", listed=True), P("", listed=True), P("three", listed=True)], 2, 0, "enter"),
        ("enter in empty normal", [P("a"), P(""), P("c")], 2, 0, "enter"),
        ("backspace: normal left + heading center", [P("Body"), P("Head", HEADING_1, CENTER)], 2, 0, "backspace"),
        ("backspace: heading + normal center", [P("Head", HEADING_1), P("Body", NORMAL, CENTER)], 2, 0, "backspace"),
        ("backspace: empty normal + heading", [P(""), P("Head", HEADING_1, CENTER)], 2, 0, "backspace"),
        ("backspace: heading + empty normal", [P("Head", HEADING_1), P("", NORMAL, CENTER)], 2, 0, "backspace"),
        ("backspace: start of second list item", [P("one", listed=True), P("two", listed=True)], 2, 0, "backspace"),
        ("backspace: start of first list item", [P("one", listed=True), P("two", listed=True)], 1, 0, "backspace"),
        ("backspace: normal + first-line indented", [P("Body"), P("Indented", first=36)], 2, 0, "backspace"),
        ("backspace: bold mark + plain", [P("Bold", bold=True), P("Plain")], 2, 0, "backspace"),
        ("delete: normal left + heading center", [P("Body"), P("Head", HEADING_1, CENTER)], 1, -1, "delete"),
        ("delete: heading + normal center", [P("Head", HEADING_1), P("Body", NORMAL, CENTER)], 1, -1, "delete"),
        ("delete: empty normal + heading", [P(""), P("Head", HEADING_1, CENTER)], 1, -1, "delete"),
        ("delete: heading + empty normal", [P("Head", HEADING_1), P("", NORMAL, CENTER)], 1, -1, "delete"),
        ("delete: normal + list item", [P("Body"), P("two", listed=True)], 1, -1, "delete"),
        ("delete: list item + normal", [P("one", listed=True), P("Body", NORMAL, CENTER)], 1, -1, "delete"),
    ]
    try:
        for name, paragraphs, paragraph, offset, key in cases:
            doc = new_doc(word, paragraphs)
            if "empty" in name and "list" in name:
                print(f"  before {name}: {describe(doc)}")
            selection = word.Selection
            where = at(doc, paragraph, offset)
            selection.SetRange(where, where)
            if key == "enter":
                selection.TypeParagraph()
            elif key == "backspace":
                selection.TypeBackspace()
            else:
                selection.Delete(WD_CHARACTER, 1)
            selection.TypeText("X")
            print(f"{name}: {describe(doc)}")
            doc.Close(0)
        # Enter in a table cell.
        doc = retry(word.Documents.Add)
        table = doc.Tables.Add(doc.Range(0, 0), 1, 2)
        table.Cell(1, 1).Range.Text = "cell"
        r = table.Cell(1, 1).Range
        word.Selection.SetRange(r.End - 1, r.End - 1)
        word.Selection.TypeParagraph()
        word.Selection.TypeText("X")
        print(f"enter in table cell: cell paragraphs={table.Cell(1, 1).Range.Paragraphs.Count} tables={doc.Tables.Count} rows={table.Rows.Count} text={table.Cell(1, 1).Range.Text!r}")
        doc.Close(0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


if __name__ == "__main__":
    sys.exit(main())
