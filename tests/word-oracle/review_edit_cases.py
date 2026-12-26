# -*- coding: utf-8 -*-
"""Word 16 review model: tracked changes and comments (docs/office/word-review-model.md).

    python -I tests/word-oracle/review_edit_cases.py measure docs/office/word-review-model.jsonl [--only T0]
    python -I tests/word-oracle/review_edit_cases.py check docs/office/word-review-model.jsonl

measure: every input is a raw-XML DOCX written here. Word 16 opens it in its own hidden DispatchEx instance. One
operation runs per fresh open (or per step of a comment sequence). Word's own list of revisions and comments is read
before and after each operation, the ribbon command is emulated by Selection.Range.Revisions (caret or selection),
and the document is saved to a temp file whose parts are written to JSONL. Nothing expected is written by hand except
the rule predicates in `check`.

check: reads the JSONL and evaluates each rule on each case. Exceptions are counted and listed.

Word is never attached to: each run starts its own instance and quits it in `finally`.
Needs pywin32. Python: C:/Users/user/AppData/Local/Programs/Python/Python314/python.exe -I.
"""
import collections
import datetime
import json
import os
import re
import shutil
import sys
import tempfile
import zipfile

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
      'xmlns:v="urn:schemas-microsoft-com:vml" '
      'xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" '
      'xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml" '
      'xmlns:w16cid="http://schemas.microsoft.com/office/word/2016/wordml/cid"')
D = "2026-12-01T00:00:00Z"
RT = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
CT_MAIN = "application/vnd.openxmlformats-officedocument.wordprocessingml"
PROP_TYPES = {3, 10, 11, 12, 13}  # wdRevisionProperty, ParagraphProperty, TableProperty, SectionProperty, StyleDefinition
TRACK_TAGS = re.compile(r"<w:(ins|del|moveFrom|moveTo|rPrChange|pPrChange|tblPrChange|trPrChange|tcPrChange|sectPrChange|numberingChange|cellIns|cellDel|cellMerge)\b")

# ---------------------------------------------------------------- raw XML builders

_n = [0]


def nid():
    _n[0] += 1
    return _n[0]


def esc(t):
    return t.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def rpr(props):
    return "<w:rPr>%s</w:rPr>" % props if props else ""


def R(t, props=""):
    return '<w:r>%s<w:t xml:space="preserve">%s</w:t></w:r>' % (rpr(props), esc(t))


def DR(t, props=""):
    return '<w:r>%s<w:delText xml:space="preserve">%s</w:delText></w:r>' % (rpr(props), esc(t))


def INS(inner, a="A", d=D):
    return '<w:ins w:id="%d" w:author="%s" w:date="%s">%s</w:ins>' % (nid(), a, d, inner)


def DEL(inner, a="A", d=D):
    return '<w:del w:id="%d" w:author="%s" w:date="%s">%s</w:del>' % (nid(), a, d, inner)


def P(inner, ppr=""):
    return "<w:p>%s%s</w:p>" % ("<w:pPr>%s</w:pPr>" % ppr if ppr else "", inner)


def TBL(rows, tblpr='<w:tblStyle w:val="TableGrid"/><w:tblW w:w="5000" w:type="dxa"/>', grid=(4000, 4000)):
    g = "".join('<w:gridCol w:w="%d"/>' % w for w in grid)
    body = "".join("<w:tr>%s%s</w:tr>" % (trpr, "".join(
        '<w:tc><w:tcPr><w:tcW w:w="%d" w:type="dxa"/></w:tcPr>%s</w:tc>' % (grid[i], c) for i, c in enumerate(cells)))
        for trpr, cells in rows)
    return "<w:tbl><w:tblPr>%s</w:tblPr><w:tblGrid>%s</w:tblGrid>%s</w:tbl>" % (tblpr, g, body)


# ---------------------------------------------------------------- cases

