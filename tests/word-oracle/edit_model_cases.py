# -*- coding: utf-8 -*-
"""Measure how Word 16 performs the DOCX edits that the product cannot yet model (docs/office/word-edit-model.md).

    python -I tests/word-oracle/edit_model_cases.py docs/office/word-edit-model.jsonl          # every case
    python -I tests/word-oracle/edit_model_cases.py out.jsonl --only rev/track/replace_across_runs

Families (each case opens a generated base document in Word, sets TrackRevisions, runs its operations through the Word
object model, saves a copy and summarises the saved package):
- rev: tracked and untracked replace / insert / delete across runs with different formatting, inside another author's
  insertion and inside the same author's insertion, paragraph insert and removal, set_text, tracked formatting
  (rPrChange, pPrChange), a cut-and-paste move, and a field update with tracking on.
- cmt: a comment range start, middle, end, whole, and the text just before and after it, tracked and untracked; comments
  added, deleted and replied to through COM, with the saved comment parts.
- hdr: header text edits in linked, own, first-page and even-page headers of sections 1 and 2, a tracked header edit, and
  LinkToPrevious through COM.

Truth: the summary of Word's saved package only (paragraph items, revision wrappers, comment markers, comment parts,
header references and texts, COM counts). Author names are scrubbed: the Word user name becomes "<me>", and the dates
are dropped. Nothing is expected by hand.

Word runs in its own DispatchEx instance, invisible, alerts off, quit in `finally`. Needs pywin32.
"""
import base64
import hashlib
import json
import os
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import word_axes as wa  # noqa: E402
import word_axes2 as wa2  # noqa: E402

W = wa.W
NSW = wa.NSW
R = wa.R
W14 = "http://schemas.microsoft.com/office/word/2010/wordml"
COMMENT_STYLES = (
    '<w:style w:type="paragraph" w:styleId="CommentText"><w:name w:val="annotation text"/><w:basedOn w:val="Normal"/>'
    '<w:rPr><w:sz w:val="20"/></w:rPr></w:style>'
    '<w:style w:type="character" w:styleId="CommentReference"><w:name w:val="annotation reference"/>'
    '<w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:sz w:val="16"/></w:rPr></w:style>'
)
CMT_REF = '<w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="%d"/></w:r>'
DATE = "2026-01-01T00:00:00Z"


def cs(i):
    return '<w:commentRangeStart w:id="%d"/>' % i


def ce(i):
    return '<w:commentRangeEnd w:id="%d"/>' % i


def ins_run(author, text):
    return '<w:ins w:id="11" w:author="%s" w:date="%s">%s</w:ins>' % (wa.esc(author), DATE, wa2.r(text))


def del_run(author, text):
    return ('<w:del w:id="12" w:author="%s" w:date="%s"><w:r><w:delText xml:space="preserve">%s</w:delText></w:r></w:del>'
            % (wa.esc(author), DATE, wa.esc(text)))


def rev_parts(own_author):
    """The review base: P001 has a bold run, P002 an insertion by `own_author`, P003 a comment (C1), P004 a deletion by
    "Rev", P005 a comment (C2), P006 plain, P007 a SEQ field. Two comments and two revisions in the base."""
    body = wa2.p(wa2.r("P001 alpha ") + wa2.r("bravo charlie", "<w:b/>") + wa2.r(" delta"))
    body += wa2.p(wa2.r("P002 echo ") + ins_run(own_author, "INSERTED one") + wa2.r(" foxtrot golf"))
    body += wa2.p(wa2.r("P003 hotel ") + cs(1) + wa2.r("india juliet kilo") + ce(1) + CMT_REF % 1 + wa2.r(" lima"))
    body += wa2.p(wa2.r("P004 mike ") + del_run("Rev", "DELETED two") + wa2.r(" november"))
    body += wa2.p(wa2.r("P005 oscar ") + cs(2) + wa2.r("papa") + ce(2) + CMT_REF % 2 + wa2.r(" quebec"))
    body += wa2.p("P006 romeo sierra tango")
    body += wa2.p(wa2.r("P007 uniform ") + wa2.field(r"SEQ Tbl \* ARABIC", "9") + wa2.r(" victor"))
    body += wa2.sect()
    comments = wa2.HEAD + '<w:comments xmlns:w="%s">%s</w:comments>' % (W, "".join(
        '<w:comment w:id="%d" w:author="Rev" w:date="%s" w:initials="R"><w:p><w:pPr><w:pStyle w:val="CommentText"/></w:pPr>'
        '<w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:annotationRef/></w:r>%s</w:p></w:comment>'
        % (i, DATE, wa2.r("C%d note" % i)) for i in (1, 2)))
    parts = [("word/comments.xml", "comments", wa2.CT_MAIN + "comments+xml", "rId4", comments)]
    return wa2.package(body, wa2.styles_xml(extra=COMMENT_STYLES), parts=parts)


