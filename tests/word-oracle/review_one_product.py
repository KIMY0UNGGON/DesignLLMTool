# -*- coding: utf-8 -*-
"""The product's answer to every measured case of one tracked change, compared with Word 16 (bug record 493).

    python -I tests/word-oracle/review_one_product.py jobs DIR
    DESIGNLLM_REVIEW_ONE=DIR cargo test -p designllm-docx --lib resolve_the_measured_changes -- --ignored
    python -I tests/word-oracle/review_one_product.py open DIR [--only NAME,...]
    python -I tests/word-oracle/review_one_product.py check DIR

`jobs` writes the inputs of the measurements (docs/office/word-review-model.jsonl, word-review-fix.jsonl, word-review-one.jsonl)
and jobs.json: the change, by its place in Word's list, or the selection, and what Word left. The ignored test resolves each with
the product and saves the file. `open` lets Word open every file of the product without repair and notes the changes and the text
that are left and the body that Word saves (opened.jsonl). `check` compares these and the product's list of changes with Word's.
Word runs in its own hidden DispatchEx instance; it is never attached to.
"""
import json
import os
import re
import shutil
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from review_edit_cases import NS, build_cases, open_doc, revs, save_parts, write_docx  # noqa: E402
from review_fix_cases import STORY_CASE, story_revs  # noqa: E402
from review_one_cases import Lines, Steady, all_markup, cases  # noqa: E402

DOCS = os.path.join(HERE, "..", "..", "docs", "office")
W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
KINDS = {"insertion": 1, "deletion": 2, "format": 3, "paragraph_format": 10, "table_format": 11, "section_format": 12, "moved_from": 14, "moved_to": 15, "cell_insertion": 16, "cell_deletion": 17}
STORIES = {"footnote": 2, "endnote": 3, "text_box": 5, "header": 7}


def raw(name):
    with open(os.path.join(DOCS, name + ".jsonl"), encoding="utf-8") as f:
        return [json.loads(line) for line in f]


def places(body):
    """The product's place `(paragraph, offset)` of each of Word's character positions: deleted text has no width in the product."""
    out = []
    root = ET.fromstring("<w:body %s>%s</w:body>" % (NS, body))
    count = 0

    def walk(node):
        nonlocal count
        for c in node:
            if c.tag == W + "p":
                at = 0
                for t in c.iter():
                    if t.tag in (W + "t", W + "delText"):
                        for _ in t.text or "":
                            out.append((count, at))
                            at += t.tag == W + "t" and not deleted(c, t)
                out.append((count, at))
                count += 1
            elif c.tag == W + "tr":
                walk(c)
                out.append((count, 0))
            else:
                walk(c)

    def deleted(p, t):
        return any(t in list(d.iter()) for d in p.iter(W + "del"))

    walk(root)
    return out


def ranges(body, s, e):
    if '<w:ins ' in body and re.search(r"<w:ins [^>]*>(?:(?!</w:ins>).)*<w:del ", body):
        # An insertion that holds a deletion is one object in the product (T18): only the whole of it can be selected.
        return [[0, 2, 3]] if (s, e) == (2, 11) else None
    at = places(body)
    if s == e:
        return [[at[s][0], at[s][1], at[s][1]]]
    ends = {}
    for p, o in at:
        ends[p] = max(o, ends.get(p, 0))
    (p, a), (q, b) = at[s], at[e] if e < len(at) else (at[-1][0], ends[at[-1][0]])
    return [[i, a if i == p else 0, b if i == q else ends[i]] for i in range(p, q + 1)]


def write(folder, cid, body, parts, rels):
    """The measured input with an empty styles part."""
    parts = dict(parts, **{"word/styles.xml": "<w:styles %s/>" % NS})
    write_docx(os.path.join(folder, "in", cid + ".docx"), body, parts, rels + [("rIdS", "styles", "styles.xml", False)])


