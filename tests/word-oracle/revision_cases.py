"""Word half of the Accept All / Reject All check (record 346, bugs/docx-review-accept-reject-all.md).

    python -I revision_cases.py make DIR      Word makes one tracked-change file per revision kind (DIR/<case>.docx)
    (product)                                  DLT_REVISION_DIR=DIR cargo test -p designllm-docx --lib revision_cases -- --ignored
    python -I revision_cases.py compare DIR   Word accepts and rejects every file, and reads the product's results

For each case and each command, Word's AcceptAllRevisions / RejectAllRevisions on the input is compared with the product's
output opened in Word: the text, style and alignment of each paragraph, the runs with their bold, italic, underline, size and
font, the table cells, the header and the comments. The product's file must hold no revision. A case the product refuses is
listed as refused, with its reason.

Word runs in its own process (DispatchEx, invisible, no alerts); only that process is ever ended.
"""
import json
import os
import subprocess
import sys
import threading
import time

RPC_REJECTED = (-2147418111, -2147417846)
LIMIT = 120

BASE = ["첫째 문단 alpha beta gamma.", "둘째 문단 delta epsilon.", "셋째 문단 zeta eta."]


def word_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq WINWORD.EXE", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(line.split('","')[1]) for line in out.splitlines() if line.startswith('"WINWORD')}


class Word:
    def __init__(self):
        import pythoncom
        import win32com.client as wc
        pythoncom.CoInitialize()
        before = word_pids()
        self.app = wc.DispatchEx("Word.Application")
        self.app.Visible = False
        self.app.DisplayAlerts = 0
        mine = word_pids() - before
        self.pid = mine.pop() if len(mine) == 1 else None

    def kill(self):
        if self.pid:
            subprocess.run(["taskkill", "/F", "/PID", str(self.pid)], capture_output=True)

    def quit(self):
        try:
            self.app.Quit(0)
        except Exception:
            self.kill()


def retry(f, tries=40):
    for i in range(tries):
        try:
            return f()
        except Exception as e:
            if getattr(e, "hresult", None) in RPC_REJECTED and i < tries - 1:
                time.sleep(0.5)
                continue
            raise


def find(doc, text):
    rng = doc.Content
    if not rng.Find.Execute(FindText=text, MatchCase=True, Forward=True, Wrap=0):
        raise RuntimeError(f"'{text}' not found")
    return rng


def table(doc, rows=3, cols=2):
    end = doc.Content
    end.Collapse(0)
    end.InsertParagraphAfter()
    end = doc.Content
    end.Collapse(0)
    t = doc.Tables.Add(end, rows, cols)
    t.Borders.Enable = True
    for r in range(1, rows + 1):
        for c in range(1, cols + 1):
            t.Cell(r, c).Range.Text = f"칸{r}{c}"
    return t


# ---------------------------------------------------------------- cases: (setup without tracking, edit with tracking)

def c_insert(doc):
    doc.Range(0, 0).InsertBefore("추가 ")


def c_delete(doc):
    find(doc, "beta ").Delete()


def c_replace(doc):
    find(doc, "delta").Text = "DELTA"


def c_bold(doc):
    find(doc, "gamma").Font.Bold = True


def c_center(doc):
    doc.Paragraphs(2).Alignment = 1


def c_delete_paragraph(doc):
    doc.Paragraphs(2).Range.Delete()


def c_insert_paragraph(doc):
    doc.Paragraphs(1).Range.InsertParagraphAfter()
    doc.Paragraphs(2).Range.InsertBefore("새 문단")


def s_merge(doc):
    doc.Paragraphs(1).Style = -2
    doc.Paragraphs(2).Alignment = 1


def c_merge(doc):
    p = doc.Paragraphs(1).Range
    doc.Range(p.End - 1, p.End).Delete()


def c_delete_across(doc):
    a = find(doc, "gamma.")
    b = find(doc, "둘째 문단 ")
    doc.Range(a.Start, b.End).Delete()