def build_cases():
    """Each case: id, desc, body (XML inside w:body), parts (extra part name -> XML), rels (extra document rels)."""
    cases = []

    def case(cid, desc, body, parts=None, rels=None):
        cases.append({"id": cid, "desc": desc, "body": body, "parts": parts or {}, "rels": rels or []})

    _n[0] = 0
    case("T01", "w:ins 한 run (같은 작성자)", P(R("Hello ") + INS(R("big")) + R(" world")))
    _n[0] = 0
    case("T02", "w:del 한 run", P(R("Hello ") + DEL(DR("old")) + R(" world")))
    _n[0] = 0
    case("T03", "w:ins 한 개가 서식이 다른 run 3개를 가짐",
         P(R("A ") + INS(R("bold", "<w:b/>") + R(" plain") + R(" ital", "<w:i/>")) + R(" Z")))
    _n[0] = 0
    case("T04", "서식이 다른 w:ins 3개가 바로 붙음 (같은 작성자·날짜)",
         P(R("A ") + INS(R("bold", "<w:b/>")) + INS(R(" plain")) + INS(R(" ital", "<w:i/>")) + R(" Z")))
    _n[0] = 0
    case("T05", "w:del 한 개가 서식이 다른 run 2개를 가짐",
         P(R("A ") + DEL(DR("bold", "<w:b/>") + DR(" plain")) + R(" Z")))
    _n[0] = 0
    case("T06", "교체: 같은 작성자 del + ins 바로 붙음", P(R("A ") + DEL(DR("old"), "A") + INS(R("new"), "A") + R(" Z")))
    _n[0] = 0
    case("T07", "교체: 작성자 A의 del + 작성자 B의 ins", P(R("A ") + DEL(DR("old"), "A") + INS(R("new"), "B") + R(" Z")))
    _n[0] = 0
    case("T08", "문단 두 개에 걸친 삽입 (첫 문단 표시 문단 기호 w:ins)",
         P(R("First ") + INS(R("added")), '<w:rPr><w:ins w:id="%d" w:author="A" w:date="%s"/></w:rPr>' % (nid(), D))
         + P(INS(R("second line")) + R(" tail")))
    _n[0] = 0
    case("T09", "삭제된 문단 기호 (w:del in pPr/rPr)",
         P(R("Para one"), '<w:rPr><w:del w:id="%d" w:author="A" w:date="%s"/></w:rPr>' % (nid(), D))
         + P(R("Para two")))
    _n[0] = 0
    case("T10", "rPrChange: 굵게 변경 (이전 서식 없음)",
         P(R("A ") + '<w:r><w:rPr><w:b/><w:rPrChange w:id="%d" w:author="A" w:date="%s"><w:rPr/></w:rPrChange></w:rPr>'
           '<w:t xml:space="preserve">bold now</w:t></w:r>' % (nid(), D) + R(" Z")))
    _n[0] = 0
    case("T11", "pPrChange: 가운데 정렬 (이전 왼쪽)",
         P(R("centered"), '<w:jc w:val="center"/><w:pPrChange w:id="%d" w:author="A" w:date="%s"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange>' % (nid(), D)))
    _n[0] = 0
    case("T12", "tblPrChange: 표 너비 변경",
         TBL([("", [P(R("cell 1")), P(R("cell 2"))])],
             '<w:tblStyle w:val="TableGrid"/><w:tblW w:w="5000" w:type="pct"/><w:tblPrChange w:id="%d" w:author="A" w:date="%s">'
             '<w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr></w:tblPrChange>' % (nid(), D)))
    _n[0] = 0
    case("T13", "삽입된 표 행 (trPr/w:ins)",
         TBL([("", [P(R("r1a")), P(R("r1b"))]),
              ('<w:trPr><w:ins w:id="%d" w:author="A" w:date="%s"/></w:trPr>' % (nid(), D), [P(INS(R("r2a"))), P(INS(R("r2b")))])]))
    _n[0] = 0
    case("T14", "삭제된 표 행 (trPr/w:del)",
         TBL([("", [P(R("r1a")), P(R("r1b"))]),
              ('<w:trPr><w:del w:id="%d" w:author="A" w:date="%s"/></w:trPr>' % (nid(), D), [P(DEL(DR("r2a"))), P(DEL(DR("r2b")))])]))
    _n[0] = 0
    case("T15", "moveFrom / moveTo 쌍",
         '<w:p><w:moveFromRangeStart w:id="8" w:name="mv1" w:author="A" w:date="%s"/><w:moveFrom w:id="9" w:author="A" w:date="%s">%s</w:moveFrom><w:moveFromRangeEnd w:id="8"/></w:p>'
         % (D, D, DR("moved text")) +
         '<w:p><w:moveToRangeStart w:id="10" w:name="mv1" w:author="A" w:date="%s"/><w:moveTo w:id="11" w:author="A" w:date="%s">%s</w:moveTo><w:moveToRangeEnd w:id="10"/></w:p>'
         % (D, D, R("moved text")))
    _n[0] = 0
    case("T16", "하이퍼링크 안의 w:ins",
         P('<w:hyperlink r:id="rIdL">' + INS(R("link text")) + "</w:hyperlink>" + R(" end")),
         rels=[("rIdL", "hyperlink", "https://example.com/", True)])
    _n[0] = 0
    case("T17", "필드 결과 안의 w:ins (QUOTE 필드)",
         P('<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> QUOTE "x" </w:instrText></w:r>'
           '<w:r><w:fldChar w:fldCharType="separate"/></w:r>' + INS(R("field result")) +
           '<w:r><w:fldChar w:fldCharType="end"/></w:r>' + R(" end")))
    _n[0] = 0
    case("T18", "w:ins 안에 다른 작성자의 w:del",
         P(R("A ") + INS(R("keep ") + DEL(DR("gone", ), "B"), "A") + R(" Z")))
    _n[0] = 0
    case("T19", "표 셀 안의 삽입", TBL([("", [P(R("cell")), P(INS(R("cell ins")))])]))
    _n[0] = 0
    case("T20", "머리글 안의 삽입 (header1.xml)",
         P(R("body text")) + '<w:sectPr><w:headerReference w:type="default" r:id="rIdH"/></w:sectPr>',
         parts={"word/header1.xml": '<w:hdr %s>%s</w:hdr>' % (NS, P(R("hdr ") + INS(R("header ins"))))},
         rels=[("rIdH", "header", "header1.xml", False)])
    _n[0] = 0
    case("T21", "각주 안의 삽입 (footnotes.xml)",
         P(R("note here") + '<w:r><w:footnoteReference w:id="1"/></w:r>'),
         parts={"word/footnotes.xml": ('<w:footnotes %s>'
                                       '<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>'
                                       '<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>'
                                       '<w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r>%s</w:p></w:footnote></w:footnotes>')
                % (NS, R(" foot ") + INS(R("footnote ins")))},
         rels=[("rIdF", "footnotes", "footnotes.xml", False)])
    _n[0] = 0
    case("T22", "글상자(VML textbox) 안의 삽입",
         P(R("before ") + '<w:r><w:pict><v:shape id="tb1" style="position:absolute;width:200pt;height:40pt" stroked="f">'
           '<v:textbox><w:txbxContent>%s</w:txbxContent></v:textbox></v:shape></w:pict></w:r>'
           % P(INS(R("box ins"))) + R(" after")))
    _n[0] = 0
    case("T23", "작성자 A의 ins 바로 뒤에 작성자 B의 ins", P(R("A ") + INS(R("one"), "A") + INS(R("two"), "B") + R(" Z")))
    _n[0] = 0
    case("T24", "같은 작성자 ins 두 개가 시간만 다름 (날짜 차이)",
         P(R("A ") + INS(R("one"), "A", "2026-12-01T00:00:00Z") + INS(R("two"), "A", "2026-12-02T00:00:00Z") + R(" Z")))
    return cases


