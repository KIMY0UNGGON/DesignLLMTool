"""Where Word's caret stands at a field's edge after the arrow keys, and what Backspace and typing do there (record 415).

Each case is the paragraph "A" + field + "B" (and "Next"), made in Word: `quote` is a `QUOTE "LMN"` field, `link` a
`Hyperlinks.Add` link "LMN" (Word holds it as a `HYPERLINK` field). The caret is set with `Selection.SetRange`, moved with
`Selection.MoveLeft` / `MoveRight` (one character, as the arrow keys); then Backspace (`Selection.TypeBackspace`) or typing
"X" (`Selection.TypeText`).

For each case the caret's place is printed before Backspace, named against the field: `before` (after "A", before the
field's begin character), `result` (the start of its result, after the separator), `in+1` (after the result's first letter),
`end` (after the result's last letter, before the end character), `after` (after the end character). After Backspace the
paragraph text, the selection's place (`field` when it is the whole field) and `Fields.Count` are printed; after typing, the
paragraph text and the field's result text (X typed inside the field shows in it).

Synthetic documents only, made in Word's own hidden instance (DispatchEx, alerts off); only that instance is closed (its PID
is killed if Quit fails).

Usage: python -I -u field_result_start_keys.py
"""
import os
import subprocess
import sys

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paragraph_range_objects import retry, word_pids  # noqa: E402

WD_CHARACTER = 1

# (name, where the caret is set, the arrow moves before the key)
CASES = [
    ("set_result", "result", []),
    ("set_before", "before", []),
    ("left_from_in+1", "in+1", ["left"]),
    ("right_from_before", "before", ["right"]),
    ("left_from_after", "after", ["left"]),
    ("left_twice_from_after", "after", ["left", "left"]),
    ("right_from_start", "start", ["right"]),
    ("right_twice_from_start", "start", ["right", "right"]),
    ("left_from_end", "end", ["left", "left"]),
    ("type_set_result", "result", []),
    ("type_set_before", "before", []),
    ("type_left_from_in+1", "in+1", ["left"]),
    ("type_right_from_start", "start", ["right"]),
]


def main():
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0

    def make(kind):
        doc = retry(word.Documents.Add)
        doc.Content.Text = "AB\rNext"
        r = doc.Range(1, 1)
        if kind == "quote":
            doc.Fields.Add(r, -1, 'QUOTE "LMN"', False)
        else:
            doc.Hyperlinks.Add(r, "http://example.com/", "", "", "LMN")
        return doc

    def places(doc):
        field = doc.Fields(1)
        result = field.Result
        p = doc.Paragraphs(1).Range
        return {
            "start": p.Start,
            "before": p.Start + 1,
            "result": result.Start,
            "in+1": result.Start + 1,
            "end": result.End,
            "after": p.End - 2,
        }

    def name_of(doc, position):
        names = [name for name, at in places(doc).items() if at == position]
        return "/".join(names) if names else str(position)

    try:
        for kind in ("quote", "link"):
            for name, start, moves in CASES:
                doc = make(kind)
                at = places(doc)
                whole = (at["before"], at["after"])
                s = word.Selection
                s.SetRange(at[start], at[start])
                for move in moves:
                    if move == "left":
                        s.MoveLeft(WD_CHARACTER, 1)
                    else:
                        s.MoveRight(WD_CHARACTER, 1)
                caret = name_of(doc, s.Start)
                if name.startswith("type"):
                    s.TypeText("X")
                    text = doc.Paragraphs(1).Range.Text.rstrip("\r")
                    print(f"{kind} {name}: caret={caret} -> text={text!r} result={doc.Fields(1).Result.Text!r} fields={doc.Fields.Count}")
                    doc.Close(0)
                    continue
                s.TypeBackspace()
                selection = "field" if (s.Start, s.End) == whole else f"{name_of(doc, s.Start)}..{name_of(doc, s.End)}"
                text = doc.Paragraphs(1).Range.Text.rstrip("\r")
                print(f"{kind} {name}: caret={caret} -> text={text!r} selection={selection} fields={doc.Fields.Count}")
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