def s_table(doc):
    table(doc)


def c_table_rows(doc):
    t = doc.Tables(1)
    t.Rows.Add()
    t.Rows(1).Delete()


def s_comment(doc):
    doc.Comments.Add(find(doc, "alpha"), "메모")


def c_comment_deleted(doc):
    find(doc, "alpha beta ").Delete()


def c_header(doc):
    doc.Sections(1).Headers(1).Range.InsertAfter("머리글 추가")


def c_style(doc):
    doc.Paragraphs(2).Style = -2


def c_relocate(doc):
    doc.TrackMoves = True
    doc.Paragraphs(3).Range.Relocate(0)


def c_bullets(doc):
    doc.Paragraphs(2).Range.ListFormat.ApplyBulletDefault()


def c_cell_delete(doc):
    doc.Tables(1).Cell(1, 2).Delete(1)


def c_insert_then_bold(doc):
    r = doc.Range(0, 0)
    r.InsertBefore("굵은 새말 ")
    find(doc, "굵은 새말").Font.Bold = True


def c_italic_size(doc):
    r = find(doc, "zeta eta")
    r.Font.Italic = True
    r.Font.Size = 14


CASES = [
    ("01_insert", None, c_insert),
    ("02_delete", None, c_delete),
    ("03_replace", None, c_replace),
    ("04_bold", None, c_bold),
    ("05_center", None, c_center),
    ("06_delete_paragraph", None, c_delete_paragraph),
    ("07_insert_paragraph", None, c_insert_paragraph),
    ("08_merge_styles", s_merge, c_merge),
    ("09_delete_across", None, c_delete_across),
    ("10_table_rows", s_table, c_table_rows),
    ("11_comment_in_deletion", s_comment, c_comment_deleted),
    ("12_header", None, c_header),
    ("13_style", None, c_style),
    ("14_move", None, c_relocate),
    ("15_bullets", None, c_bullets),
    ("16_cell_delete", s_table, c_cell_delete),
    ("17_insert_then_bold", None, c_insert_then_bold),
    ("18_italic_size", None, c_italic_size),
]


