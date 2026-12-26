# -*- coding: utf-8 -*-
"""Word 16 review model, second pass (docs/office/word-review-model.md section 7).

    python -I tests/word-oracle/review_fix_cases.py delete OUT.jsonl
    python -I tests/word-oracle/review_fix_cases.py done OUT.jsonl
    python -I tests/word-oracle/review_fix_cases.py story OUT.jsonl
    python -I tests/word-oracle/review_fix_cases.py table OUT.jsonl
    python -I tests/word-oracle/review_fix_cases.py move OUT.jsonl

Each part is one Word session group (one Session object, restarted on COM failure). Parts run one after another.
Word never receives Comment.Done = ...: resolved state is written into commentsExtended.xml as a file and read back.
Reuses the package writer, the Session class and the read/compare helpers of review_edit_cases.py.
"""
import collections
import datetime
import json
import os
import shutil
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import review_edit_cases as rc  # noqa: E402

NS = rc.NS
D = rc.D
P, R, DR, INS, DEL = rc.P, rc.R, rc.DR, rc.INS, rc.DEL
MS_REL = "http://schemas.microsoft.com/office/"


def cmt_parts(items):
    """items: dicts with id, pid (w14:paraId), author, text, parent (pid or None), done (0/1)."""
    comments = "".join(
        '<w:comment w:id="%d" w:author="%s" w:initials="X" w:date="%s"><w:p w14:paraId="%s" w14:textId="77777777">'
        '<w:pPr><w:pStyle w:val="CommentText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr>'
        '<w:annotationRef/></w:r><w:r><w:t>%s</w:t></w:r></w:p></w:comment>'
        % (it["id"], it["author"], D, it["pid"], it["text"]) for it in items)
    ext = "".join('<w15:commentEx w15:paraId="%s"%s w15:done="%d"/>' % (
        it["pid"], ' w15:paraIdParent="%s"' % it["parent"] if it["parent"] else "", it["done"]) for it in items)
    ids = "".join('<w16cid:commentId w16cid:paraId="%s" w16cid:durableId="%08X"/>' % (it["pid"], 0x3A000000 + it["id"])
                  for it in items)
    body_starts = "".join('<w:commentRangeStart w:id="%d"/>' % it["id"] for it in items)
    body_ends = "".join('<w:commentRangeEnd w:id="%d"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr>'
                        '<w:commentReference w:id="%d"/></w:r>' % (it["id"], it["id"]) for it in items)
    body = P(body_starts + R("Hello") + body_ends + R(" world"))
    parts = {
        "word/comments.xml": '<w:comments %s>%s</w:comments>' % (NS, comments),
        "word/commentsExtended.xml": '<w15:commentsEx %s>%s</w15:commentsEx>' % (NS, ext),
        "word/commentsIds.xml": '<w16cid:commentsIds %s>%s</w16cid:commentsIds>' % (NS, ids),
    }
    rels = [("rIdC", "comments", "comments.xml", False),
            ("rIdE", MS_REL + "2011/relationships/commentsExtended", "commentsExtended.xml", False),
            ("rIdI", MS_REL + "2016/09/relationships/commentsIds", "commentsIds.xml", False)]
    return body, parts, rels


def thread_items(done_parent=0, done_reply1=0, done_reply2=0, with_reply2=True):
    items = [{"id": 0, "pid": "1A000001", "author": "Reviewer", "text": "parent", "parent": None, "done": done_parent},
             {"id": 1, "pid": "1A000002", "author": "Replier", "text": "reply one", "parent": "1A000001", "done": done_reply1}]
    if with_reply2:
        items.append({"id": 2, "pid": "1A000003", "author": "Replier", "text": "reply two", "parent": "1A000001",
                      "done": done_reply2})
    return items


def write_case(path, items):
    body, parts, rels = cmt_parts(items)
    rc.write_docx(path, body, parts, rels)


# ---------------------------------------------------------------- delete

