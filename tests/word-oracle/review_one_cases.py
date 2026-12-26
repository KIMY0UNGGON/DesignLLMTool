# -*- coding: utf-8 -*-
"""Word 16: one tracked change at a time, what the first two rounds left open (docs/office/word-review-model.md section 8).

    python -I tests/word-oracle/review_one_cases.py measure docs/office/word-review-one.jsonl [--only G01,G02]

What one entry of `Document.Revisions` is where the first round had no input (adjacent deletions, rows, format changes, a
whole tracked field, cells, moves, sections), what `Revision.Accept`/`Reject` leaves of each, and what the ribbon command
(`ExecuteMso`) does to a selected range while deletions are shown (All Markup), with the selection it leaves behind.
The inputs are raw XML written here. Word runs in its own hidden DispatchEx instance; it is never attached to.
"""
import json
import os
import shutil
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from review_edit_cases import (D, DEL, DR, INS, P, R, TBL, Session, build_cases, compact, nid, open_doc, read_parts,  # noqa: E402
                               rev_spans, revs, save_parts, sig, write_docx)

D2 = "2026-12-02T00:00:00Z"


def T(name, a="A", d=D, inner=None):
    head = '<w:%s w:id="%d" w:author="%s" w:date="%s"' % (name, nid(), a, d)
    return head + ("/>" if inner is None else ">%s</w:%s>" % (inner, name))


def mark(name, a="A"):
    return "<w:rPr>%s</w:rPr>" % T(name, a)


def fmt(text, now, old="", a="A", d=D):
    return R(text, now + T("rPrChange", a, d, "<w:rPr>%s</w:rPr>" % old))


def ppr_change(now, old="", a="A"):
    return now + T("pPrChange", a, D, "<w:pPr>%s</w:pPr>" % old)


def cell(text):
    return P(R(text))


def fc(kind):
    return '<w:r><w:fldChar w:fldCharType="%s"/></w:r>' % kind


def code(text, tag="instrText"):
    return '<w:r><w:%s xml:space="preserve">%s</w:%s></w:r>' % (tag, text, tag)


def tc(text, mark_xml=""):
    return '<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/>%s</w:tcPr>%s</w:tc>' % (mark_xml, text)


def table(rows, n=2):
    grid = "".join('<w:gridCol w:w="2000"/>' for _ in range(n))
    return '<w:tbl><w:tblPr><w:tblW w:w="%d" w:type="dxa"/></w:tblPr><w:tblGrid>%s</w:tblGrid>%s</w:tbl>' % (2000 * n, grid, "".join(
        "<w:tr>%s%s</w:tr>" % ("<w:trPr>%s</w:trPr>" % pr if pr else "", "".join(cells)) for pr, cells in rows))


