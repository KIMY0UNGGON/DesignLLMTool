"""What Word does to paragraphs when text with paragraph marks is pasted into a paragraph (record 389).

Synthetic documents only. A formatted paste is `Range.FormattedText = source.FormattedText` (what Paste keeps from the
source, without the system clipboard); a plain-text paste is `Range.InsertAfter` of text with "\r", and, for comparison,
`Selection.TypeText` / `TypeParagraph`. Word runs in its own hidden instance (DispatchEx); only that instance is closed.
One line per case: the paragraphs after it as text | style | alignment | bold of the first character.
"""
import time

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
HEADING_1 = -2
HEADING_2 = -3
NORMAL = -1
LEFT, CENTER, RIGHT = 0, 1, 2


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
        bold = doc.Range(r.Start, r.Start + 1).Font.Bold
        rows.append(f"[{text!r}|{p.Style.NameLocal}|a={p.Alignment}|b={bold}]")
    return " ".join(rows)


def new_doc(word):
    doc = retry(word.Documents.Add)
    doc.Content.Text = "Head\rBody text\rDest line\rLast"
    for index, (style, align) in enumerate([(HEADING_1, CENTER), (NORMAL, RIGHT), (HEADING_2, LEFT), (NORMAL, LEFT)], start=1):
        doc.Paragraphs(index).Style = style
        doc.Paragraphs(index).Alignment = align
    body = doc.Paragraphs(2).Range
    doc.Range(body.Start, body.Start + 4).Font.Bold = True
    return doc


def at(doc, paragraph, offset):
    r = doc.Paragraphs(paragraph).Range
    return r.Start + (offset if offset >= 0 else (r.End - r.Start - 1))


def main():
    pythoncom.CoInitialize()
    word = win32com.client.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    sources = {
        "ad|Body": lambda d: d.Range(at(d, 1, 2), at(d, 2, 4)),
        "Body text|": lambda d: d.Paragraphs(2).Range,
        "Head|Body text|": lambda d: d.Range(d.Paragraphs(1).Range.Start, d.Paragraphs(2).Range.End),
        "ad|": lambda d: d.Range(at(d, 1, 2), d.Paragraphs(1).Range.End),
        "Body text": lambda d: d.Range(at(d, 2, 0), at(d, 2, -1)),
    }
    targets = {
        "mid": lambda d: (at(d, 3, 4), at(d, 3, 4)),
        "start": lambda d: (at(d, 3, 0), at(d, 3, 0)),
        "end": lambda d: (at(d, 3, -1), at(d, 3, -1)),
        "over Dest..La": lambda d: (at(d, 3, 4), at(d, 4, 2)),
    }
    try:
        print("before:", describe(new_doc(word)))
        for source_name, source in sources.items():
            for target_name, target in targets.items():
                doc = new_doc(word)
                start, end = target(doc)
                doc.Range(start, end).FormattedText = source(doc).FormattedText
                print(f"formatted {source_name!r} -> {target_name}: {describe(doc)}")
                doc.Close(0)
        for target_name, target in targets.items():
            doc = new_doc(word)
            start, end = target(doc)
            r = doc.Range(start, end)
            r.Text = ""
            r.InsertAfter("X\rY")
            print(f"plain 'X|Y' -> {target_name}: {describe(doc)}")
            doc.Close(0)
            doc = new_doc(word)
            start, end = target(doc)
            r = doc.Range(start, end)
            r.Text = ""
            r.InsertAfter("X\r")
            print(f"plain 'X|' -> {target_name}: {describe(doc)}")
            doc.Close(0)
            doc = new_doc(word)
            start, end = target(doc)
            doc.Range(start, end).Select()
            word.Selection.TypeText("X")
            word.Selection.TypeParagraph()
            word.Selection.TypeText("Y")
            print(f"typed 'X|Y' -> {target_name}: {describe(doc)}")
            doc.Close(0)
    finally:
        word.Quit(0)


if __name__ == "__main__":
    main()