COMMENT_CASE = {
    "id": "C01", "desc": "comments.xml만 있는 파일 (commentsExtended 없음)",
    "body": P('<w:commentRangeStart w:id="0"/>' + R("Hello") + '<w:commentRangeEnd w:id="0"/>'
              '<w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="0"/></w:r>' + R(" world")),
    "parts": {"word/comments.xml": (
        '<w:comments %s><w:comment w:id="0" w:author="Reviewer" w:initials="RV" w:date="%s">'
        '<w:p><w:pPr><w:pStyle w:val="CommentText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:annotationRef/></w:r>'
        '<w:r><w:t>first comment</w:t></w:r></w:p></w:comment></w:comments>') % (NS, D)},
    "rels": [("rIdC", "comments", "comments.xml", False)],
}


# ---------------------------------------------------------------- package writer

CT_TYPES = {
    "word/document.xml": CT_MAIN + ".document.main+xml",
    "word/comments.xml": CT_MAIN + ".comments+xml",
    "word/footnotes.xml": CT_MAIN + ".footnotes+xml",
    "word/header1.xml": CT_MAIN + ".header+xml",
    "word/settings.xml": CT_MAIN + ".settings+xml",
    "word/styles.xml": CT_MAIN + ".styles+xml",
    "word/commentsExtended.xml": CT_MAIN + ".commentsExtended+xml",
    "word/commentsIds.xml": CT_MAIN + ".commentsIds+xml",
    "word/people.xml": CT_MAIN + ".people+xml",
    "word/endnotes.xml": CT_MAIN + ".endnotes+xml",
}
RELS_HEAD = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
             '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">')
