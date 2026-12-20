# -*- coding: utf-8 -*-
"""Word half of the real-world DOCX round trip (crates/formats/docx/src/corpus_roundtrip.rs, docs/office/word-corpus-roundtrip.md).

    python -I tests/word-oracle/corpus_roundtrip.py run CORPUS_DIR WORK_DIR [--only SUB1,SUB2]  # everything, then a ranked summary
    python -I tests/word-oracle/corpus_roundtrip.py word DIR OUT.jsonl [--only SUB1,SUB2] [--pdf PDF_DIR]   # Word's reading of every .docx in DIR
    python -I tests/word-oracle/corpus_roundtrip.py report CORPUS.jsonl OUTPUTS.jsonl PRODUCT_DIR REPORT.md CORPUS_DIR [--only SUB1,SUB2]

`word` opens each file in its own invisible Word (DispatchEx, alerts off, OpenAndRepair=False) and records whether it
opened, the main story text, the text of the other stories (headers, footers, notes, comments, text frames), the page
count (ComputeStatistics) and object counts. A file Word does not answer within the limit is recorded as `hang` and Word
is restarted. Results are appended per file, so a rerun skips files already measured (same name and SHA-256). With `--pdf`
Word also exports each file as `PDF_DIR/<stem>.pdf`, for the line comparison (`created_breaks.py corpus`).

`report` joins Word's reading of the sources (CORPUS.jsonl), the product's records (`<stem>.json` from the Rust half),
and Word's reading of the product's outputs (OUTPUTS.jsonl), and classifies each file:
  crash (product panic or time out) > open_error (product refuses) > word_reject (Word cannot open the product's save)
  > lost (text or objects Word reads in the source are missing from the product, or from Word's reading of its save)
  > edit_refused (the product refuses a simple edit) > pages (page count differs from Word's) > ok.
A source that neither Word nor the product opens is `source_unreadable`.
Untrusted inputs: run Python with -I; nothing from the files is executed.
"""
import collections
import hashlib
import json
import os
import subprocess
import sys
import threading
import time
import unicodedata

LIMIT = 90  # seconds Word may take for one file
RPC_REJECTED = (-2147418111, -2147417846)  # RPC_E_CALL_REJECTED, RPC_E_SERVERCALL_RETRYLATER


def norm(text):
    """Text without white space, control, format and private-use characters, object placeholders and field marks."""
    text = unicodedata.normalize("NFKC", text)  # Word reports OMML letters as mathematical italic (U+1D434...)
    text = text.replace("\u2212", "-")  # and an OMML hyphen as the minus sign
    return "".join(c for c in text if not (c.isspace() or unicodedata.category(c) in ("Cc", "Cf", "Co", "Zs", "Zl", "Zp") or c == "\ufffc"))


def matches(name, only):
    """`only` is a comma-separated list of substrings; none means every file."""
    return not only or any(o in name for o in only.split(","))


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


def retry(f, tries=20):
    for i in range(tries):
        try:
            return f()
        except Exception as e:  # pywintypes.com_error
            if getattr(e, "hresult", None) in RPC_REJECTED and i < tries - 1:
                time.sleep(0.5)
                continue
            raise


def story_texts(doc):
    """Text of every story but the main one, by story type, following linked stories (headers of later sections)."""
    out = collections.defaultdict(str)
    for story in doc.StoryRanges:
        kind = story.StoryType
        if kind == 1:
            continue
        r = story
        while r is not None:
            out[str(kind)] += r.Text
            try:
                r = r.NextStoryRange
            except Exception:
                r = None
    return {k: norm(v) for k, v in out.items()}


def read(doc):
    content = doc.Content
    content.TextRetrievalMode.IncludeFieldCodes = False
    content.TextRetrievalMode.IncludeHiddenText = False
    rec = {"text": norm(content.Text), "stories": story_texts(doc)}
    # DATE and TIME fields (wdFieldDate 31, wdFieldTime 32) show the clock when Word opens the file, not their stored result.
    rec["clock"] = norm("".join(f.Result.Text for f in doc.Fields if f.Type in (31, 32)))
    rec["pages"] = doc.ComputeStatistics(2)  # wdStatisticPages
    rec["counts"] = {
        "paragraphs": doc.Paragraphs.Count, "tables": doc.Tables.Count, "inline_shapes": doc.InlineShapes.Count,
        "shapes": doc.Shapes.Count, "comments": doc.Comments.Count, "revisions": doc.Revisions.Count,
        "footnotes": doc.Footnotes.Count, "endnotes": doc.Endnotes.Count, "sections": doc.Sections.Count,
        "fields": doc.Fields.Count, "hyperlinks": doc.Hyperlinks.Count, "bookmarks": doc.Bookmarks.Count,
    }
    return rec