# ---------------------------------------------------------------- summaries of Word's saved package

def ln(el):
    return el.tag.split("}")[1] if "}" in el.tag else el.tag


def scrub(author, me):
    if author is None:
        return None
    return "<me>" if author == me else author


def run_summary(r_el):
    texts, marks = [], []
    for c in r_el:
        name = ln(c)
        if name in ("t", "delText"):
            texts.append(c.text or "")
        elif name == "tab":
            texts.append("\t")
        elif name == "instrText":
            marks.append("instr:" + (c.text or "").strip())
        elif name == "fldChar":
            marks.append("fld:" + c.get(NSW + "fldCharType"))
        elif name == "commentReference":
            marks.append("cref:" + c.get(NSW + "id"))
    out = {"r": "".join(texts)}
    if marks:
        out["k"] = marks
    rpr = r_el.find(NSW + "rPr")
    if rpr is not None:
        names = sorted(ln(c) for c in rpr if ln(c) != "rPrChange")
        if names:
            out["rpr"] = names
        change = rpr.find(NSW + "rPrChange")
        if change is not None:
            old = change.find(NSW + "rPr")
            out["rPrChange_old"] = sorted(ln(c) for c in old) if old is not None else []
    return out


def items_summary(el, me):
    out = []
    for c in el:
        name = ln(c)
        if name == "r":
            out.append(run_summary(c))
        elif name in ("ins", "del", "moveFrom", "moveTo"):
            out.append({name: scrub(c.get(NSW + "author"), me), "items": items_summary(c, me)})
        elif name == "commentRangeStart":
            out.append({"cs": c.get(NSW + "id")})
        elif name == "commentRangeEnd":
            out.append({"ce": c.get(NSW + "id")})
        elif name in ("moveFromRangeStart", "moveFromRangeEnd", "moveToRangeStart", "moveToRangeEnd"):
            out.append({name: c.get(NSW + "name")})
        elif name in ("hyperlink", "smartTag", "sdt", "sdtContent"):
            out.extend(items_summary(c, me))
        elif name == "fldSimple":
            out.append({"fldSimple": c.get(NSW + "instr"), "items": items_summary(c, me)})
        elif name not in ("pPr", "bookmarkStart", "bookmarkEnd", "proofErr"):
            out.append({"other": name})
    return out


def visible_text(items):
    text = ""
    for it in items:
        if "r" in it:
            text += it["r"]
        elif "ins" in it:
            text += visible_text(it["items"])
        elif "fldSimple" in it:
            text += visible_text(it["items"])
    return text


def para_summary(p, me):
    out = {}
    ppr = p.find(NSW + "pPr")
    if ppr is not None:
        rpr = ppr.find(NSW + "rPr")
        if rpr is not None:
            marks = [{ln(c): scrub(c.get(NSW + "author"), me)} for c in rpr if ln(c) in ("ins", "del")]
            if marks:
                out["mark"] = marks
        change = ppr.find(NSW + "pPrChange")
        if change is not None:
            old = change.find(NSW + "pPr")
            out["pPrChange_old"] = sorted(ln(c) for c in old) if old is not None else []
        names = sorted(ln(c) for c in ppr if ln(c) not in ("rPr", "pPrChange", "sectPr"))
        if names:
            out["ppr"] = names
    out["items"] = items_summary(p, me)
    out["text"] = visible_text(out["items"])
    return out