def delete_op(word, inp, scratch, tag, method, idx):
    doc = rc.open_doc(word, inp)
    try:
        before = rc.comments(doc)
        if method == "com_delete":
            doc.Comments.Item(idx).Delete()
        elif method == "com_recursive":
            doc.Comments.Item(idx).DeleteRecursively()
        elif method.startswith("mso:"):
            c = doc.Comments.Item(idx)
            sel = doc.ActiveWindow.Selection
            sel.SetRange(c.Scope.Start, c.Scope.End)
            word.CommandBars.ExecuteMso(method[4:])
        after = rc.comments(doc)
        parts = rc.save_parts(doc, scratch, "%s_%s_%d" % (tag, method.replace(":", "_"), idx))
    finally:
        doc.Close(0)
    return {"kind": "delete", "input": tag, "method": method, "idx": idx, "com_before": before,
            "com_after": after, "after": parts}


def part_delete(sess, scratch, out):
    lines = []
    methods = ["com_delete", "com_recursive", "mso:ReviewDeleteComment",
               "mso:ReviewDeleteCommentThread", "mso:ReviewDeleteThread"]
    # parent with two replies (ids 0, 1, 2): delete the parent (idx 1) or the first reply (idx 2)
    for tag_v, idx in (("parent", 1), ("reply", 2)):
        for m in methods:
            inp = os.path.join(scratch, "del_%s_%s.docx" % (tag_v, m.replace(":", "_")))
            write_case(inp, thread_items())
            lines.append(sess.call(delete_op, inp, scratch, tag_v, m, idx))
    # parent with one reply: delete the reply

    for m in ("com_delete", "com_recursive", "mso:ReviewDeleteComment"):
        inp = os.path.join(scratch, "del_single_%s.docx" % m.replace(":", "_"))
        write_case(inp, thread_items(with_reply2=False))
        lines.append(sess.call(delete_op, inp, scratch, "single_reply", m, 2))
    write_lines(out, lines)


# ---------------------------------------------------------------- resolved state from file

def done_op(word, inp, scratch, tag):
    doc = rc.open_doc(word, inp)
    try:
        before = rc.comments(doc)
        parts = rc.save_parts(doc, scratch, tag)
    finally:
        doc.Close(0)
    return {"kind": "done", "input": tag, "com_before": before, "after": parts}


def part_done(sess, scratch, out):
    lines = []
    variants = {
        "parent_only": (1, 0, 0),
        "parent_and_reply": (1, 1, 0),
        "reply_only": (0, 1, 0),
    }
    for name, (dp, dr1, dr2) in variants.items():
        inp = os.path.join(scratch, "done_%s.docx" % name)
        write_case(inp, thread_items(dp, dr1, dr2, with_reply2=False))
        lines.append(sess.call(done_op, inp, scratch, name))
    write_lines(out, lines)


# ---------------------------------------------------------------- story revisions

STORY_CASE = {
    "id": "S01",
    "desc": "머리글·각주·미주·글상자 안의 변경 (본문에는 변경 없음)",
    "body": P(R("body text") + '<w:r><w:footnoteReference w:id="1"/></w:r>' + '<w:r><w:endnoteReference w:id="1"/></w:r>'
              + '<w:r><w:pict><v:shape id="tb1" style="position:absolute;width:200pt;height:40pt" stroked="f">'
                '<v:textbox><w:txbxContent>%s</w:txbxContent></v:textbox></v:shape></w:pict></w:r>'
              % P(INS(R("box ins"), "A")))
    + '<w:sectPr><w:headerReference w:type="default" r:id="rIdH"/></w:sectPr>',
    "parts": {
        "word/header1.xml": '<w:hdr %s>%s</w:hdr>' % (NS, P(INS(R("header ins"), "A") + DEL(DR("header del"), "B"))),
        "word/footnotes.xml": ('<w:footnotes %s>'
                               '<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>'
                               '<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>'
                               '<w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r>%s</w:p></w:footnote></w:footnotes>')
        % (NS, INS(R(" foot ins"), "A")),
        "word/endnotes.xml": ('<w:endnotes %s>'
                              '<w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>'
                              '<w:endnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:endnote>'
                              '<w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r>%s</w:p></w:endnote></w:endnotes>')
        % (NS, INS(R(" end ins"), "A")),
    },
    "rels": [("rIdH", "header", "header1.xml", False), ("rIdF", "footnotes", "footnotes.xml", False),
             ("rIdN", "endnotes", "endnotes.xml", False)],
}


