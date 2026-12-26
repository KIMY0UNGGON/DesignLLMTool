"""Measure Word 16's change navigation across stories (493, word-review-model.md §6)."""
from pathlib import Path
import sys
import tempfile

import win32com.client

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "tests/word-oracle"))
import review_edit_cases as rc
from review_fix_cases import STORY_CASE
from review_one_cases import all_markup


def fixture(path):
    rc.CT_TYPES["word/footer1.xml"] = rc.CT_MAIN + ".footer+xml"
    parts = dict(STORY_CASE["parts"])
    parts["word/footer1.xml"] = f'<w:ftr {rc.NS}>{rc.P(rc.INS(rc.R("footer")))}</w:ftr>'
    rels = STORY_CASE["rels"] + [("rIdB", "footer", "footer1.xml", False)]
    body = rc.P(rc.R("start ") + rc.INS(rc.R("first"))) + STORY_CASE["body"].replace(
        "<w:sectPr>", rc.P(rc.INS(rc.R("last")) + rc.R(" end")) + "<w:sectPr>"
    ).replace("</w:sectPr>", '<w:footerReference w:type="default" r:id="rIdB"/></w:sectPr>')
    rc.write_docx(path, body, parts, rels)


def walk(word, path, command):
    doc = rc.open_doc(word, str(path))
    try:
        all_markup(doc)
        sel = doc.ActiveWindow.Selection
        start = doc.Content.End - 1 if "Previous" in command else 0
        sel.SetRange(start, start)
        if command == "NextChangeOrComment":
            basic = word.WordBasic
            basic._FlagAsMethod("NextChangeOrComment")
        stops = []
        for _ in range(18):
            if command.startswith("Review"):
                word.CommandBars.ExecuteMso(command)
            elif command.endswith("Revision"):
                getattr(sel, command)(False)
            else:
                basic.NextChangeOrComment()
            stop = (sel.StoryType, sel.Start, sel.End, str(sel.Text))
            stops.append(stop)
            if stop in stops[:-1]:
                break
        return stops
    finally:
        doc.Close(0)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="word-nav-") as folder:
        path = Path(folder) / "stories.docx"
        fixture(path)
        word = win32com.client.DispatchEx("Word.Application")
        try:
            word.Visible = False
            word.DisplayAlerts = 0
            print(word.Version, word.Build)
            stops = {}
            for command in ("NextRevision", "PreviousRevision", "ReviewNextChange", "ReviewPreviousChange", "NextChangeOrComment"):
                stops[command] = walk(word, path, command)
                print(command, stops[command], flush=True)
            forward = stops["ReviewNextChange"]
            assert forward == stops["NextChangeOrComment"]
            assert [s[0] for s in forward] == [1, 1, 7, 7, 9, 5, 2, 3, 1] and forward[-1] == forward[0]
            first, last, *outside = forward[:-1]
            assert stops["ReviewPreviousChange"] == [last, first, *reversed(outside), last]
            assert stops["NextRevision"] == [first, last, last]
            assert stops["PreviousRevision"] == [last, first, first]
        finally:
            word.Quit(0)
