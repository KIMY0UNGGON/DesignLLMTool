# -*- coding: utf-8 -*-
"""The product's replies, 완료 and removals of comments, opened in Word 16 (bug record 493).

    python -I tests/word-oracle/comment_thread_product.py jobs DIR
    DESIGNLLM_COMMENT_THREADS=DIR cargo test -p designllm-docx --lib answer_the_word_cases -- --ignored
    python -I tests/word-oracle/comment_thread_product.py check DIR

`jobs` lets Word write the inputs (a comment, a comment with a reply; Word takes comments in the body only) and writes jobs.json: the steps of
each case and the thread they must leave by the measured rules (docs/office/word-review-model.md 2.5, 2.6 and 7). The ignored test
runs the steps with the product and saves the files. `check` lets Word open them without repair and compares its comments (text,
answered comment, 완료, commented text) and the document's text with what must be left.
Word runs in its own hidden DispatchEx instance; it is never attached to.
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from review_edit_cases import Session, open_doc  # noqa: E402

TEXT = "하나 둘째 셋"
FIRST, REPLY = ["첫 메모", None, False], ["답글", "첫 메모", False]
SECOND = ["둘째 답글", "첫 메모", False]
R1, R2 = ["reply", "첫 메모", "답글"], ["reply", "답글", "둘째 답글"]


def done(comment):
    return comment[:2] + [True]


# name: (input, steps, the comments that are left). Without an input the product makes the first comment itself.
CASES = {
    "own_reply": (None, [R1], [FIRST, REPLY]),
    "own_reply_to_reply": (None, [R1, R2], [FIRST, REPLY, SECOND]),
    "own_lines": (None, [["reply", "첫 메모", "답글\n둘째 줄"]], [FIRST, ["답글\n둘째 줄", "첫 메모", False]]),
    "own_done": (None, [["done", "첫 메모"]], [done(FIRST)]),
    "own_done_reply": (None, [R1, ["done", "답글"]], [FIRST, done(REPLY)]),
    "own_done_open": (None, [R1, ["done", "첫 메모"], ["open", "첫 메모"]], [FIRST, REPLY]),
    "own_remove_first": (None, [R1, R2, ["remove", "첫 메모"]], []),
    "own_remove_reply": (None, [R1, R2, ["remove", "답글"]], [FIRST, SECOND]),
    "word_reply": ("one.docx", [R1], [FIRST, REPLY]),
    "word_done": ("one.docx", [["done", "첫 메모"]], [done(FIRST)]),
    "word_done_reply": ("one.docx", [R1, ["done", "답글"]], [FIRST, done(REPLY)]),
    "thread_reply": ("thread.docx", [R2], [FIRST, REPLY, SECOND]),
    "thread_done": ("thread.docx", [["done", "첫 메모"]], [done(FIRST), REPLY]),
    "thread_remove_first": ("thread.docx", [["remove", "첫 메모"]], []),
    "thread_remove_reply": ("thread.docx", [["remove", "답글"]], [FIRST]),
    "thread_other": ("thread.docx", [["comment", "다른 메모"], ["remove", "첫 메모"]], [["다른 메모", None, False]]),
}


def make(word, folder, name):
    doc = word.Documents.Add(Visible=False)
    try:
        doc.Range().Text = TEXT
        comment = doc.Comments.Add(doc.Range(3, 5), "첫 메모")
        if name == "thread":
            comment.Replies.Add(comment.Scope, "답글")
        doc.SaveAs2(FileName=os.path.join(folder, "in", name + ".docx"), FileFormat=16)
    finally:
        doc.Close(0)


def read(word, path):
    doc = open_doc(word, path)
    try:
        out = []
        for k in range(1, doc.Comments.Count + 1):
            c = doc.Comments.Item(k)
            parent = c.Ancestor
            text = str(c.Range.Text).replace("\r", "\n")
            out.append([text, None if parent is None else str(parent.Range.Text), bool(c.Done), str(c.Scope.Text)])
        return {"comments": out, "text": str(doc.Range().Text), "replies": sum(doc.Comments.Item(k).Replies.Count for k in range(1, len(out) + 1))}
    finally:
        doc.Close(0)


def jobs(folder):
    for sub in ("in", "out"):
        os.makedirs(os.path.join(folder, sub), exist_ok=True)
    session = Session()
    try:
        for name in ("one", "thread"):
            failed = session.call(make, folder, name)
            if failed:
                raise SystemExit(failed)
    finally:
        session.close()
    with open(os.path.join(folder, "jobs.json"), "w", encoding="utf-8") as f:
        json.dump({name: {"input": source, "steps": steps} for name, (source, steps, _) in CASES.items()}, f, ensure_ascii=False)


def check(folder):
    with open(os.path.join(folder, "results.json"), encoding="utf-8") as f:
        product = json.load(f)
    session = Session()
    bad = 0
    try:
        for name, (source, _, left) in CASES.items():
            word = session.call(read, os.path.join(folder, "out", name + ".docx"))
            faults = []
            if word.get("kind") == "error":
                faults.append(word["error"])
            else:
                if [c[:3] for c in word["comments"]] != left:
                    faults.append("Word %s" % word["comments"])
                if any(c[3] != ("하나" if c[0] == "다른 메모" else "둘째") for c in word["comments"]):
                    faults.append("scope %s" % word["comments"])
                if word["replies"] != sum(1 for c in left if c[1]):
                    faults.append("replies %d" % word["replies"])
                if word["text"].replace("\x02", "").rstrip("\r") != TEXT:
                    faults.append("text %r" % word["text"])
            if sorted(product[name], key=str) != sorted(left, key=str):
                faults.append("product %s" % product[name])
            bad += bool(faults)
            print(name, "same" if not faults else faults)
    finally:
        session.close()
    print("%d of %d as Word's rules" % (len(CASES) - bad, len(CASES)))


if __name__ == "__main__":
    {"jobs": jobs, "check": check}[sys.argv[1]](os.path.abspath(sys.argv[2]))