def story_list(doc):
    """(story type, ordinal in chain, StoryRange) for every story Word reports."""
    out = []
    for t in range(1, 12):
        try:
            sr = doc.StoryRanges(t)
        except Exception:
            continue
        n = 0
        while sr is not None:
            out.append((t, n, sr))
            n += 1
            sr = sr.NextStoryRange
    return out


def story_revs(doc):
    res = []
    for t, n, sr in story_list(doc):
        for i in range(1, sr.Revisions.Count + 1):
            res.append([t, n] + rc.sig(sr.Revisions.Item(i)))
    return res


def story_enum_op(word, inp, scratch, tag):
    doc = rc.open_doc(word, inp)
    try:
        stories = [[t, n, int(sr.StoryType), len(sr.Text)] for t, n, sr in story_list(doc)]
        revs_ = story_revs(doc)
    finally:
        doc.Close(0)
    return {"kind": "story_enum", "input": tag, "stories": stories, "revs": revs_}


def story_op(word, inp, scratch, tag, t, n, act, k):
    doc = rc.open_doc(word, inp)
    try:
        pre = story_revs(doc)
        target = None
        for tt, nn, sr in story_list(doc):
            if tt == t and nn == n:
                target = sr
        # Story-range Revision.Accept/Reject fails without a selected window; select the story, then act on
        # Selection.Range.Revisions (the same object path as the body).
        doc.Activate()
        target.Select()
        sel = doc.ActiveWindow.Selection
        item = sel.Range.Revisions.Item(k + 1)
        sig_target = rc.sig(item)
        if act == "accept":
            item.Accept()
        else:
            item.Reject()
        post = story_revs(doc)
        parts = rc.save_parts(doc, scratch, "%s_%d_%d_%s" % (tag, t, n, act))
    finally:
        doc.Close(0)
    removed = list((collections.Counter(map(tuple, pre)) - collections.Counter(map(tuple, post))).elements())
    added = list((collections.Counter(map(tuple, post)) - collections.Counter(map(tuple, pre))).elements())
    return {"kind": "story", "input": tag, "story": [t, n], "k": k, "act": act, "target": sig_target,
            "pre": pre, "post": post, "removed": [list(x) for x in removed], "added": [list(x) for x in added],
            "after": parts}


def part_story(sess, scratch, out):
    lines = []
    inp = os.path.join(scratch, "S01.docx")
    rc.write_docx(inp, STORY_CASE["body"], STORY_CASE["parts"], STORY_CASE["rels"])
    en = sess.call(story_enum_op, inp, scratch, "S01")
    lines.append(en)
    if en.get("kind") != "error":
        for st in sorted({tuple(r[:2]) for r in en["revs"]}):
            for act in ("accept", "reject"):
                lines.append(sess.call(story_op, inp, scratch, "S01", st[0], st[1], act, 0))
    write_lines(out, lines)


# ---------------------------------------------------------------- table property change

def table_op(word, inp, scratch, tag, method, act):
    doc = rc.open_doc(word, inp)
    try:
        pre_n = doc.Revisions.Count
        tbl = doc.Tables(1)
        sel = doc.ActiveWindow.Selection
        sel.SetRange(tbl.Range.Start, tbl.Range.End)
        sel_sig = rc.sel_sigs(sel.Range)
        if method == "mso":
            word.CommandBars.ExecuteMso("ReviewAcceptChange" if act == "accept" else "ReviewRejectChange")
        else:
            if act == "accept":
                sel.Range.Revisions.AcceptAll()
            else:
                sel.Range.Revisions.RejectAll()
        post_n = doc.Revisions.Count
        parts = rc.save_parts(doc, scratch, "%s_%s_%s" % (tag, method, act))
    finally:
        doc.Close(0)
    return {"kind": "table", "input": tag, "method": method, "act": act, "pre_n": pre_n, "post_n": post_n,
            "sel_revs": sel_sig, "after": parts}