def jobs(folder):
    os.makedirs(os.path.join(folder, "in"), exist_ok=True)
    os.makedirs(os.path.join(folder, "out"), exist_ok=True)
    bodies = {}
    for c in build_cases() + [STORY_CASE]:
        if c["id"] == "T15":
            continue  # Word does not open this input: the runs of its move hold deleted text
        bodies[c["id"]] = c["body"]
        write(folder, c["id"], c["body"], c["parts"], c["rels"])
    for cid, _, body in cases():
        bodies[cid] = body
        write(folder, cid, body, {}, [])
    out, lists, seen = [], {}, set()

    def job(case, act, tag, post, text, after, **target):
        name = "%s_%s_%s" % (case, tag, act)
        if name not in seen:
            seen.add(name)
            out.append(dict(target, name=name, case=case, accept=act == "accept", post=post, text=text, after=after))

    for r in raw("word-review-one"):
        if r["kind"] == "case":
            lists[r["id"]] = r["revs"]
        elif r["kind"] == "item":
            job(r["case"], r["act"], "item%d" % r["k"], r["post"], r["text"], r["after"], k=r["k"])
        elif r["kind"] == "ribbon" and not r["act"].endswith("_next"):
            selected = ranges(bodies[r["case"]], *r["sel"])
            if selected:
                job(r["case"], r["act"], "sel%d-%d" % tuple(r["sel"]), r["post"], r["text"], r["after"], ranges=selected)
    for r in raw("word-review-model"):
        if r["kind"] == "case":
            lists[r["id"]] = r["revs"]
        elif r["kind"] == "track" and r["method"] == "item" and len(r["set"]) == 1 and r["set"][0] in r["pre"] and "caret" in r["op"]:
            job(r["case"], r["act"], "item%d" % r["pre"].index(r["set"][0]), r["post"], None, r["after"]["body"], k=r["pre"].index(r["set"][0]))
    for r in raw("word-review-fix"):
        if r["kind"] == "story_enum":
            lists[r["input"]] = r["revs"]
        elif r["kind"] == "story":
            job(r["input"], r["act"], "story%d" % r["story"][0], r["post"], None, r["after"], story=r["story"][0], k=r["k"])
    with open(os.path.join(folder, "jobs.json"), "w", encoding="utf-8") as f:
        json.dump({"jobs": out, "lists": lists}, f, ensure_ascii=False)
    print(len(out), "jobs,", len(lists), "cases")


def plain(text):
    """Texts of Word and of the product in one spelling: cell and row ends as tabs and breaks."""
    return (text or "").replace("\r\x07", "\n").replace("\t", "\n").replace("\r", "\n").replace("\x07", "\n").strip("\n")


def canon(body):
    """The body without what Word writes differently from save to save: ids, dates, its own bookmark and the cuts of runs."""
    body = re.sub(r'\s+w14:\w+="[^"]*"', "", re.sub(r"<w:(bookmarkStart|bookmarkEnd|proofErr)\b[^>]*/>", "", body))
    names = NS + "".join(' xmlns:%s="%s"' % (p, p) for p in sorted(set(re.findall(r"[<\s/](\w+):\w+", body))) if "xmlns:%s=" % p not in NS and p != "xml")
    root = ET.fromstring("<w:body %s>%s</w:body>" % (names, body))

    def attrs(node):
        return sorted((k.split("}")[-1], v) for k, v in node.attrib.items() if k.split("}")[-1] not in ("id", "date", "space"))

    def flat(node, around, out):
        tag = node.tag.split("}")[-1]
        if tag == "tblLook":
            return
        if tag == "r":
            rpr = node.find(W + "rPr")
            key = [around, props(rpr) if rpr is not None else []]
            for c in node:
                name = c.tag.split("}")[-1]
                if name == "rPr":
                    continue
                if name in ("t", "delText") and out and out[-1][:2] == ["text", key]:
                    out[-1][2] += c.text or ""
                elif name in ("t", "delText"):
                    out.append(["text", key, c.text or ""])
                else:
                    out.append([name, key, attrs(c), props(c), (c.text or "").strip()])
        elif tag in ("ins", "del", "moveFrom", "moveTo") and len(node):
            for c in node:
                flat(c, around + [[tag, attrs(node)]], out)
        else:
            inner = []
            for c in node:
                flat(c, [], inner)
            out.append([tag, attrs(node), inner, (node.text or "").strip()])

    def props(node):
        return [[c.tag.split("}")[-1], attrs(c), props(c)] for c in node]

    out = []
    for c in root:
        flat(c, [], out)
    return json.loads(json.dumps(out))


def apart(a, b):
    """The innermost parts of two bodies where they first differ."""
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        different = [(x, y) for x, y in zip(a, b) if x != y]
        if len(different) == 1:
            return apart(*different[0])
    return a, b


def opened(word, path, scratch, name, story):
    doc = open_doc(word, path)
    try:
        all_markup(doc)
        left = story_revs(doc) if story else revs(doc)
        return {"post": left, "text": str(doc.Content.Text), "after": save_parts(doc, scratch, name)}
    finally:
        doc.Close(0)