def section_refs(sect_el):
    refs = []
    for c in sect_el:
        if ln(c) in ("headerReference", "footerReference"):
            refs.append("%s:%s:%s" % (ln(c)[:-9], c.get(NSW + "type"), c.get("{%s}id" % R)))
        elif ln(c) == "titlePg":
            refs.append("titlePg")
    return refs


def package_summary(path, me, compact=False):
    with zipfile.ZipFile(path) as z:
        names = sorted(z.namelist())
        doc = ET.fromstring(z.read("word/document.xml"))
        body = doc.find(NSW + "body")
        blocks = []
        for el in body:
            if el.tag == NSW + "p":
                summary = para_summary(el, me)
                ppr = el.find(NSW + "pPr")
                sp = ppr.find(NSW + "sectPr") if ppr is not None else None
                if sp is not None:
                    summary["sectPr"] = section_refs(sp)
                # Plain paragraphs are only counted: the body of a header case is 300 filler paragraphs.
                if compact and "sectPr" not in summary and "mark" not in summary and not any(
                        "ins" in it or "del" in it or "cs" in it or "ce" in it or "cref" in it or "rPrChange_old" in it
                        for it in summary["items"]):
                    blocks.append({"plain": summary["text"][:12]})
                else:
                    blocks.append(summary)
            elif el.tag == NSW + "sectPr":
                blocks.append({"sectPr": section_refs(el)})
            elif el.tag == NSW + "tbl":
                blocks.append({"tbl": True})
        rels = {}
        if "word/_rels/document.xml.rels" in names:
            for rel in ET.fromstring(z.read("word/_rels/document.xml.rels")):
                rels[rel.get("Id")] = rel.get("Target")
        comments = []
        if "word/comments.xml" in names:
            for c in ET.fromstring(z.read("word/comments.xml")).findall(NSW + "comment"):
                text = "".join(t.text or "" for t in c.iter(NSW + "t"))
                first_p = c.find(NSW + "p")
                comments.append({"id": c.get(NSW + "id"), "by": scrub(c.get(NSW + "author"), me), "text": text,
                                 "paraId": first_p.get("{%s}paraId" % W14) if first_p is not None else None})
            paras = [p.get("{%s}paraId" % W14) for p in ET.fromstring(z.read("word/comments.xml")).iter(NSW + "p")]
            comments_para_ids = sum(1 for x in paras if x)
        else:
            comments_para_ids = 0
        # The commentsExtended (w15) and commentsIds (w16cid) entries, by attribute names only: paraId, paraIdParent, done,
        # durableId. Their own namespaces are kept as the attribute local names.
        comment_ext = []
        if "word/commentsExtended.xml" in names:
            for el in ET.fromstring(z.read("word/commentsExtended.xml")):
                comment_ext.append({k.split("}")[-1]: v for k, v in el.attrib.items()})
        comment_ids = []
        if "word/commentsIds.xml" in names:
            for el in ET.fromstring(z.read("word/commentsIds.xml")):
                comment_ids.append({k.split("}")[-1]: v for k, v in el.attrib.items()})
        headers = {}
        for name in names:
            if name.startswith("word/header") or name.startswith("word/footer"):
                root = ET.fromstring(z.read(name))
                headers[name] = [items_summary(p_el, me) for p_el in root.iter(NSW + "p")]
        settings = z.read("word/settings.xml").decode("utf-8") if "word/settings.xml" in names else ""
        track = "trackRevisions" in settings
        section_targets = {}
        for block in blocks:
            for ref in block.get("sectPr", []):
                rid = ref.rsplit(":", 1)[-1]
                if ref.count(":") == 2:
                    section_targets[rid] = rels.get(rid)
    return {
        "parts": names,
        "blocks": blocks,
        "comments": comments,
        "comment_paraIds": comments_para_ids,
        "commentsExtended": comment_ext,
        "commentsIds": comment_ids,
        "comment_parts": [n for n in names if n.split("/")[-1] in ("commentsExtended.xml", "commentsIds.xml", "commentsExtensible.xml")],
        "headers": headers,
        "section_part_targets": section_targets,
        "track_setting": track,
    }


# ---------------------------------------------------------------- COM operations