ROOT_RELS = (RELS_HEAD + '<Relationship Id="rId1" Type="%sofficeDocument" Target="word/document.xml"/></Relationships>') % RT


def write_docx(path, body, parts=None, rels=None):
    parts = parts or {}
    doc = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document %s><w:body>%s</w:body></w:document>' % (NS, body)
    rel_xml = RELS_HEAD
    for rid, typ, target, ext in rels or []:
        t = typ if typ.startswith("http") else "http://schemas.openxmlformats.org/officeDocument/2006/relationships/" + typ
        rel_xml += '<Relationship Id="%s" Type="%s" Target="%s"%s/>' % (
            rid, t, esc(target), ' TargetMode="External"' if ext else "")
    rel_xml += "</Relationships>"
    overrides = {"/word/document.xml": CT_TYPES["word/document.xml"]}
    for name in parts:
        overrides["/" + name] = CT_TYPES.get(name, "application/xml")
    ct = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
          '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
          '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
          '<Default Extension="xml" ContentType="application/xml"/>')
    ct += "".join('<Override PartName="%s" ContentType="%s"/>' % kv for kv in overrides.items()) + "</Types>"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", ct)
        z.writestr("_rels/.rels", ROOT_RELS)
        z.writestr("word/document.xml", doc)
        z.writestr("word/_rels/document.xml.rels", rel_xml)
        for name, xml in parts.items():
            z.writestr(name, xml if xml.startswith("<?xml") else '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' + xml)


WATCHED = re.compile(r"^(word/(comments|commentsExtended|commentsIds|commentsExtensible|people|footnotes|header\d*|footer\d*)\.xml|word/_rels/document\.xml\.rels|\[Content_Types\]\.xml)$")


def compact(xml):
    xml = re.sub(r'<\?xml[^>]*\?>', "", xml)
    xml = re.sub(r'\s+xmlns:\w+="[^"]*"', "", xml)
    xml = re.sub(r'\s+w:rsid\w*="[^"]*"', "", xml)
    return xml


def read_parts(path):
    out = {}
    with zipfile.ZipFile(path) as z:
        names = z.namelist()
        doc = z.read("word/document.xml").decode("utf-8")
        m = re.search(r"<w:body>(.*)</w:body>", doc, re.S)
        out["body"] = compact(m.group(1)) if m else ""
        for n in names:
            if WATCHED.match(n):
                out[n] = compact(z.read(n).decode("utf-8"))
    return out


# ---------------------------------------------------------------- COM helpers

def sig(r):
    return [int(r.Type), str(r.Author), str(r.Range.Text)]


def revs(doc):
    return [sig(doc.Revisions.Item(i)) for i in range(1, doc.Revisions.Count + 1)]


def rev_spans(doc):
    return [(int(doc.Revisions.Item(i).Range.Start), int(doc.Revisions.Item(i).Range.End)) for i in range(1, doc.Revisions.Count + 1)]


def sel_sigs(rng):
    return [sig(rng.Revisions.Item(i)) for i in range(1, rng.Revisions.Count + 1)]


def comments(doc):
    """Word's own comment list in document order. ancestor = 1-based index of the parent comment, or None."""
    out = []
    for i in range(1, doc.Comments.Count + 1):
        c = doc.Comments.Item(i)
        anc = c.Ancestor
        anc_idx = int(anc.Index) if anc is not None else None
        out.append({"i": i, "author": str(c.Author), "text": str(c.Range.Text), "done": bool(c.Done), "ancestor": anc_idx})
    return out