def load(folder):
    with open(os.path.join(folder, "jobs.json"), encoding="utf-8") as f:
        data = json.load(f)
    with open(os.path.join(folder, "results.json"), encoding="utf-8") as f:
        return data, json.load(f)


def open_all(folder, only):
    data, results = load(folder)
    scratch = tempfile.mkdtemp(prefix="wonep_")
    sess = Steady()
    lines = Lines(os.path.join(folder, "opened.jsonl"))
    try:
        for job in data["jobs"]:
            name = job["name"]
            if name not in results["errors"] and (not only or name in only):
                lines.append(dict(sess.call(opened, os.path.join(folder, "out", name + ".docx"), scratch, name, "story" in job), name=name))
    finally:
        sess.close()
        shutil.rmtree(scratch, ignore_errors=True)
    lines.file.close()
    print(len(lines), "files opened")


def check(folder):
    data, results = load(folder)
    listed = {}
    for case, word_list in data["lists"].items():
        mine = results["lists"].get(case)
        if mine is None:
            continue
        if case == "S01":
            want = sorted([s, k, a, plain(t)] for s, _, k, a, t in word_list)
            got = sorted([STORIES.get(c["story"], 0), KINDS.get(c["kind"], 0), c["author"], plain(c["text"])] for c in mine)
        else:
            want = [[k, a, plain(t)] for k, a, t in word_list]
            got = [[KINDS.get(c["kind"], 0), c["author"], plain(c["text"])] for c in mine if c["story"] == "body"]
        # What Word reads from a cell's or a section's change reaches over the neighbouring cells: only the kind is compared.
        want, got = ([r[:-1] + ["" if r[-3] in (12, 16, 17) else r[-1]] for r in rows] for rows in (want, got))
        if want != got:
            listed[case] = (want, got)
    print("lists: %d of %d as Word's" % (len(data["lists"]) - len(listed), len(data["lists"])))
    for case, (want, got) in listed.items():
        print("  %s\n    Word %s\n    ours %s" % (case, want, got))
    with open(os.path.join(folder, "opened.jsonl"), encoding="utf-8") as f:
        seen = {r["name"]: r for r in map(json.loads, f)}
    lines, counts = [], {"same": 0, "differs": 0, "refused": 0, "error": 0}

    def strip(rows):
        return [[*r[:-1], plain(r[-1])] for r in rows]

    for job in data["jobs"]:
        name, got = job["name"], seen.get(job["name"])
        if name in results["errors"]:
            counts["refused"] += 1
            lines.append("  %s: the product refuses: %s" % (name, results["errors"][name]))
        elif got is None:
            continue
        elif got.get("kind") == "error":
            counts["error"] += 1
            lines.append("  %s: Word: %s" % (name, got["error"]))
        else:
            wrong = []
            if strip(got["post"]) != strip(job["post"]):
                wrong.append("changes left: Word %s, ours %s" % (job["post"], got["post"]))
            if job["text"] is not None and got["text"] != job["text"]:
                wrong.append("text: Word %r, ours %r" % (job["text"], got["text"]))
            if isinstance(job["after"], dict):
                parts = [p for p in job["after"] if p == "body" or re.match(r"word/(header|footer|footnotes|endnotes)", p)]
                pairs = [(p, body_of(job["after"][p]), body_of(got["after"].get(p, ""))) for p in parts]
            else:
                pairs = [("body", job["after"], got["after"]["body"])]
            for part, want, mine in pairs:
                a, b = canon(want), canon(mine)
                if a != b:
                    wrong.append("%s: Word %s, ours %s" % ((part,) + tuple(json.dumps(x, ensure_ascii=False)[:300] for x in apart(a, b))))
            counts["differs" if wrong else "same"] += 1
            lines += ["  %s: %s" % (name, w) for w in wrong]
    print(counts)
    print("\n".join(lines))


def body_of(xml):
    m = re.match(r"\s*<w:(hdr|ftr|footnotes|endnotes)\b[^>]*>(.*)</w:\1>\s*$", xml, re.S)
    return m.group(2) if m else xml


if __name__ == "__main__":
    if sys.argv[1] == "jobs":
        jobs(sys.argv[2])
    elif sys.argv[1] == "open":
        open_all(sys.argv[2], set(sys.argv[sys.argv.index("--only") + 1].split(",")) if "--only" in sys.argv else None)
    else:
        check(sys.argv[2])