def cases():
    out = []

    def add(cid, desc, body):
        out.append((cid, desc, body))

    plain_row = ("", [tc(cell("r1a")), tc(cell("r1b"))])

    def ins_row(tag, wrap=True):
        body = (lambda t: P(INS(R(t)))) if wrap else cell
        return (T("ins"), [tc(body(tag + "a")), tc(body(tag + "b"))])

    add("G01", "adjacent w:del, same author, other date", P(R("A ") + DEL(DR("one")) + DEL(DR("two"), d=D2) + R(" Z")))
    add("G02", "adjacent w:del, other author", P(R("A ") + DEL(DR("one")) + DEL(DR("two"), a="B") + R(" Z")))
    add("G03", "bookmark between two w:ins", P(R("A ") + INS(R("one")) + '<w:bookmarkStart w:id="900" w:name="bm"/><w:bookmarkEnd w:id="900"/>' + INS(R("two")) + R(" Z")))
    add("G04", "two inserted rows", table([plain_row, ins_row("r2"), ins_row("r3")]) + P(R("after")))
    add("G05", "inserted row, content not marked", table([plain_row, ins_row("r2", False)]) + P(R("after")))
    add("G06", "inserted paragraph, then a table with every row inserted", P(R("before")) + P(INS(R("cap")), mark("ins")) + table([ins_row("r1"), ins_row("r2")]) + P(R("after")))
    add("G07", "two runs, other rPrChange", P(R("A ") + fmt("bold", "<w:b/>") + fmt("ital", "<w:i/>") + R(" Z")))
    add("G08", "two runs, same rPrChange", P(R("A ") + fmt("bold", "<w:b/>") + fmt("more", "<w:b/>") + R(" Z")))
    add("G09", "two paragraphs with pPrChange", P(R("one"), ppr_change('<w:jc w:val="center"/>')) + P(R("two"), ppr_change('<w:jc w:val="center"/>')) + P(R("three")))
    add("G10", "rPrChange inside w:ins, same author", P(R("A ") + INS(fmt("new", "<w:b/>")) + R(" Z")))
    add("G11", "pPrChange and an insertion in one paragraph", P(R("one ") + INS(R("new")), ppr_change('<w:jc w:val="center"/>')) + P(R("two")))
    add("G12", "whole tracked field, separator run outside", P(R("A ") + INS(fc("begin") + code(' QUOTE "x" ')) + fc("separate") + INS(R("res") + fc("end")) + R(" Z")))
    add("G13", "whole paragraph deleted, text and mark", P(R("one")) + P(DEL(DR("gone")), mark("del")) + P(R("three")))
    add("G14", "two whole paragraphs inserted", P(R("one")) + P(INS(R("new1")), mark("ins")) + P(INS(R("new2")), mark("ins")) + P(R("four")))
    add("G15", "cellIns", table([("", [tc(cell("c1")), tc(P(INS(R("c2"))), T("cellIns")), tc(cell("c3"))])], 3) + P(R("after")))
    add("G16", "cellDel", table([("", [tc(cell("c1")), tc(P(DEL(DR("c2"))), T("cellDel")), tc(cell("c3"))])], 3) + P(R("after")))
    add("G17", "sectPrChange", P(R("text")) + '<w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/>' + T("sectPrChange", inner='<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>') + "</w:sectPr>")
    mv = '<w:move%sRange%s w:id="%d"%s/>'
    who = ' w:author="A" w:date="%s" w:name="mv1"' % D
    add("G18", "move of a whole paragraph", P(R("one"))
        + "<w:p><w:pPr>%s</w:pPr>%s%s</w:p>%s" % (mark("moveFrom"), mv % ("From", "Start", 901, who), T("moveFrom", inner=R("moved")), mv % ("From", "End", 901, ""))
        + P(R("three"))
        + "<w:p><w:pPr>%s</w:pPr>%s%s</w:p>%s" % (mark("moveTo"), mv % ("To", "Start", 902, who), T("moveTo", inner=R("moved")), mv % ("To", "End", 902, ""))
        + P(R("five")))
    add("G19", "trPrChange, tcPrChange", table([("<w:trHeight w:val=\"900\"/>" + T("trPrChange", inner="<w:trPr/>"),
        [tc(cell("c1"), '<w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/>' + T("tcPrChange", inner='<w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>')), tc(cell("c2"))])]) + P(R("after")))
    add("G20", "insertion that continues out of a tracked mark format", P(R("A ") + INS(R("end")), "<w:rPr><w:b/>%s</w:rPr>" % T("rPrChange", inner="<w:rPr/>")) + P(R("two")))
    add("G21", "deletion over two paragraphs", P(R("keep ") + DEL(DR("d1")), mark("del")) + P(DEL(DR("d2")) + R(" tail"), '<w:jc w:val="center"/>'))
    add("G22", "three changes, for the selection after a command", P(R("A ") + INS(R("one")) + R(" mid ") + DEL(DR("two")) + R(" mid ") + INS(R("three")) + R(" Z")))
    add("H01", "two neighbouring cellIns", table([("", [tc(cell("c1")), tc(P(INS(R("c2"))), T("cellIns")), tc(P(INS(R("c3"))), T("cellIns")), tc(cell("c4"))])], 4) + P(R("after")))
    add("H02", "an inserted column", table([("", [tc(cell("a1")), tc(P(INS(R("a2"))), T("cellIns")), tc(cell("a3"))]), ("", [tc(cell("b1")), tc(P(INS(R("b2"))), T("cellIns")), tc(cell("b3"))])], 3) + P(R("after")))
    add("H03", "two neighbouring paragraphs, other pPrChange", P(R("one"), ppr_change('<w:jc w:val="center"/>')) + P(R("two"), ppr_change('<w:jc w:val="right"/>')) + P(R("three")))
    add("H04", "insertion that goes on after a link", P(R("A ") + INS(R("x")) + '<w:hyperlink w:anchor="bm">' + INS(R("link")) + "</w:hyperlink>" + INS(R("y")) + R(" Z")))
    add("H05", "row of A, text of B in it", table([plain_row, (T("ins"), [tc(P(INS(R("r2a"), a="B"))), tc(P(INS(R("r2b"), a="B")))])]) + P(R("after")))
    add("H06", "move of words inside a paragraph", P(R("A ") + mv % ("From", "Start", 911, who) + T("moveFrom", inner=R("word ")) + mv % ("From", "End", 911, "") + R("mid ")
        + mv % ("To", "Start", 912, who) + T("moveTo", inner=R("word ")) + mv % ("To", "End", 912, "") + R("Z")))
    add("H07", "Enter in a paragraph: the first mark is inserted", P(R("one"), mark("ins")) + P(R("two")))
    add("H08", "every row of a table deleted", P(R("before")) + table([(T("del"), [tc(P(DEL(DR("r1a")))), tc(P(DEL(DR("r1b"))))]), (T("del"), [tc(P(DEL(DR("r2a")))), tc(P(DEL(DR("r2b"))))])]) + P(R("after")))
    add("H09", "formatting of a run and of its paragraph mark", P(R("A ") + fmt("end", "<w:b/>"), "<w:rPr><w:b/>%s</w:rPr>" % T("rPrChange", inner="<w:rPr/>")) + P(R("two")))
    add("H10", "trPrChange in two neighbouring rows", table([("<w:trHeight w:val=\"900\"/>" + T("trPrChange", inner="<w:trPr/>"), [tc(cell("a1")), tc(cell("a2"))]), ("<w:trHeight w:val=\"900\"/>" + T("trPrChange", inner="<w:trPr/>"), [tc(cell("b1")), tc(cell("b2"))]), ("", [tc(cell("c1")), tc(cell("c2"))])]) + P(R("after")))
    add("H11", "cell content deleted by A, cell deleted, text between kept", table([("", [tc(cell("c1")), tc(cell("c2"), T("cellDel")), tc(cell("c3"))])], 3) + P(R("after")))
    add("H12", "tblPrChange beside a text change", table([("", [tc(cell("a1")), tc(P(R("a2 ") + INS(R("new"))))])]).replace("</w:tblPr>", T("tblPrChange", inner='<w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr>') + "</w:tblPr>") + P(R("after")))
    return out


