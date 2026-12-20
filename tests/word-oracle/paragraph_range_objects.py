"""What Word does to a selection across paragraphs that holds a table or a picture, crosses table cells or a section break,
or is the whole of a document with several sections; and Backspace after a paragraph mark that is already a tracked
deletion (record 396).

Synthetic documents only, made in Word's own hidden instance (DispatchEx, alerts off); only that instance is closed (its PID
is killed if Quit fails). The selection is `Selection.SetRange`; typing is `Selection.TypeText`, Delete
`Selection.Delete(wdCharacter, 1)`, Backspace `Selection.TypeBackspace`, Enter `Selection.TypeParagraph`. Each case is saved
as DOCX to OUT_DIR and the `w:body` of `word/document.xml` is printed, less `w:rsid*` / `w14:*Id` attributes, `w:lang`,
`w:proofErr`, the `_GoBack` bookmark, author/date and the drawing's inner XML.

Usage: python -I paragraph_range_objects.py OUT_DIR
"""
import struct
import os
import re
import subprocess
import sys
import time
import zipfile
import zlib

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
WD_CHARACTER = 1
WD_SECTION_NEW_PAGE = 2
LANDSCAPE = 1
def png():
    """A 4x4 red PNG."""
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    rows = b"".join(b"\x00" + b"\xff\x00\x00" * 4 for _ in range(4))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 4, 4, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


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
    body = xml[xml.index("<w:body>") + 8: xml.index("</w:body>")]
    body = re.sub(r' (w:rsid\w*|w14:paraId|w14:textId|w:author|w:date)="[^"]*"', "", body)
    body = re.sub(r"<w:lang [^>]*/>|<w:proofErr [^>]*/>", "", body)
    body = re.sub(r'<w:bookmarkStart w:id="\d+" w:name="_GoBack"/><w:bookmarkEnd w:id="\d+"/>', "", body)
    body = re.sub(r"<w:drawing>.*?</w:drawing>", "<w:drawing/>", body)
    body = re.sub(r"<w:pgMar [^>]*/>|<w:cols [^>]*/>|<w:docGrid [^>]*/>", "", body)
    body = re.sub(r"<w:tblPr>.*?</w:tblPr>|<w:tblGrid>.*?</w:tblGrid>|<w:tcPr>.*?</w:tcPr>", "", body)
    body = re.sub(r"<w:rPr></w:rPr>|<w:pPr></w:pPr>", "", body)
    return body