def find_in(doc, pidx, needle):
    """The first match of `needle` in paragraph `pidx`, found by Word's Find. Character offsets are not used: a comment
    reference mark takes a position that Range.Text does not show."""
    rng = doc.Paragraphs(pidx).Range
    if not rng.Find.Execute(needle, True):
        raise ValueError("%r not in paragraph %d" % (needle, pidx))
    if rng.Text != needle:
        raise ValueError("range text %r != %r" % (rng.Text, needle))
    return rng


def comment_by_text(doc, text):
    for c in doc.Comments:
        if c.Range.Text.strip() == text:
            return c
    raise ValueError("no comment %r" % text)


def do_op(doc, op):
    kind = op[0]
    if kind == "replace":
        find_in(doc, op[1], op[2]).Text = op[3]
    elif kind == "insert_at":
        pos = find_in(doc, op[1], op[2]).End
        doc.Range(pos, pos).Text = op[3]
    elif kind == "set_text":
        wa.text_range(doc, doc.Paragraphs(op[1]), 0, -1).Text = op[2]
    elif kind == "insert_para_after":
        new = wa.new_paragraph_after(doc, doc.Paragraphs(op[1]))
        wa.text_range(doc, new, 0, -1).Text = op[2]
    elif kind == "remove_para":
        doc.Paragraphs(op[1]).Range.Delete()
    elif kind == "bold":
        find_in(doc, op[1], op[2]).Font.Bold = True
    elif kind == "align":
        doc.Paragraphs(op[1]).Alignment = op[2]
    elif kind == "cut_paste":
        src = find_in(doc, op[1], op[2])
        src.Cut()
        pos = doc.Paragraphs(op[3]).Range.End - 1
        doc.Range(pos, pos).Paste()
    elif kind == "update_fields":
        doc.Fields.Update()
    elif kind == "comment_add":
        doc.Comments.Add(find_in(doc, op[1], op[2]), op[3])
    elif kind == "comment_delete":
        comment_by_text(doc, op[1]).Delete()
    elif kind == "reply_add":
        c = comment_by_text(doc, op[1])
        c.Replies.Add(c.Scope, op[2])
    elif kind == "hdr_text":
        rng = doc.Sections(op[1]).Headers(op[2]).Range
        rng.MoveEnd(1, -1)
        rng.Text = op[3]
    elif kind == "hdr_unlink":
        doc.Sections(op[1]).Headers(op[2]).LinkToPrevious = False
    else:
        raise ValueError(kind)


def com_state(doc):
    state = {"track": bool(doc.TrackRevisions), "revisions": [], "comments": doc.Comments.Count, "sections": []}
    for rv in doc.Revisions:
        state["revisions"].append([rv.Type, rv.Range.Text])
    for s in range(1, doc.Sections.Count + 1):
        row = {}
        for kind in (1, 2, 3):
            hf = doc.Sections(s).Headers(kind)
            try:
                row[str(kind)] = {"exists": bool(hf.Exists), "link": bool(hf.LinkToPrevious)}
            except Exception as e:  # COM error text is recorded as the reading
                row[str(kind)] = {"error": str(e)[:120]}
        state["sections"].append(row)
    return state


# ---------------------------------------------------------------- cases