def open_doc(word, path):
    return word.Documents.Open(path, ReadOnly=False, Visible=False, OpenAndRepair=False, NoEncodingDialog=True)


def save_parts(doc, scratch, tag):
    out = os.path.join(scratch, "%s_%d.docx" % (tag, nid()))
    doc.SaveAs2(FileName=out, FileFormat=16)
    # the file stays in the scratch folder until Word closes it; measure() removes the folder at the end
    return read_parts(out)


# ---------------------------------------------------------------- tracked-change runs

def caret_pos(s, e):
    return s if e - s < 2 else s + (e - s) // 2


def walk(doc, word):
    """Selection.NextRevision / PreviousRevision from document start / end (Word's own traversal)."""
    sel = doc.ActiveWindow.Selection
    nxt, prv = [], []
    sel.SetRange(0, 0)
    last = -1
    for _ in range(80):
        sel.NextRevision(False)
        if sel.Start == last:
            break
        last = sel.Start
        nxt.append([int(sel.Start), int(sel.End), sel_sigs(sel.Range)])
    end = int(doc.Content.End)
    sel.SetRange(end, end)
    last = -1
    for _ in range(80):
        sel.PreviousRevision(False)
        if sel.Start == last:
            break
        last = sel.Start
        prv.append([int(sel.Start), int(sel.End), sel_sigs(sel.Range)])
    return nxt, prv


def enumerate_case(word, inp, scratch, case_id):
    doc = open_doc(word, inp)
    try:
        rec = {"kind": "case", "id": case_id, "revs": revs(doc), "spans": rev_spans(doc),
               "comments": len(comments(doc))}
        rec["next"], rec["prev"] = walk(doc, word)
        return rec
    finally:
        doc.Close(0)


def track_run(word, inp, scratch, case_id, name, act, s, e, pos, method="item", mso=False):
    """method: item = Revision.Accept/Reject for each revision in Selection.Range.Revisions;
    collection = Revisions.AcceptAll/RejectAll on that same collection; mso = CommandBars.ExecuteMso.
    The selection is set to (s, e) first; s == e is the caret."""
    doc = open_doc(word, inp)
    try:
        pre = revs(doc)
        sel = doc.ActiveWindow.Selection
        sel.SetRange(s, e)
        target = sel_sigs(sel.Range)
        sel_text = str(doc.Range(s, e).Text)
        if mso:
            word.CommandBars.ExecuteMso("ReviewAcceptChange" if act == "accept" else "ReviewRejectChange")
        elif act in ("accept", "reject") and method == "item":
            objs = [sel.Range.Revisions.Item(i) for i in range(1, sel.Range.Revisions.Count + 1)]
            for o in objs:
                o.Accept() if act == "accept" else o.Reject()
        elif act == "accept":
            sel.Range.Revisions.AcceptAll()
        elif act == "reject":
            sel.Range.Revisions.RejectAll()
        elif act == "all_accept":
            doc.Revisions.AcceptAll()
        elif act == "all_reject":
            doc.Revisions.RejectAll()
        post = revs(doc)
        parts = save_parts(doc, scratch, "%s_%s" % (case_id, name))
    finally:
        doc.Close(0)
    removed = list((collections.Counter(map(tuple, pre)) - collections.Counter(map(tuple, post))).elements())
    added = list((collections.Counter(map(tuple, post)) - collections.Counter(map(tuple, pre))).elements())
    return {"kind": "track", "case": case_id, "op": name, "pos": pos, "act": act, "method": method if not mso else "mso",
            "sel": [s, e], "sel_text": sel_text, "set": target, "pre": pre, "post": post,
            "pre_n": len(pre), "post_n": len(post), "removed": [list(x) for x in removed],
            "added": [list(x) for x in added], "after": parts}


