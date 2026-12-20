"""Word 16's 들여쓰기 늘림/줄임 (`ExecuteMso`) on selections of several paragraphs (record 384): prints each paragraph's
list level (0 outside lists) and left indent before -> after. Runs its own hidden Word (created_docs.Word)."""
import os
import sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import created_docs as cd
import pythoncom

def props(doc):
    out = []
    for i in range(1, doc.Paragraphs.Count + 1):
        p = doc.Paragraphs(i)
        lf = p.Range.ListFormat
        out.append((p.Range.Text.strip("\r")[:6], lf.ListLevelNumber if lf.ListType else 0, round(p.LeftIndent, 2)))
    return out

def run(w, name, texts, lists, select, steps):
    doc = cd.retry(lambda: w.app.Documents.Add())
    doc.Content.Text = "\r".join(texts)
    for a, b in lists:
        doc.Range(doc.Paragraphs(a).Range.Start, doc.Paragraphs(b).Range.End).ListFormat.ApplyListTemplateWithLevel(
            ListTemplate=w.app.ListGalleries(2).ListTemplates(1), ContinuePreviousList=False, ApplyTo=0, DefaultListBehavior=2)
    before = props(doc)
    if select == "all":
        doc.Content.Select()
    else:
        a, b = select
        doc.Range(doc.Paragraphs(a).Range.Start, doc.Paragraphs(b).Range.End - 1).Select()
    for s in steps:
        try:
            cd.retry(lambda: w.app.CommandBars.ExecuteMso("IndentIncrease" if s > 0 else "IndentDecrease"))
        except pythoncom.com_error as e:
            print("mso error", name, e)
    after = props(doc)
    doc.Close(0)
    print(name, " | ".join(f"{a[0]} L{b[1]}->{a[1]} {b[2]}->{a[2]}" for b, a in zip(before, after)))

T = ["plainA", "one", "two", "three", "plainB"]
w = cd.Word()
try:
    print("default tab", w.app.Documents.Add().DefaultTabStop)
    run(w, "plain only A +1", T, [(2, 4)], (1, 1), [1])
    run(w, "no lists all +1", ["p1", "p2", "p3"], [], "all", [1])
    run(w, "no lists all +1 -1", ["p1", "p2", "p3"], [], "all", [1, -1])
    run(w, "one..three +1", T, [(2, 4)], (2, 4), [1])
    run(w, "one..plainB +1", T, [(2, 4)], (2, 5), [1])
    run(w, "two..plainB +1", T, [(2, 4)], (3, 5), [1])
    run(w, "list first all +1", ["one", "two", "three", "plainB"], [(1, 3)], "all", [1])
    run(w, "list first all -1", ["one", "two", "three", "plainB"], [(1, 3)], "all", [-1])
    run(w, "whole story -1", T, [(2, 4)], "all", [-1])
    run(w, "two lists all +1", ["plainA", "a1", "a2", "plainB", "b1", "b2"], [(2, 3), (5, 6)], "all", [1])
    run(w, "a1..b2 +1", ["plainA", "a1", "a2", "plainB", "b1", "b2"], [(2, 3), (5, 6)], (2, 6), [1])
finally:
    w.quit()