def cases():
    out = []

    def add(case_id, family, base, track, ops, expect_revisions=None, expect_comments=None):
        out.append({"id": case_id, "family": family, "base": base, "track": track, "ops": ops,
                    "expect_revisions": expect_revisions, "expect_comments": expect_comments})

    rev_checks = {"expect_revisions": 2, "expect_comments": 2}
    add("rev/none/unedited", "rev", "rev", False, [], **rev_checks)
    add("rev/track/replace_across_runs", "rev", "rev", True, [("replace", 1, "charlie delta", "XY")], **rev_checks)
    add("rev/notrack/replace_across_runs", "rev", "rev", False, [("replace", 1, "charlie delta", "XY")], **rev_checks)
    add("rev/track/replace_one_run", "rev", "rev", True, [("replace", 1, "bravo", "XY")], **rev_checks)
    add("rev/track/delete_across_runs", "rev", "rev", True, [("replace", 1, "charlie delta", "")], **rev_checks)
    add("rev/track/insert_at_point", "rev", "rev", True, [("insert_at", 2, "foxtrot ", "XY")], **rev_checks)
    add("rev/notrack/insert_at_point", "rev", "rev", False, [("insert_at", 2, "foxtrot ", "XY")], **rev_checks)
    add("rev/track/replace_inside_other_ins", "rev", "rev", True, [("replace", 2, "one", "XY")], **rev_checks)
    add("rev/notrack/replace_inside_other_ins", "rev", "rev", False, [("replace", 2, "one", "XY")], **rev_checks)
    add("rev/track/delete_inside_other_ins", "rev", "rev", True, [("replace", 2, "one", "")], **rev_checks)
    add("rev/notrack/delete_other_ins_whole", "rev", "rev", False, [("replace", 2, "INSERTED one", "")], **rev_checks)
    add("rev_me/track/replace_inside_own_ins", "rev", "rev_me", True, [("replace", 2, "one", "XY")], **rev_checks)
    add("rev_me/track/delete_own_ins_whole", "rev", "rev_me", True, [("replace", 2, "INSERTED one", "")], **rev_checks)
    add("rev/track/insert_para_after_P004", "rev", "rev", True, [("insert_para_after", 4, "P007 inserted")], **rev_checks)
    add("rev/track/remove_para_P006", "rev", "rev", True, [("remove_para", 6)], **rev_checks)
    add("rev/track/set_text_P001", "rev", "rev", True, [("set_text", 1, "P001 replaced")], **rev_checks)
    add("rev/track/set_text_P003", "rev", "rev", True, [("set_text", 3, "P003 replaced")], **rev_checks)
    add("rev/track/format_bold", "rev", "rev", True, [("bold", 1, "alpha")], **rev_checks)
    add("rev/notrack/format_bold", "rev", "rev", False, [("bold", 1, "alpha")], **rev_checks)
    add("rev/track/format_para_center", "rev", "rev", True, [("align", 7, 1)], **rev_checks)
    add("rev/track/move_text", "rev", "rev", True, [("cut_paste", 7, "uniform ", 6)], **rev_checks)
    add("rev/track/update_fields_seq", "rev", "rev", True, [("update_fields",)], **rev_checks)
    add("rev/notrack/update_fields_seq", "rev", "rev", False, [("update_fields",)], **rev_checks)

    for track in (True, False):
        tag = "track" if track else "notrack"
        for name, needle, text in (("start", "india", "XY"), ("middle", "juliet", "XY"), ("end", "kilo", "XY"),
                                   ("whole", "india juliet kilo", "XY"), ("before", "hotel", "XY"), ("after", "lima", "XY")):
            add("cmt/%s/%s" % (tag, name), "cmt", "rev", track, [("replace", 3, needle, text)], **rev_checks)
    add("cmt/notrack/add_comment", "cmt", "rev", False, [("comment_add", 6, "romeo", "new note")], **rev_checks)
    add("cmt/notrack/delete_comment", "cmt", "rev", False, [("comment_delete", "C2 note")], **rev_checks)
    add("cmt/notrack/reply_add", "cmt", "rev", False, [("reply_add", "C2 note", "reply note")], **rev_checks)
    add("cmt/notrack/reply_then_delete_parent", "cmt", "rev", False,
        [("reply_add", "C2 note", "reply note"), ("comment_delete", "C2 note")], **rev_checks)

    headers = [
        ("hdr/edit/sec2_default_linked", (False, "linked", False, "linked"), False, [("hdr_text", 2, 1, "NEWLINK 2")]),
        ("hdr/edit/sec2_default_own", (False, "own", False, "linked"), False, [("hdr_text", 2, 1, "HDRBNEW 2")]),
        ("hdr/edit/sec2_first_inherited", (False, "own", True, "linked"), False, [("hdr_text", 2, 2, "NEWFIRST 2")]),
        ("hdr/edit/sec1_first_own", (False, "own", True, "linked"), False, [("hdr_text", 1, 2, "NEWFIRST 1")]),
        ("hdr/edit/sec1_even", (True, "linked", False, "linked"), False, [("hdr_text", 1, 3, "NEWEVEN 1")]),
        ("hdr/edit/sec2_even_inherited", (True, "linked", False, "linked"), False, [("hdr_text", 2, 3, "NEWEVEN 2")]),
        ("hdr/track/sec2_default_own", (False, "own", False, "linked"), True, [("hdr_text", 2, 1, "HDRBTRK 2")]),
        ("hdr/none/sec2_default_linked", (False, "linked", False, "linked"), False, []),
        ("hdr/unlink/sec2_default", (False, "linked", False, "linked"), False, [("hdr_unlink", 2, 1)]),
        ("hdr/unlink_then_edit/sec2_default", (False, "linked", False, "linked"), False,
         [("hdr_unlink", 2, 1), ("hdr_text", 2, 1, "UNLINKED 2")]),
    ]
    for case_id, axes, track, ops in headers:
        add(case_id, "hdr", axes, track, ops, expect_revisions=None, expect_comments=None)
    return out