def track_runs_for(sess, inp, scratch, case_id, enum):
    out = []
    revs_ = enum["revs"]
    spans = enum["spans"]
    n = len(revs_)
    if n == 0:
        return out
    positions = sorted({0, n // 2, n - 1})
    for k in positions:
        s, e = spans[k]
        c = caret_pos(s, e)
        for act in ("accept", "reject"):
            out.append(sess.call(track_run, inp, scratch, case_id, "%s_caret" % act, act, c, c, k, "item"))
            if k == 0:
                out.append(sess.call(track_run, inp, scratch, case_id, "coll_%s_caret" % act, act, c, c, k, "collection"))
    # ExecuteMso cross-check at the first change
    s, e = spans[0]
    c = caret_pos(s, e)
    for act in ("accept", "reject"):
        out.append(sess.call(track_run, inp, scratch, case_id, "mso_%s_caret" % act, act, c, c, 0, mso=True))
    # selection over the first change exactly
    for act in ("accept", "reject"):
        out.append(sess.call(track_run, inp, scratch, case_id, "%s_whole0" % act, act, s, e, 0, "collection"))
    if n >= 2:
        s2 = spans[0][0]
        e2 = spans[1][1]
        for act in ("accept", "reject"):
            r = sess.call(track_run, inp, scratch, case_id, "%s_sel2" % act, act, s2, e2, "0-1", "collection")
            r["expect"] = [revs_[0], revs_[1]]
            out.append(r)
    # partial selection inside the first change
    if e - s >= 3:
        for act in ("accept", "reject"):
            r = sess.call(track_run, inp, scratch, case_id, "%s_partial" % act, act, s + 1, e - 1, "partial0", "collection")
            r["expect"] = [revs_[0]]
            r["pre_text"] = revs_[0][2]
            r["off"] = 1
            out.append(r)
    for act in ("all_accept", "all_reject"):
        out.append(sess.call(track_run, inp, scratch, case_id, act, act, 0, 0, "all"))
    return out


# ---------------------------------------------------------------- comment runs

COMMENT_SEQS = {
    "reply": ["add_reply"],
    "done": ["done_true", "done_false"],
    "del_parent_with_reply": ["add_reply", "delete_parent"],
    "del_reply": ["add_reply", "delete_reply"],
}


def comment_seq(word, inp, scratch, tag, seq_name, steps):
    recs = []
    doc = open_doc(word, inp)
    try:
        for idx, step in enumerate(steps):
            before = comments(doc)
            if step == "add_reply":
                parent = doc.Comments.Item(1)
                parent.Replies.Add(parent.Scope, "reply text")
            elif step == "done_true":
                doc.Comments.Item(1).Done = True
            elif step == "done_false":
                doc.Comments.Item(1).Done = False
            elif step == "delete_parent":
                doc.Comments.Item(1).Delete()
            elif step == "delete_reply":
                target = None
                for c in comments(doc):
                    if c["ancestor"] is not None:
                        target = c["i"]
                        break
                doc.Comments.Item(target).Delete()
            after = comments(doc)
            parts = save_parts(doc, scratch, "%s_%s_%d" % (tag, seq_name, idx))
            recs.append({"kind": "comment", "input": tag, "seq": seq_name, "step": idx, "op": step,
                         "com_before": before, "com_after": after, "after": parts})
    finally:
        doc.Close(0)
    return recs


# ---------------------------------------------------------------- measure

class Session:
    """One Word instance at a time. A COM failure is recorded as an error line and Word is started again, so one
    failing operation does not stop the other cases."""

    def __init__(self):
        import pythoncom
        import win32com.client as wc
        self.pythoncom = pythoncom
        self.wc = wc
        pythoncom.CoInitialize()
        self.word = None
        self.start()

    def start(self):
        self.word = self.wc.DispatchEx("Word.Application")
        self.word.Visible = False
        self.word.DisplayAlerts = 0

    def stop(self):
        try:
            if self.word is not None:
                self.word.Quit(0)
        except Exception:
            pass
        self.word = None

    def reset(self):
        self.stop()
        self.start()

    def call(self, fn, *a, **k):
        try:
            return fn(self.word, *a, **k)
        except Exception as e:
            rec = {"kind": "error", "fn": fn.__name__, "args": [repr(x)[:160] for x in a], "error": str(e)[:200]}
            self.reset()
            return rec

    def close(self):
        self.stop()
        self.pythoncom.CoUninitialize()


def save_as(word, src, dst):
    doc = open_doc(word, src)
    try:
        doc.SaveAs2(FileName=dst, FileFormat=16)
    finally:
        doc.Close(0)
    return dst


def measure(out_path, only):
    cases = build_cases()
    scratch = tempfile.mkdtemp(prefix="wreview_")
    sess = Session()
    ver = sess.call(lambda w: (str(w.Version), str(w.Build)))
    lines = [{"kind": "meta", "word": ver[0], "build": ver[1], "measured": datetime.date.today().isoformat(),
              "generator": "tests/word-oracle/review_edit_cases.py"}]
    try:
        for c in cases:
            if only and not c["id"].startswith(only):
                continue
            inp = os.path.join(scratch, "%s.docx" % c["id"])
            write_docx(inp, c["body"], c["parts"], c["rels"])
            lines.append({"kind": "input", "id": c["id"], "desc": c["desc"], "parts": read_parts(inp)})
            enum = sess.call(enumerate_case, inp, scratch, c["id"])
            lines.append(enum)
            if enum.get("kind") == "error":
                continue
            lines.extend(track_runs_for(sess, inp, scratch, c["id"], enum))
        if not only or only.startswith("C"):
            c = COMMENT_CASE
            cinp = os.path.join(scratch, "C01.docx")
            write_docx(cinp, c["body"], c["parts"], c["rels"])
            lines.append({"kind": "input", "id": "C01", "desc": c["desc"], "parts": read_parts(cinp)})
            w0 = os.path.join(scratch, "C01_word.docx")
            sess.call(save_as, cinp, w0)
            lines.append({"kind": "input", "id": "C01w", "desc": "C01을 Word가 한 번 저장한 파일", "parts": read_parts(w0)})
            for tag, src in (("raw", cinp), ("word", w0)):
                for seq, steps in COMMENT_SEQS.items():
                    res = sess.call(comment_seq, src, scratch, tag, seq, steps)
                    if isinstance(res, dict):
                        lines.append(res)
                    else:
                        lines.extend(res)
    finally:
        sess.close()
        shutil.rmtree(scratch, ignore_errors=True)
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        for rec in lines:
            # people.xml holds the account of the signed-in Word user.
            line = json.dumps(rec, ensure_ascii=False, separators=(",", ":"))
            f.write(re.sub(r'(userId=\\*")[^"\\]+', r"\g<1>0", line) + "\n")
    print("wrote", len(lines), "lines to", out_path)


# ---------------------------------------------------------------- check

TAG_IN_BODY = re.compile(r"<w:(ins|del|moveFrom|moveTo|rPrChange|pPrChange|tblPrChange|trPrChange|tcPrChange|sectPrChange)\b")


def rules_for(lines):
    results = collections.defaultdict(lambda: {"pass": 0, "fail": [], "na": 0})

    def judge(rule, ok, where):
        if ok is None:
            results[rule]["na"] += 1
        elif ok:
            results[rule]["pass"] += 1
        else:
            results[rule]["fail"].append(where)

    cases = {r["id"]: r for r in lines if r["kind"] == "case"}
    tracks = [r for r in lines if r["kind"] == "track"]
    comms = [r for r in lines if r["kind"] == "comment"]
    by_case = collections.defaultdict(list)
    for r in tracks:
        by_case[r["case"]].append(r)

    for r in tracks:
        where = "%s %s" % (r["case"], r["op"])
        caret_op = r["op"].endswith("_caret") and not r["op"].startswith(("mso_", "coll_"))
        if r["op"].startswith("coll_"):
            judge("R1c Revisions.AcceptAll/RejectAll on a collapsed caret removes the caret revision", sorted(map(tuple, r["removed"])) == sorted(map(tuple, r["set"])), where)
        if caret_op:
            judge("R1 캐럿 Accept/Reject는 캐럿 위치의 Range.Revisions 집합만 제거", sorted(map(tuple, r["removed"])) == sorted(map(tuple, r["set"])), where)
        if r["op"].endswith("_whole0"):
            judge("R1b 첫 변경 전체 선택 Accept/Reject는 그 변경만 제거", sorted(map(tuple, r["removed"])) == sorted(map(tuple, r["set"])), where)
        if r["op"].startswith("mso_"):
            base = [x for x in by_case[r["case"]] if x["op"] == r["act"] + "_caret" and x["pos"] == 0]
            if base:
                same = base[0]["after"]["body"] == r["after"]["body"] and sorted(map(tuple, base[0]["removed"])) == sorted(map(tuple, r["removed"]))
                judge("R2 ExecuteMso 리본 명령 = Range.Revisions.AcceptAll/RejectAll", same, where)
        if "_sel2" in r["op"]:
            judge("R3 두 변경에 걸친 선택은 두 변경만 제거", sorted(map(tuple, r["removed"])) == sorted(map(tuple, r["expect"])), where)
        if "_partial" in r["op"]:
            rev0 = r["expect"][0]
            residue = "".join(x[2] for x in r["post"] if x[0] == rev0[0] and x[1] == rev0[1])
            want = r["pre_text"][:r["off"]] + r["pre_text"][r["off"] + len(r["sel_text"]):]
            judge("R4 부분 선택은 선택한 글자만 처리하고 나머지는 같은 변경으로 남김", residue == want, where + " residue=%r want=%r" % (residue, want))
        if r["op"] in ("all_accept", "all_reject"):
            clean = r["post_n"] == 0 and not TAG_IN_BODY.search(r["after"]["body"])
            judge("R6 전체 Accept/Reject 후 변경 표시 없음", clean, where)
        if caret_op and any(x[0] in PROP_TYPES for x in r["removed"]):
            judge("R7 속성 변경 처리 후 PrChange 태그 없음", "PrChange" not in r["after"]["body"], where)
    for cid, c in cases.items():
        if c.get("next"):
            starts = [x[0] for x in c["next"]]
            seen = collections.Counter(tuple(sorted(map(tuple, x[2]))) for x in c["next"] if x[2])
            covered = set(map(tuple, c["revs"])) <= set(t for x in c["next"] for s in x[2] for t in [tuple(s)])
            judge("R5a Next는 시작 위치가 증가하며 모든 변경을 방문", starts == sorted(starts) and len(set(starts)) == len(starts) and covered, cid)
            pstarts = [x[0] for x in c["prev"]]
            judge("R5b Previous는 Next와 같은 정지점을 역순으로 방문", pstarts == sorted(pstarts, reverse=True) and sorted(pstarts) == sorted(starts), cid)
    for r in comms:
        where = "%s %s %s" % (r["input"], r["seq"], r["op"])
        ca, cb = r["com_before"], r["com_after"]
        if r["op"] == "add_reply":
            judge("C1 Replies.Add는 부모에 종속된 댓글을 하나 더함", len(cb) == len(ca) + 1 and any(x["ancestor"] for x in cb), where)
        if r["op"] == "done_true":
            judge("C2 Done=True는 부모 댓글의 완료 표시를 켬", bool(cb) and cb[0]["done"] is True, where)
        if r["op"] == "done_false":
            judge("C3 Done=False는 완료 표시를 끔", bool(cb) and cb[0]["done"] is False, where)
        if r["op"] == "delete_parent":
            replies = [x for x in ca if x["ancestor"] == 1]
            judge("C4 부모 삭제 시 답글도 함께 삭제", len(cb) == len(ca) - 1 - len(replies), where)
        if r["op"] == "delete_reply":
            judge("C5 답글 삭제 시 부모는 남음", len(cb) == len(ca) - 1 and bool(cb) and cb[0]["ancestor"] is None, where)
    return results


def check(path):
    with open(path, encoding="utf-8") as f:
        lines = [json.loads(x) for x in f if x.strip()]
    res = rules_for(lines)
    tot = sum(1 for r in lines if r["kind"] in ("track", "comment"))
    print("records track+comment:", tot)
    for rule in sorted(res):
        v = res[rule]
        print("%s: pass %d, fail %d, n/a %d" % (rule, v["pass"], len(v["fail"]), v["na"]))
        for w in v["fail"]:
            print("   FAIL", w)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        print(__doc__)
        sys.exit(2)
    mode, path = sys.argv[1], sys.argv[2]
    if mode == "measure":
        only = sys.argv[sys.argv.index("--only") + 1] if "--only" in sys.argv else ""
        measure(path, only)
    elif mode == "check":
        check(path)
    else:
        print(__doc__)
        sys.exit(2)