def all_markup(doc):
    view = doc.ActiveWindow.View
    view.ShowRevisionsAndComments = True
    view.RevisionsFilter.Markup = 2
    view.RevisionsFilter.View = 0


def listing(word, inp, cid, desc, body):
    doc = open_doc(word, inp)
    try:
        all_markup(doc)
        return {"kind": "case", "id": cid, "desc": desc, "input": compact(body), "revs": revs(doc), "spans": rev_spans(doc), "text": str(doc.Content.Text)}
    finally:
        doc.Close(0)


def one_item(word, inp, scratch, cid, k, act):
    doc = open_doc(word, inp)
    try:
        all_markup(doc)
        # Accept and Reject need the change's place selected in the window (section 7 of the model document).
        whole = doc.Revisions.Item(k + 1).Range
        sel = doc.ActiveWindow.Selection
        sel.SetRange(whole.Start, whole.End)
        want = sig(doc.Revisions.Item(k + 1))
        item = next(x for x in (sel.Range.Revisions.Item(i) for i in range(1, sel.Range.Revisions.Count + 1)) if sig(x) == want)
        item.Accept() if act == "accept" else item.Reject()
        return {"kind": "item", "case": cid, "k": k, "act": act, "post": revs(doc), "text": str(doc.Content.Text), "after": save_parts(doc, scratch, cid)["body"]}
    finally:
        doc.Close(0)


COMMANDS = {"accept": "ReviewAcceptChange", "reject": "ReviewRejectChange", "accept_next": "ReviewAcceptChangeAndMoveToNext", "reject_next": "ReviewRejectChangeAndMoveToNext"}


def ribbon(word, inp, scratch, cid, s, e, act):
    doc = open_doc(word, inp)
    try:
        all_markup(doc)
        sel = doc.ActiveWindow.Selection
        sel.SetRange(s, e)
        word.CommandBars.ExecuteMso(COMMANDS[act])
        after_sel = [int(sel.Start), int(sel.End), str(sel.Text)]
        return {"kind": "ribbon", "case": cid, "sel": [s, e], "act": act, "post": revs(doc), "sel_after": after_sel, "text": str(doc.Content.Text), "after": save_parts(doc, scratch, cid)["body"]}
    finally:
        doc.Close(0)


def walk(word, inp, cid, starts):
    """The ribbon's next and previous from positions before, at the edges of, inside and after the changes."""
    doc = open_doc(word, inp)
    try:
        all_markup(doc)
        sel = doc.ActiveWindow.Selection
        out = []
        for s, e in starts:
            for name in ("ReviewNextChange", "ReviewPreviousChange"):
                sel.SetRange(s, e)
                try:
                    word.CommandBars.ExecuteMso(name)
                    out.append([s, e, name, int(sel.Start), int(sel.End)])
                except Exception as error:
                    out.append([s, e, name, str(error)[:80]])
        return {"kind": "walk", "case": cid, "steps": out}
    finally:
        doc.Close(0)


