"""Opens the tables DesignLLMTool edited in Word 16 and compares what Word reads with what Word itself made (record 487).

FOLDER holds the files that the tests of crates/formats/docx/src/table_structure_tests.rs write with DLT_TABLE_OUT=FOLDER; each
is named after its case in docs/office/word-table-edit-select.jsonl, word-table-edit-fill.jsonl or word-table-edit-model.jsonl.
Word's own hidden instance (DispatchEx, alerts off) opens each file without repair (`OpenAndRepair=False`: a file it would have to
repair raises an error), and the script checks
- the cells Word counts: row index, column index and text of each, against the file's own `w:tc`s,
- the number of tracked changes against zero for a case without Track Changes,
- the table Word writes when it saves the file again, against what it writes for the same file with the table Word made by the same
  command (ids, authors, dates, the `_GoBack` bookmark, rsids and the run spacing Word computes in a `w:tcFitText` cell aside).
  A file that is no case of the raw data is only opened.
At most PER files of one input, command and tracking state are opened (default 2; 0 = all).

Usage: python -I table_edit_open.py FOLDER [PER]
"""
import collections
import json
import os
import re
import subprocess
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import pythoncom  # noqa: E402
import win32com.client  # noqa: E402
from table_edit_cases import retry, top_tables, word_pids  # noqa: E402

DOCS = os.path.normpath(os.path.join(HERE, "..", "..", "docs", "office"))
W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"


def expected():
    out = {}
    for file in ("word-table-edit-select.jsonl", "word-table-edit-fill.jsonl", "word-table-edit-model.jsonl"):
        with open(os.path.join(DOCS, file), encoding="utf-8") as f:
            for line in map(json.loads, f):
                if line.get("kind") == "before" or line["status"] != "ok" or not line["after"]:
                    continue
                at = line.get("sel") or ([line["row"] - 1, line["col"] - 1] if "row" in line else ["model"])
                out["_".join([line["input"], *map(str, at), line["cmd"], str(line["track"])])] = line["after"][0]
    return out


def parsed(table):
    table = re.sub(r' w14:\w+="[^"]*"', "", table)
    return ET.fromstring(f'<x xmlns:w="{W[1:-1]}" xmlns:w14="w14">{table}</x>')[0]


def normal(table):
    root = parsed(table)
    back = {n.get(W + "id") for n in root.iter(W + "bookmarkStart") if n.get(W + "name") == "_GoBack"}

    def walk(node, fitted=False):
        name = node.tag.replace(W, "")
        fitted = fitted or name == "tc" and node.find(f"{W}tcPr/{W}tcFitText") is not None
        if fitted and name in ("spacing", "rPrChange"):
            return ""
        if name in ("bookmarkStart", "bookmarkEnd") and node.get(W + "id") in back:
            return ""
        attributes = "".join(sorted(f" {k.replace(W, '')}={v}" for k, v in node.attrib.items() if k.replace(W, "") not in ("id", "author", "date")))
        inner = (node.text or "") + "".join(walk(child, fitted) for child in node)
        if fitted and name in ("r", "t", "delText"):
            return inner
        return "" if not inner and name in ("pPr", "rPr", "trPr", "tblPrEx") else f"<{name}{attributes}>{inner}</>"

    return walk(root)


def cells_of(table):
    """(row, column, text) of each cell Word shows: a cell that goes on from the row above is part of the one there, and
    deleted text is not shown."""
    out = []
    for r, row in enumerate(parsed(table).findall(W + "tr"), 1):
        for c, cell in enumerate(row.findall(W + "tc"), 1):
            merge = cell.find(f"{W}tcPr/{W}vMerge")
            if merge is None or merge.get(W + "val") == "restart":
                out.append((r, c, "".join(t.text or "" for t in cell.iter(W + "t"))))
    return out


def with_table(path, target, table):
    """The file with its first table replaced by `table`."""
    with zipfile.ZipFile(path) as source, zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as out:
        for item in source.namelist():
            data = source.read(item)
            if item == "word/document.xml":
                xml = data.decode("utf-8")
                head, tail = xml[:xml.index("<w:tbl>")], xml[xml.rindex("</w:tbl>") + len("</w:tbl>"):]
                data = (head + re.sub(r' w14:\w+="[^"]*"', "", table) + tail).encode("utf-8")
            out.writestr(item, data)


def resaved(word, path, target):
    if os.path.exists(target):
        os.remove(target)
    doc = retry(word.Documents.Open, path, False, True, False, "", "", False, "", "", 0, 0, False, False)
    retry(doc.SaveAs2, target, 16)
    doc.Close(0)
    return target


def main():
    folder, per = os.path.abspath(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 2
    word_made, taken, names = expected(), collections.Counter(), []
    for name in sorted(n[:-5] for n in os.listdir(folder) if n.endswith(".docx")):
        group = re.sub(r"(_\d)+_", "_", name, count=1)
        taken[group] += 1
        if not per or taken[group] <= per:
            names.append(name)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    count = collections.Counter()
    try:
        with tempfile.TemporaryDirectory() as scratch:
            for name in names:
                path = os.path.join(folder, name + ".docx")
                try:
                    doc = retry(word.Documents.Open, path, False, True, False, "", "", False, "", "", 0, 0, False, False)
                except pythoncom.com_error as error:
                    count["not opened"] += 1
                    print(f"{name}: FAILED {error.excepinfo[2] if error.excepinfo else error}")
                    continue
                count["opened without repair"] += 1
                table = doc.Tables(1)
                seen = [(c.RowIndex, c.ColumnIndex, re.sub(r"[\r\x07\x0b]", "", c.Range.Text)) for c in table.Range.Cells] if table.Tables.Count == 0 else None
                revisions = doc.Revisions.Count
                doc.Close(0)
                file_cells = cells_of(top_tables(path)[0])
                if seen is not None and seen != file_cells:
                    count["other cells"] += 1
                    print(f"{name}: Word reads {seen}\n  the file has {file_cells}")
                if name.endswith("_0") and revisions:
                    count["tracked changes with tracking off"] += 1
                    print(f"{name}: {revisions} tracked changes")
                if name not in word_made:
                    continue
                twin = os.path.join(scratch, "twin.docx")
                with_table(path, twin, word_made[name])
                ours, theirs = (normal(top_tables(resaved(word, p, os.path.join(scratch, "again.docx")))[0]) for p in (path, twin))
                if ours == theirs:
                    count["saved by Word as Word's own"] += 1
                else:
                    count["saved by Word unlike Word's own"] += 1
                    at = next((i for i, (a, b) in enumerate(zip(ours, theirs or "")) if a != b), 0)
                    print(f"{name}: differs\n  product {ours[max(0, at - 60):at + 140]}\n  Word    {(theirs or '')[max(0, at - 60):at + 140]}")
    finally:
        try:
            word.Quit(0)
        except Exception:  # noqa: BLE001
            if pid:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        pythoncom.CoUninitialize()
        if pid and pid in word_pids():
            subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
    print(f"{len(names)} files: " + ", ".join(f"{n} {label}" for label, n in count.items()))


if __name__ == "__main__":
    sys.exit(main())