def build_base(name, word):
    if name == "rev":
        return rev_parts("Rev")
    if name == "rev_me":
        return rev_parts(word.UserName)
    return wa2.header_base(*name)


BLOBS = {}


def base_name(base):
    return base if isinstance(base, str) else "hdr/" + "/".join(str(x) for x in base)


def run_case(word, case, scratch):
    parts = build_base(case["base"], word)
    path = os.path.join(scratch, case["id"].replace("/", "_") + ".docx")
    out_path = path[:-5] + ".out.docx"
    wa.write_docx(parts, path)
    name = base_name(case["base"])
    if name not in BLOBS:
        with open(path, "rb") as f:
            raw = f.read()
        # The base that names the local Word user (rev_me) is not stored: its bytes carry the user name. Only its hash is.
        BLOBS[name] = {"sha256": hashlib.sha256(raw).hexdigest(),
                       "zip_base64": None if case["base"] == "rev_me" else base64.b64encode(raw).decode("ascii")}
    doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=False, AddToRecentFiles=False,
                              Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
    try:
        if case["expect_revisions"] is not None:
            wa.require(doc.Revisions.Count == case["expect_revisions"], "base revisions %d" % doc.Revisions.Count)
        if case["expect_comments"] is not None:
            wa.require(doc.Comments.Count == case["expect_comments"], "base comments %d" % doc.Comments.Count)
        base_state = com_state(doc)
        doc.TrackRevisions = case["track"]
        for op in case["ops"]:
            do_op(doc, op)
        after = com_state(doc)
        doc.SaveAs2(out_path, 16)
    finally:
        try:
            doc.Close(False)
        except Exception:
            pass
    record = {"com_base": base_state, "com_after": after, "package": package_summary(out_path, word.UserName, compact=case["family"] == "hdr")}
    return record


def measure_all(out_path, only):
    word = wa.start_word()
    scratch = tempfile.mkdtemp(prefix="edit_model_")
    lines = []
    try:
        for case in cases():
            if only and case["id"] not in only:
                continue
            try:
                record = run_case(word, case, scratch)
                result = {"id": case["id"], "family": case["family"], "base": case["base"], "track": case["track"],
                          "ops": case["ops"], "word": record}
            except Exception as e:
                result = {"id": case["id"], "family": case["family"], "base": case["base"], "track": case["track"],
                          "ops": case["ops"], "error": "%s: %s" % (type(e).__name__, str(e)[:300])}
            lines.append(result)
            print(result["id"], "ERROR " + result["error"] if "error" in result else "ok")
            if only:
                print(json.dumps(result, ensure_ascii=False))
    finally:
        wa.stop_word(word)
    if only:
        return
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        for name, blob in sorted(BLOBS.items()):
            f.write(json.dumps({"blob": name, **blob}, ensure_ascii=False) + "\n")
        for line in lines:
            f.write(json.dumps(line, ensure_ascii=False) + "\n")
    print("%d cases -> %s" % (len(lines), out_path))


def main():
    args = sys.argv[1:]
    out = args[0] if args else os.path.join(HERE, "..", "..", "docs", "office", "word-edit-model.jsonl")
    only = set(args[2:]) if len(args) > 2 and args[1] == "--only" else None
    measure_all(out, only)


if __name__ == "__main__":
    main()