def make(directory):
    os.makedirs(directory, exist_ok=True)
    word = Word()
    made = {}
    try:
        for name, setup, edit in CASES:
            doc = retry(lambda: word.app.Documents.Add())
            try:
                doc.TrackRevisions = False
                doc.Content.Text = "\r".join(BASE)
                if setup:
                    setup(doc)
                doc.TrackRevisions = True
                edit(doc)
                kinds = sorted({doc.Revisions(i).Type for i in range(1, doc.Revisions.Count + 1)})
                doc.SaveAs2(FileName=os.path.join(directory, name + ".docx"), FileFormat=16)
                made[name] = {"revisions": doc.Revisions.Count, "kinds": kinds}
            except Exception as e:
                made[name] = {"error": str(e)[:200]}
            finally:
                doc.Close(0)
    finally:
        word.quit()
    json.dump(made, open(os.path.join(directory, "made.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    for name, rec in made.items():
        print(name, rec)


# ---------------------------------------------------------------- reading

def runs_of(rng):
    out = []
    for ch in rng.Characters:
        t = ch.Text
        if t in ("\r", "\x07"):
            continue
        f = ch.Font
        key = [bool(f.Bold), bool(f.Italic), int(f.Underline), float(f.Size), f.Name]
        if out and out[-1][1] == key:
            out[-1][0] += t
        else:
            out.append([t, key])
    return out


def read_doc(doc):
    paras = []
    for i in range(1, doc.Paragraphs.Count + 1):
        p = doc.Paragraphs(i)
        if p.Range.Information(12):  # wdWithInTable
            continue
        paras.append({"text": p.Range.Text.rstrip("\r"), "style": p.Style.NameLocal, "align": p.Alignment,
                      "list": p.Range.ListFormat.ListType, "runs": runs_of(p.Range)})
    tables = []
    for i in range(1, doc.Tables.Count + 1):
        t = doc.Tables(i)
        tables.append(sorted([c.RowIndex, c.ColumnIndex, c.Range.Text.rstrip("\r\x07")] for c in t.Range.Cells))
    return {"paragraphs": paras, "tables": tables, "header": doc.Sections(1).Headers(1).Range.Text.rstrip("\r"),
            "comments": [[c.Scope.Text, c.Range.Text] for c in doc.Comments], "revisions": doc.Revisions.Count}


def opened(word, path, f):
    timer = threading.Timer(LIMIT, word.kill)
    timer.start()
    doc = None
    try:
        doc = retry(lambda: word.app.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                                    Visible=True, OpenAndRepair=False, NoEncodingDialog=True))
        # The document gets a window (in the invisible application): Accept All and Reject All need one.
        return f(doc)
    finally:
        timer.cancel()
        if doc is not None:
            try:
                doc.Close(0)
            except Exception:
                pass


def compare(directory):
    made = json.load(open(os.path.join(directory, "made.json"), encoding="utf-8"))
    word = Word()
    results = {}
    try:
        for name in made:
            path = os.path.join(directory, name + ".docx")
            if not os.path.exists(path):
                continue
            product = json.load(open(os.path.join(directory, name + ".product.json"), encoding="utf-8"))
            rec = {"kinds": made[name].get("kinds")}
            for label in ("accept", "reject"):
                def resolved(doc, label=label):
                    (doc.AcceptAllRevisions if label == "accept" else doc.RejectAllRevisions)()
                    return read_doc(doc)
                want = opened(word, path, resolved)
                if not product[label]["ok"]:
                    rec[label] = {"status": "refused", "reason": product[label]["error"][:200]}
                    continue
                got = opened(word, os.path.join(directory, f"{name}.product_{label}.docx"), read_doc)
                diffs = [k for k in want if k != "revisions" and want[k] != got[k]]
                if got["revisions"]:
                    diffs.append(f"product file holds {got['revisions']} revisions")
                rec[label] = {"status": "same" if not diffs else "differs", "diffs": diffs}
                if diffs:
                    rec[label]["word"] = {k: want[k] for k in diffs if k in want}
                    rec[label]["product"] = {k: got[k] for k in diffs if k in got}
            # A comment the product added: Word lists the file's own comments unchanged and the new one.
            if product.get("comment", {}).get("ok"):
                def comments(doc):
                    return sorted([c.Scope.Text, c.Range.Text, c.Author] for c in doc.Comments)
                before = opened(word, path, comments)
                after = opened(word, os.path.join(directory, f"{name}.product_comment.docx"), comments)
                new = [c for c in after if c[2] == "Product"]
                ok = len(new) == 1 and new[0][1] == "제품 메모" and len(new[0][0]) == 2 and sorted(before + new) == after
                rec["comment"] = "same" if ok else {"word_before": before, "word_after": after}
            elif "comment" in product:
                rec["comment"] = {"refused": product["comment"]["error"][:200]}
            results[name] = rec
    finally:
        word.quit()
    json.dump(results, open(os.path.join(directory, "compare.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    for name, rec in results.items():
        print(f"{name:<24} kinds {rec['kinds']}  accept {rec['accept']['status']:<8} reject {rec['reject']['status']:<8}"
              + f"  comment {rec.get('comment') if rec.get('comment') == 'same' else json.dumps(rec.get('comment'), ensure_ascii=False)[:200]}"
              + "".join(f"  [{l}: {rec[l].get('diffs') or rec[l].get('reason')}]" for l in ("accept", "reject") if rec[l]["status"] != "same"))


if __name__ == "__main__":
    {"make": make, "compare": compare}[sys.argv[1]](os.path.abspath(sys.argv[2]))