def main():
    out_dir = os.path.abspath(sys.argv[1])
    os.makedirs(out_dir, exist_ok=True)
    picture = os.path.join(out_dir, "dot.png")
    with open(picture, "wb") as f:
        f.write(png())
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    sel = lambda: word.Selection

    def new_doc(texts):
        doc = retry(word.Documents.Add)
        doc.Content.Text = "\r".join(texts)
        return doc

    def at(doc, paragraph, offset):
        return doc.Paragraphs(paragraph).Range.Start + offset

    def with_table(texts, row_paragraph, cells):
        """`texts` with paragraph `row_paragraph` (1-based) turned into a one-row table of `cells`."""
        doc = new_doc(texts)
        r = doc.Paragraphs(row_paragraph).Range
        doc.Range(r.Start, r.End - 1).Text = "\t".join(cells)
        doc.Paragraphs(row_paragraph).Range.ConvertToTable("\t", 1, len(cells))
        return doc

    def with_picture(texts, paragraph, offset):
        doc = new_doc(texts)
        r = doc.Range(at(doc, paragraph, offset), at(doc, paragraph, offset))
        doc.InlineShapes.AddPicture(picture, False, True, r)
        return doc

    def act(action):
        s = sel()
        if action == "type":
            s.TypeText("X")
        elif action == "delete":
            s.Delete(WD_CHARACTER, 1)
        elif action == "backspace":
            s.TypeBackspace()
        elif action == "enter":
            s.TypeParagraph()

    def save(doc, name, extra=""):
        path = os.path.join(out_dir, name + ".docx")
        doc.TrackRevisions = False
        retry(doc.SaveAs2, path, 16)
        sections = doc.Sections.Count
        doc.Close(0)
        print(f"{name}: sections={sections} {extra}{body_of(path)}")

    def with_grid(rows):
        """"Body", a table of `rows` (lists of cell texts), "Next"."""
        doc = new_doc(["Body"] + ["\t".join(row) for row in rows] + ["Next"])
        start, end = doc.Paragraphs(2).Range.Start, doc.Paragraphs(1 + len(rows)).Range.End
        doc.Range(start, end).ConvertToTable("\t", len(rows), len(rows[0]))
        return doc

    def more():
        grid = [["a1", "b1", "c1"], ["a2", "b2", "c2"]]
        # Two cells of one row (not the whole row), two cells of one column, and a whole row. Backspace over cells of a table of
        # two rows is left out: Word stopped there (the hidden instance hung, presumably on a dialog).
        for name, (r1, c1), (r2, c2), actions in (
            ("row_part", (1, 1), (1, 2), ("type", "delete")),
            ("column", (1, 1), (2, 1), ("type", "delete")),
            ("whole_row", (1, 1), (1, 3), ("type", "delete")),
        ):
            for action in actions:
                doc = with_grid(grid)
                t = doc.Tables(1)
                sel().SetRange(t.Cell(r1, c1).Range.Start + 1, t.Cell(r2, c2).Range.Start + 1)
                info = f"selected={sel().Text!r} cells={sel().Cells.Count} "
                act(action)
                save(doc, f"grid_{name}_{action}", info)
        # From the paragraph before into the first row of a two-row table; from its first row out to the paragraph after.
        for name, into in (("before_into_first_row", True), ("first_row_into_after", False)):
            for action in ("type", "delete"):
                doc = with_grid(grid)
                t = doc.Tables(1)
                if into:
                    sel().SetRange(at(doc, 1, 2), t.Cell(1, 2).Range.Start + 1)
                else:
                    sel().SetRange(t.Cell(1, 2).Range.Start + 1, at(doc, doc.Paragraphs.Count, 2))
                info = f"selected={sel().Text!r} "
                act(action)
                save(doc, f"{name}_{action}", info)
        # A first cell of two paragraphs: p1[1] .. b1[1], typed over.
        doc = with_grid(grid)
        t = doc.Tables(1)
        doc.Range(t.Cell(1, 1).Range.Start, t.Cell(1, 1).Range.End - 1).Text = "p1\rp2"
        sel().SetRange(t.Cell(1, 1).Range.Start + 1, t.Cell(1, 2).Range.Start + 1)
        act("type")
        save(doc, "grid_two_paragraph_cell_type")
        # Track changes on, shown without markup (the view the app lays out, word-layout-model.md §4.25).
        cases = (
            ("final_backspace_after_deleted_mark", "mark", "backspace"),
            ("final_backspace_twice_after_deleted_mark", "mark", "backspace2"),
            ("final_backspace_after_deleted_paragraph", "paragraph", "backspace"),
            ("final_delete_before_deleted_mark", "mark", "delete"),
        )
        for name, made, key in cases:
            doc = new_doc(["First", "Second", "Third"])
            doc.TrackRevisions = True
            if made == "mark":
                sel().SetRange(at(doc, 3, 0), at(doc, 3, 0))
                sel().TypeBackspace()
            else:
                sel().SetRange(at(doc, 2, 0), at(doc, 3, 0))
                sel().Delete(WD_CHARACTER, 1)
            filt = doc.ActiveWindow.View.RevisionsFilter
            kept = (filt.Markup, filt.View)
            print(f"{name} view before: Markup={filt.Markup} View={filt.View} paragraphs={doc.Paragraphs.Count}")
            try:
                filt.Markup = 0
                filt.View = 0
                text = doc.Content.Text
                if key == "delete":
                    where = text.index("Second") + 6
                    sel().SetRange(where, where)
                    sel().Delete(WD_CHARACTER, 1)
                else:
                    where = text.index("Third")
                    for _ in range(2 if key == "backspace2" else 1):
                        sel().SetRange(where, where) if _ == 0 else None
                        sel().TypeBackspace()
                info = f"paragraphs={doc.Paragraphs.Count} caret={sel().Start} "
            finally:
                filt.Markup, filt.View = kept
            save(doc, name, info)

    if len(sys.argv) > 2 and sys.argv[2] == "more":
        try:
            more()
        finally:
            try:
                word.Quit(0)
            except Exception:
                if pid:
                    subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
            pythoncom.CoUninitialize()
            if pid and pid in word_pids():
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        return 0
    try:
        # Table between "Body" and "Next"; selection Body[2] .. Next[2].
        for action in ("type", "delete", "backspace", "enter"):
            doc = with_table(["Body", "row", "Next"], 2, ["c1", "c2"])
            last = doc.Paragraphs.Count
            sel().SetRange(at(doc, 1, 2), at(doc, last, 2))
            selected = repr(sel().Text)
            act(action)
            save(doc, f"table_between_{action}", f"selected={selected} ")
        # A paragraph holding only a picture between "Body" and "Next".
        for action in ("type", "delete"):
            doc = with_picture(["Body", "", "Next"], 2, 0)
            sel().SetRange(at(doc, 1, 2), at(doc, 3, 2))
            act(action)
            save(doc, f"picture_between_{action}")
        # A picture inside the last paragraph ("Ne[pic]xt"); selection Body[2] .. Ne|.
        for action in ("type", "delete"):
            doc = with_picture(["Body", "Next"], 2, 2)
            sel().SetRange(at(doc, 1, 2), at(doc, 2, 1))
            act(action)
            save(doc, f"picture_in_last_{action}")
        # A selection from one cell into the next: alpha[2] .. beta[2].
        for action in ("type", "delete", "backspace", "enter"):
            doc = with_table(["Body", "row", "Next"], 2, ["alpha", "beta"])
            cell1, cell2 = doc.Tables(1).Cell(1, 1).Range, doc.Tables(1).Cell(1, 2).Range
            sel().SetRange(cell1.Start + 2, cell2.Start + 2)
            info = f"selected={sel().Text!r} cells={sel().Cells.Count} "
            act(action)
            save(doc, f"cells_{action}", info)
        # From the paragraph before a table into its first cell, and from the last cell into the paragraph after.
        for name, start, end in (("before_into_cell", "body", "cell1"), ("cell_into_after", "cell2", "next")):
            for action in ("type", "delete"):
                doc = with_table(["Body", "row", "Next"], 2, ["alpha", "beta"])
                t = doc.Tables(1)
                points = {
                    "body": at(doc, 1, 2),
                    "cell1": t.Cell(1, 1).Range.Start + 2,
                    "cell2": t.Cell(1, 2).Range.Start + 2,
                    "next": at(doc, doc.Paragraphs.Count, 2),
                }
                sel().SetRange(points[start], points[end])
                info = f"selected={sel().Text!r} "
                act(action)
                save(doc, f"{name}_{action}", info)
        # Two sections: "One" (landscape) | "Two", "Three" (portrait); select all, then type, Delete, Enter.
        def two_sections():
            doc = new_doc(["One", "Two", "Three"])
            doc.Sections.Add(doc.Paragraphs(2).Range, WD_SECTION_NEW_PAGE)
            doc.Sections(1).PageSetup.Orientation = LANDSCAPE
            return doc

        doc = two_sections()
        save(doc, "sections_original")
        for action in ("type", "delete", "enter"):
            doc = two_sections()
            sel().WholeStory()
            act(action)
            orientation = doc.Sections(1).PageSetup.Orientation
            save(doc, f"sections_all_{action}", f"orientation={orientation} ")
        # Across the section break: One[1] .. Two[1].
        for action in ("type", "delete"):
            doc = two_sections()
            two = next(i for i in range(1, doc.Paragraphs.Count + 1) if doc.Paragraphs(i).Range.Text.startswith("Two"))
            sel().SetRange(at(doc, 1, 1), at(doc, two, 1))
            info = f"selected={sel().Text!r} "
            act(action)
            orientation = doc.Sections(1).PageSetup.Orientation
            save(doc, f"sections_across_{action}", f"{info}orientation={orientation} ")
        # Track changes on. "First" | "Second" | "Third": Backspace at Third's start marks Second's mark deleted; Backspace again
        # there (caret put back at Third's start); then X.
        doc = new_doc(["First", "Second", "Third"])
        doc.TrackRevisions = True
        third = at(doc, 3, 0)
        sel().SetRange(third, third)
        sel().TypeBackspace()
        first_caret = sel().Start
        sel().SetRange(third, third)
        sel().TypeBackspace()
        second_caret = sel().Start
        sel().TypeText("X")
        save(doc, "tracked_backspace_after_deleted_mark", f"caret1={first_caret} caret2={second_caret} ")
        # The same, three Backspaces from Third's start (each time put back there).
        doc = new_doc(["First", "Second", "Third"])
        doc.TrackRevisions = True
        carets = []
        for _ in range(3):
            sel().SetRange(third, third)
            sel().TypeBackspace()
            carets.append(sel().Start)
        save(doc, "tracked_backspace_three_times", f"carets={carets} ")
        # "Second" deleted whole with its mark (tracked), then Backspace at Third's start.
        doc = new_doc(["First", "Second", "Third"])
        doc.TrackRevisions = True
        sel().SetRange(at(doc, 2, 0), at(doc, 3, 0))
        sel().Delete(WD_CHARACTER, 1)
        sel().SetRange(third, third)
        sel().TypeBackspace()
        save(doc, "tracked_backspace_after_deleted_paragraph", f"caret={sel().Start} ")
        # Delete at the end of Second's text when its mark is already deleted.
        doc = new_doc(["First", "Second", "Third"])
        doc.TrackRevisions = True
        sel().SetRange(third, third)
        sel().TypeBackspace()
        end_of_second = at(doc, 2, 6)
        sel().SetRange(end_of_second, end_of_second)
        sel().Delete(WD_CHARACTER, 1)
        save(doc, "tracked_delete_before_deleted_mark", f"caret={sel().Start} ")
        # The same Backspace after the document was saved and reopened (the deleted mark comes from the file).
        doc = new_doc(["First", "Second", "Third"])
        doc.TrackRevisions = True
        sel().SetRange(third, third)
        sel().TypeBackspace()
        path = os.path.join(out_dir, "tracked_reopen_source.docx")
        retry(doc.SaveAs2, path, 16)
        doc.Close(0)
        doc = retry(word.Documents.Open, path)
        doc.TrackRevisions = True
        third = doc.Content.Text.index("Third")
        print(f"reopened: paragraphs={doc.Paragraphs.Count} text={doc.Content.Text!r}")
        view = word.ActiveWindow.View
        print(f"reopened view: RevisionsView={view.RevisionsView} MarkupMode={view.MarkupMode} ShowRevisionsAndComments={view.ShowRevisionsAndComments}")
        sel().SetRange(third, third)
        sel().TypeBackspace()
        save(doc, "tracked_reopen_backspace", f"caret={sel().Start} ")
        more()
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