# (case, selection): what the first round left open is a range that holds deletions.
RANGES = [
    ("T01", 7, 8), ("T02", 6, 9), ("T02", 7, 8), ("T02", 0, 9), ("T05", 4, 9), ("T06", 3, 7), ("T06", 2, 8), ("T08", 7, 15), ("T09", 8, 9), ("T09", 4, 12), ("T10", 4, 6),
    ("T11", 2, 4), ("T13", 9, 12), ("T14", 9, 12), ("T18", 2, 11), ("T18", 8, 10), ("T18", 9, 9), ("T06", 5, 5), ("T06", 2, 2), ("T06", 8, 8),
    ("G22", 3, 3), ("G22", 11, 11), ("G22", 20, 20), ("G22", 0, 24), ("G21", 0, 12), ("G07", 0, 12), ("G09", 1, 6),
]


class Steady(Session):
    """A failing operation is an error line; Word starts again only when it no longer answers."""

    def call(self, fn, *a, **k):
        try:
            return fn(self.word, *a, **k)
        except Exception as error:
            try:
                alive = self.word.Documents.Count >= 0
            except Exception:
                alive = False
            if not alive:
                self.reset()
            return {"kind": "error", "fn": fn.__name__, "args": [x for x in a if not (isinstance(x, str) and os.sep in x)], "error": str(error)[:200], "restarted": not alive}


class Lines(list):
    """The records, written one by one, so that a run that is stopped keeps what it has measured."""

    def __init__(self, path):
        super().__init__()
        self.file = open(path, "w", encoding="utf-8", newline="\n")

    def append(self, line):
        super().append(line)
        self.file.write(json.dumps(line, ensure_ascii=False) + "\n")
        self.file.flush()

# The ribbon's own buttons: they resolve and go to the next change. (6, 6) is on no change. On the last change of a document
# (T01, 6 to 9) Word waits for an answer to a dialog, which a hidden instance never gets: that case is left out.
MOVES = [("G22", 3, 3), ("G22", 2, 5), ("G22", 10, 13), ("G22", 18, 23), ("G22", 6, 6), ("T06", 2, 5), ("T06", 5, 8), ("G22", 0, 7)]


def measure(path, only):
    lines = Lines(path)
    scratch = tempfile.mkdtemp(prefix="wone_")
    sess = Steady()
    try:
        inputs = {}
        for c in build_cases():
            if any(r[0] == c["id"] for r in RANGES + MOVES):
                inputs[c["id"]] = os.path.join(scratch, c["id"] + ".docx")
                write_docx(inputs[c["id"]], c["body"], c["parts"], c["rels"])
        lines.append({"kind": "meta", "generator": "tests/word-oracle/review_one_cases.py", "word": str(sess.word.Version), "build": str(sess.word.Build)})
        for cid, desc, body in cases():
            inputs[cid] = os.path.join(scratch, cid + ".docx")
            write_docx(inputs[cid], body)
            if only and cid not in only:
                continue
            rec = sess.call(listing, inputs[cid], cid, desc, body)
            lines.append(rec)
            for k in range(min(len(rec.get("revs", [])), 3)):
                for act in ("accept", "reject"):
                    lines.append(sess.call(one_item, inputs[cid], scratch, cid, k, act))
        for cid, s, e in RANGES:
            if only and cid not in only:
                continue
            for act in ("accept", "reject"):
                lines.append(sess.call(ribbon, inputs[cid], scratch, cid, s, e, act))
        for cid, s, e in MOVES:
            if only and "moves" not in only:
                continue
            for act in ("accept_next", "reject_next"):
                lines.append(sess.call(ribbon, inputs[cid], scratch, cid, s, e, act))
        if not only or "walk" in only:
            lines.append(sess.call(walk, inputs["G22"], "G22", [(0, 0), (2, 2), (3, 3), (2, 5), (5, 5), (7, 7), (10, 10), (11, 11), (10, 13), (18, 23), (24, 24)]))
            lines.append(sess.call(walk, inputs["T06"], "T06", [(0, 0), (2, 5), (5, 5), (5, 8), (9, 9)]))
    finally:
        sess.close()
        shutil.rmtree(scratch, ignore_errors=True)
    lines.file.close()
    print(len(lines), "lines,", sum(1 for x in lines if x["kind"] == "error"), "errors")


if __name__ == "__main__":
    only = set(sys.argv[sys.argv.index("--only") + 1].split(",")) if "--only" in sys.argv else None
    measure(sys.argv[2], only)