def measure(word, path, pdf=None):
    """Word's reading of one file, under a watchdog that kills Word when it does not answer."""
    timer = threading.Timer(LIMIT, word.kill)
    timer.start()
    doc = None
    try:
        doc = retry(lambda: word.app.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                                    Visible=False, OpenAndRepair=False, NoEncodingDialog=True))
        rec = {"opened": True}
        rec.update(retry(lambda: read(doc)))
        if pdf:
            retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
        return rec
    except Exception as e:
        return {"opened": False, "error": str(e)[:400], "hang": not timer.is_alive()}
    finally:
        timer.cancel()
        if doc is not None:
            try:
                doc.Close(False)
            except Exception:
                pass


def word_main(directory, out_path, only=None, pdf_dir=None):
    done = {}
    if os.path.exists(out_path):
        with open(out_path, encoding="utf-8") as f:
            for line in f:
                r = json.loads(line)
                done[(r["file"], r["sha256"])] = r
    names = sorted(n for n in os.listdir(directory) if n.lower().endswith(".docx") and matches(n, only))
    if pdf_dir:
        os.makedirs(pdf_dir, exist_ok=True)
    word = Word()
    try:
        with open(out_path, "a", encoding="utf-8", newline="\n") as f:
            for name in names:
                path = os.path.abspath(os.path.join(directory, name))
                sha = hashlib.sha256(open(path, "rb").read()).hexdigest()
                if (name, sha) in done:
                    continue
                t = time.time()
                rec = measure(word, path, os.path.join(os.path.abspath(pdf_dir), name[:-5] + ".pdf") if pdf_dir else None)
                # A new Word for every file: one Word process keeps the face it first chose for a font that is not installed
                # and draws that font so in every later file (word-font-model.md §4.7, altname_cases.py).
                word.quit()
                word = Word()
                rec.update(file=name, sha256=sha, seconds=round(time.time() - t, 1))
                print(f"{name}: opened={rec['opened']} pages={rec.get('pages')} {rec.get('error', '')[:120]}", flush=True)
                f.write(json.dumps(rec, ensure_ascii=False) + "\n")
                f.flush()
    finally:
        word.quit()


# ---------------------------------------------------------------- report