def part_table(sess, scratch, out):
    lines = []
    body = [c for c in rc.build_cases() if c["id"] == "T12"][0]
    inp = os.path.join(scratch, "T12.docx")
    rc.write_docx(inp, body["body"], body["parts"], body["rels"])
    lines.append({"kind": "input", "id": "T12", "parts": rc.read_parts(inp)})
    for method in ("mso", "coll"):
        for act in ("accept", "reject"):
            lines.append(sess.call(table_op, inp, scratch, "T12", method, act))
    write_lines(out, lines)


# ---------------------------------------------------------------- moves made by Word

def make_move(word, src, dst):
    """Word itself makes the move: TrackRevisions and TrackMoves on, cut paragraph 1, paste before paragraph 3."""
    doc = rc.open_doc(word, src)
    try:
        doc.TrackRevisions = True
        doc.TrackMoves = True
        doc.Paragraphs(1).Range.Cut()
        at = doc.Paragraphs(3).Range.Start
        doc.Range(at, at).Paste()
        revs_ = rc.revs(doc)
        parts = rc.save_parts(doc, os.path.dirname(dst), "move_src")
        doc.SaveAs2(FileName=dst, FileFormat=16)
    finally:
        doc.Close(0)
    return {"kind": "move_src", "revs": revs_, "after": parts}


def move_op(word, inp, scratch, tag, typ, act):
    doc = rc.open_doc(word, inp)
    try:
        pre = rc.revs(doc)
        idx = None
        for i in range(1, doc.Revisions.Count + 1):
            if int(doc.Revisions.Item(i).Type) == typ:
                idx = i
                break
        if idx is None:
            raise RuntimeError("no revision of type %d" % typ)
        item = doc.Revisions.Item(idx)
        if act == "accept":
            item.Accept()
        else:
            item.Reject()
        post = rc.revs(doc)
        parts = rc.save_parts(doc, scratch, "%s_%d_%s" % (tag, typ, act))
    finally:
        doc.Close(0)
    return {"kind": "move", "input": tag, "side": "moveFrom" if typ == 14 else "moveTo", "act": act,
            "pre": pre, "post": post, "after": parts}


def part_move(sess, scratch, out):
    lines = []
    src_in = os.path.join(scratch, "move_plain.docx")
    rc.write_docx(src_in, P(R("Alpha")) + P(R("Beta")) + P(R("Gamma")), {}, [])
    dst = os.path.join(scratch, "move_src.docx")
    lines.append(sess.call(make_move, src_in, dst))
    if lines[-1].get("kind") == "error":
        write_lines(out, lines)
        return
    for typ in (14, 15):
        for act in ("accept", "reject"):
            lines.append(sess.call(move_op, dst, scratch, "word_move", typ, act))
    write_lines(out, lines)


# ---------------------------------------------------------------- driver

def write_lines(out, lines):
    with open(out, "a", encoding="utf-8", newline="\n") as f:
        for rec in lines:
            f.write(json.dumps(rec, ensure_ascii=False, separators=(",", ":")) + "\n")
    print("appended", len(lines), "to", out)


PARTS = {"delete": part_delete, "done": part_done, "story": part_story, "table": part_table, "move": part_move}

if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in PARTS:
        print(__doc__)
        sys.exit(2)
    scratch = tempfile.mkdtemp(prefix="wfix_")
    sess = rc.Session()
    try:
        PARTS[sys.argv[1]](sess, scratch, sys.argv[2])
    finally:
        sess.close()
        shutil.rmtree(scratch, ignore_errors=True)