def load_jsonl(path):
    out = {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            r = json.loads(line)
            if "text" in r:  # normalised again: older lines were written before a normalisation rule was added
                r["text"] = norm(r["text"])
                r["stories"] = {k: norm(v) for k, v in r["stories"].items()}
            out[r["file"]] = r  # the last measurement of a name wins
    return out


def missing(expected, actual):
    """Characters (with multiplicity) of `expected` absent from `actual`, as a short sample and a count."""
    d = collections.Counter(expected) - collections.Counter(actual)
    n = sum(d.values())
    return n, "".join(c * min(k, 3) for c, k in d.most_common(12))


COUNT_KEYS = ("tables", "inline_shapes", "shapes", "comments", "revisions", "footnotes", "endnotes", "sections", "hyperlinks")


def objects(rec):
    """Word's Range.Text shows a drawing object as "/": that many slashes are not text."""
    return rec["counts"]["inline_shapes"] + rec["counts"]["shapes"]


def symbols(path):
    """Word's Range.Text shows a symbol character (`w:sym`) as "(": the number of them in the main part."""
    import zipfile
    try:
        with zipfile.ZipFile(path) as z:
            return z.read("word/document.xml").count(b"<w:sym ")
    except Exception:
        return 0


def body_lost(word_text, product_text, slashes, symbols=0, clock=""):
    """Characters of Word's main text the product does not hold (bugs/docx-corpus-caps-symbol-count.md): Word's Range.Text
    gives text formatted w:caps or w:smallCaps in capitals (letters are compared without case), a w:sym as "(", a drawing
    object as "/", and the clock in DATE and TIME fields (`clock`, Word's reading), which the product shows as stored."""
    d = collections.Counter(word_text.casefold()) - collections.Counter(clock.casefold()) - collections.Counter(product_text.casefold())
    d["/"] = max(0, d["/"] - slashes)
    d["("] = max(0, d["("] - symbols)
    d = +d
    return sum(d.values()), "".join(c * min(k, 3) for c, k in d.most_common(12))


def compare_save(src, out, save, tracked=False):
    """Problems in Word's reading of one product output against Word's reading of the source and the edit made.
    A field result in a header or footer (digits only, e.g. NUMPAGES) may be updated by the product; an edit in a
    document that tracks changes adds revisions, as Word's own edit does."""
    if not out.get("opened"):
        return "word_reject", ("Word hang" if out.get("hang") else "Word refused: ") + out.get("error", "")[:160]
    expected = collections.Counter(src["text"]) - collections.Counter(norm(save.get("removed", ""))) + collections.Counter(norm(save.get("added", "")))
    got = collections.Counter(out["text"])
    lost = sum((expected - got).values())
    extra = sum((got - expected).values())
    problems = []
    if lost:
        problems.append(f"main text lost {lost} ({''.join((expected - got).elements())[:20]})")
    if extra:
        problems.append(f"main text extra {extra} ({''.join((got - expected).elements())[:20]})")
    for kind in sorted(set(src["stories"]) | set(out["stories"])):
        n, sample = missing(src["stories"].get(kind, ""), out["stories"].get(kind, ""))
        if n and not sample.isdigit():
            problems.append(f"story {kind} lost {n} ({sample})")
    for key in COUNT_KEYS:
        a, b = src["counts"][key], out["counts"][key]
        if a != b and not (key == "revisions" and tracked and save.get("added") and b > a):
            problems.append(f"{key} {a}->{b}")
    if problems:
        return "lost", "; ".join(problems)
    return "ok", ""


def tracks_changes(path):
    import zipfile
    try:
        with zipfile.ZipFile(path) as z:
            return b"<w:trackRevisions" in z.read("word/settings.xml")
    except Exception:
        return False


def classify(name, src, product, outs, tracked=False, symbols_in=0):
    """(class, open, text, pages, save, reopen) for one source file."""
    if product is None:
        return ("missing", "-", "-", "-", "-", "-")
    o = product["open"]
    if o in ("panic", "timeout"):
        return ("crash", f"{o}: {product.get('error', '')[:120]}", "-", "-", "-", "-")
    if o != "ok" and not src.get("opened"):
        return ("source_unreadable", "Word and the product both refuse the source", "-", "-", "-", "-")
    if o != "ok":
        return ("open_error", product.get("error", "")[:140], "-", "-", "-", "-")
    if not src.get("opened"):
        return ("source_unreadable", "Word cannot open the source", "-", "-", "-", "-")
    classes = []
    n, sample = body_lost(src["text"], norm(product["text"]), objects(src), symbols_in, src.get("clock", ""))
    text = "same" if n == 0 else f"lost {n} ({sample})"
    if n:
        classes.append("lost")
    if "layout_error" in product:
        pages = "layout: " + product["layout_error"][:80]
        classes.append("crash" if product["layout_error"].startswith("panic") else "open_error")
    else:
        pages = f"{product['pages']} / Word {src['pages']}"
        if product["pages"] != src["pages"]:
            classes.append("pages")
    save_cells, reopen_cells = [], []
    for kind, save in product["saves"].items():
        status = save.get("status")
        if status in ("no_target",):
            continue
        if status == "refused":
            save_cells.append(f"{kind}: refused ({save.get('refusals', [''])[0][:80]})")
            classes.append("edit_refused")
            continue
        if status != "saved":
            save_cells.append(f"{kind}: {status} {save.get('error', '')[:80]}")
            classes.append("crash" if "panic" in save.get("error", "") else "save_error")
            continue
        out = outs.get(save["file"])
        if out is None:
            reopen_cells.append(f"{kind}: not measured")
            continue
        cls, why = compare_save(src, out, save, tracked)
        if cls != "ok":
            classes.append(cls)
            reopen_cells.append(f"{kind}: {why}")
        elif kind == "none" and out["pages"] != src["pages"]:
            classes.append("pages")
            reopen_cells.append(f"none: Word pages {src['pages']}->{out['pages']}")
    rank = ["crash", "open_error", "save_error", "word_reject", "lost", "edit_refused", "pages"]
    cls = next((c for c in rank if c in classes), "ok")
    return (cls, "ok", text, pages, "; ".join(save_cells) or "ok", "; ".join(reopen_cells) or "ok")


def report(corpus_path, outputs_path, product_dir, md_path=None, only=None, corpus_dir=None):
    corpus, outs = load_jsonl(corpus_path), load_jsonl(outputs_path)
    rows = []
    for name in sorted(n for n in corpus if matches(n, only)):
        stem = name[:-5]
        p = os.path.join(product_dir, stem + ".json")
        product = json.load(open(p, encoding="utf-8")) if os.path.exists(p) else None
        tracked = bool(corpus_dir) and tracks_changes(os.path.join(corpus_dir, name))
        sym = symbols(os.path.join(corpus_dir, name)) if corpus_dir else 0
        rows.append((name,) + classify(name, corpus[name], product, outs, tracked, sym))
    counts = collections.Counter(r[1] for r in rows)
    lines = ["| 분류 | 파일 수 |", "| --- | ---: |"] + [f"| {k} | {v} |" for k, v in counts.most_common()]
    lines += ["", "| 파일 | 분류 | 열기 | 본문 글자 | 쪽 (제품 / Word) | 저장 | Word 다시 열기 |", "| --- | --- | --- | --- | --- | --- | --- |"]
    esc = lambda s: str(s).replace("|", "\\|").replace("\n", " ")
    lines += ["| " + " | ".join(esc(c) for c in r) + " |" for r in rows]
    text = "\n".join(lines) + "\n"
    if md_path:
        with open(md_path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
    # Ranked summary: counts, then only the failing files, worst class first.
    rank = {c: i for i, c in enumerate(["crash", "open_error", "save_error", "word_reject", "lost", "edit_refused", "pages", "source_unreadable", "missing", "ok"])}
    print("classes:", dict(counts.most_common()))
    for r in sorted(rows, key=lambda r: (rank.get(r[1], 99), r[0])):
        if r[1] == "ok":
            continue
        detail = [x for x in (r[2] if r[2] != "ok" else "", "text " + r[3] if r[3] not in ("same", "-") else "", "pages " + r[4] if r[1] == "pages" or "/" not in r[4] else "",
                              "save " + r[5] if r[5] not in ("ok", "-") else "", "reopen " + r[6] if r[6] not in ("ok", "-") else "") if x]
        print(f"{r[1]:12} {r[0]}: " + " | ".join(detail)[:400])


def run(corpus_dir, work, only=None):
    """Everything unattended: the product half (cargo), Word on the sources and on the outputs, then the report."""
    repo = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    out_dir = os.path.join(work, "out")
    env = dict(os.environ, DLT_CORPUS_IN=os.path.abspath(corpus_dir), DLT_CORPUS_OUT=os.path.abspath(out_dir))
    env.setdefault("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER", "rust-lld")
    env.setdefault("CARGO_INCREMENTAL", "0")
    if only:
        env["DLT_CORPUS_ONLY"] = only
    cargo = os.path.join(os.environ.get("USERPROFILE", ""), ".cargo", "bin", "cargo.exe")
    p = subprocess.run([cargo, "+1.93.1", "test", "--locked", "-q", "-p", "designllm-docx", "--lib", "corpus_roundtrip::corpus_roundtrip", "--",
                        "--ignored", "--exact"], cwd=repo, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if p.returncode != 0:
        print(p.stdout[-3000:], p.stderr[-3000:])
        raise SystemExit("product half failed")
    # Two Word instances: the sources in a child process, the outputs here.
    child = subprocess.Popen([sys.executable, "-I", os.path.abspath(__file__), "word", corpus_dir, os.path.join(work, "corpus_word.jsonl")]
                             + (["--only", only] if only else []), stdout=subprocess.DEVNULL)
    word_main(out_dir, os.path.join(work, "outputs_word.jsonl"), only)
    child.wait()
    report(os.path.join(work, "corpus_word.jsonl"), os.path.join(work, "outputs_word.jsonl"), out_dir, os.path.join(work, "report.md"), only, corpus_dir)


def main():
    a = sys.argv[1:]
    only = a[a.index("--only") + 1] if "--only" in a else None
    pdf_dir = a[a.index("--pdf") + 1] if "--pdf" in a else None
    if a[0] == "run":
        run(a[1], a[2], only)
    elif a[0] == "word":
        word_main(a[1], a[2], only, pdf_dir)
    elif a[0] == "report":
        report(a[1], a[2], a[3], a[4] if len(a) > 4 and a[4] != "--only" else None, only, a[5] if len(a) > 5 and a[5] != "--only" else None)


if __name__ == "__main__":
    main()
