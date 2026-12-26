# -*- coding: utf-8 -*-
"""Hangul half of the real-world HWP/HWPX round trip (crates/formats/hwp/src/corpus_roundtrip.rs,
crates/formats/hwpx/src/corpus_roundtrip.rs, docs/office/hangul-corpus-roundtrip.md).

    python -I tests/hangul-oracle/corpus_roundtrip.py run CORPUS_DIR WORK_DIR [--only SUB1,SUB2]
    python -I tests/hangul-oracle/corpus_roundtrip.py measure CORPUS_DIR PRODUCT_OUT_DIR OUT.jsonl [--only SUB1,SUB2]
    python -I tests/hangul-oracle/corpus_roundtrip.py report CORPUS_DIR PRODUCT_OUT_DIR MEASURED.jsonl [REPORT.md]

`run` does everything unattended: the product half (cargo, both crates), Hangul's reading of the sources and of each
product output, then the report. `measure` opens every file in its own hidden Hangul instance (DispatchEx, file path check
module registered, watchdog that kills the instance that does not answer within LIMIT seconds; a hang is recorded and
Hangul is restarted). For each source it reads the text (GetTextFile UNICODE), the page count (PageCount) and the
top-level control counts (HeadCtrl chain, CtrlID and UserDesc). Results are appended per file, so a rerun skips the
files already measured. Only one measurement drives Hangul at a time: the lock directory
`scratchpad/hangul.lock` is taken with an atomic mkdir.

Classes, worst first: crash, open_error, save_error, hangul_reject, lost, edit_refused, readonly, pages, ok, source_unreadable.
  crash: the product panics or does not answer within its limit (layout or save included).
  open_error: the product refuses to open or lay out a file that Hangul opens.
  save_error: the product fails to save (or its own verification blocks the save).
  hangul_reject: Hangul does not open a product save (or hangs on it).
  lost: Hangul's text or top-level objects of the source (after the edit) are missing from the product's output, or from
        the product's text of the source.
  edit_refused: the product refuses a simple edit (paragraph insert, word replace, table cell) in a file it may edit.
  readonly: the product opens the file read-only (an open diagnostic with `read_only`) and refuses the edit for that reason.
  pages: the product's page count (bundled fonts only) differs from Hangul's, or Hangul's page count of the unedited save
         differs from the source's.
  ok: none of the above.
  source_unreadable: Hangul does not open the source and the product does not open it either (or Hangul refuses it).
Untrusted inputs: run Python with -I; nothing from the files is executed.
"""
import collections
import hashlib
import json
import os
import subprocess
import sys
import threading
import tempfile
import time
import unicodedata

LIMIT = 90  # seconds Hangul may take for one open or read
# The lock every Hangul driver shares: set DLT_HANGUL_LOCK to the same directory in each session.
LOCK = os.environ.get("DLT_HANGUL_LOCK") or os.path.join(tempfile.gettempdir(), "dlt-hangul.lock")
CLASSES = ["crash", "open_error", "save_error", "hangul_reject", "lost", "edit_refused", "readonly", "pages", "ok", "source_unreadable"]
RANK = {c: i for i, c in enumerate(CLASSES)}
COUNT_KEYS = ("tables", "pictures", "shapes", "notes", "equations", "fields", "sections", "hyperlinks", "bookmarks")


# ---------------------------------------------------------------- text and counts

def norm(text):
    """Text without white space, control, format and private-use characters, object placeholders."""
    text = unicodedata.normalize("NFKC", text)
    return "".join(c for c in text if not (c.isspace() or unicodedata.category(c) in ("Cc", "Cf", "Co", "Zs", "Zl", "Zp") or c == "\ufffc"))


def matches(name, only):
    return not only or any(o in name for o in only.split(","))


def hwp_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq Hwp.exe", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(line.split('","')[1]) for line in out.strip().splitlines() if line.startswith('"Hwp')}


def registered_modules():
    import winreg
    try:
        key = winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Software\HNC\HwpAutomation\Modules")
    except OSError:
        return []
    names, i = [], 0
    while True:
        try:
            names.append(winreg.EnumValue(key, i)[0])
        except OSError:
            return names
        i += 1


def count_key(cid, desc):
    """The bucket of one top-level control. Pictures and text boxes are `gso` controls told apart by their UserDesc."""
    cid = cid.strip()
    if cid == "tbl":
        return "tables"
    if cid == "gso":
        return "pictures" if "그림" in desc or "Picture" in desc else "shapes"
    if cid in ("fn", "en"):
        return "notes"
    if cid == "eqed":
        return "equations"
    if cid == "secd":
        return "sections"
    if cid.startswith("%hlk") or cid == "%hlk":
        return "hyperlinks"
    if cid == "bokm":
        return "bookmarks"
    if cid.startswith("%"):
        return "fields"
    return None


class Hangul:
    """One hidden Hangul instance, for one file (or a few of its saves)."""

    def __init__(self):
        import pythoncom
        import win32com.client as wc
        pythoncom.CoInitialize()
        before = hwp_pids()
        self.hwp = wc.DispatchEx("HWPFrame.HwpObject")
        self.pids = hwp_pids() - before
        if len(self.pids) != 1:
            self.quit()
            raise RuntimeError(f"expected one new Hwp.exe, found {self.pids}")
        self.hwp.XHwpWindows.Item(0).Visible = False
        self.module = None
        for name in ["FilePathCheckerModule"] + [m for m in registered_modules() if m != "FilePathCheckerModule"]:
            if self.hwp.RegisterModule("FilePathCheckDLL", name):
                self.module = name
                break
        if self.module is None:
            self.quit()
            raise RuntimeError("no file path check module could be registered")
        self.deadline = None
        threading.Thread(target=self.watch, daemon=True).start()

    def watch(self):
        while True:
            time.sleep(1)
            if self.deadline and time.time() > self.deadline and self.pids:
                for pid in self.pids:
                    subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
                self.pids = set()

    def quit(self):
        try:
            self.hwp.Clear(1)
            self.hwp.Quit()
        except Exception:
            for pid in getattr(self, "pids", set()):
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        self.pids = set()

    def read(self):
        """Hangul's reading of the open document: text, page count, top-level counts."""
        text = self.hwp.GetTextFile("UNICODE", "") or ""
        pages = self.hwp.PageCount
        raw = collections.Counter()
        counts = collections.Counter()
        c = self.hwp.HeadCtrl
        while c is not None:
            cid = c.CtrlID
            try:
                desc = c.UserDesc or ""
            except Exception:
                desc = ""
            raw[cid.strip() + (":" + desc if cid.strip() == "gso" else "")] += 1
            k = count_key(cid, desc)
            if k:
                counts[k] += 1
            c = c.Next
        return {"text": norm(text), "pages": pages, "counts": {k: counts.get(k, 0) for k in COUNT_KEYS}, "raw_controls": dict(raw)}

    def open_read(self, path):
        """Open `path` in Hangul under the watchdog and read it. Returns a record; `hang` when Hangul does not answer."""
        fmt = "HWPX" if path.lower().endswith(".hwpx") else "HWP"
        self.deadline = time.time() + LIMIT
        try:
            self.hwp.Clear(1)
            if self.hwp.XHwpDocuments.Count != 1:
                raise RuntimeError(f"{self.hwp.XHwpDocuments.Count} documents are open")
            ok = self.hwp.Open(os.path.abspath(path), fmt, "forceopen:true")
            if not ok:
                return {"opened": False, "hang": False, "error": "Hangul Open returned false"}
            rec = {"opened": True, "hang": False}
            rec.update(self.read())
            return rec
        except Exception as e:
            return {"opened": False, "hang": self.deadline is not None and time.time() > self.deadline, "error": str(e)[:300]}
        finally:
            self.deadline = None


def acquire_lock(timeout=2400):
    """Atomic directory lock: one measurement drives Hangul at a time. A lock older than 40 minutes is taken over."""
    end = time.time() + timeout
    while True:
        try:
            os.mkdir(LOCK)
            with open(os.path.join(LOCK, "owner.txt"), "w", encoding="utf-8") as f:
                f.write(f"pid {os.getpid()} {time.ctime()}\n")
            return
        except FileExistsError:
            if time.time() - os.path.getmtime(LOCK) > 2400:
                print("taking over a stale lock older than 40 minutes", flush=True)
                release_lock()
                continue
            if time.time() > end:
                raise RuntimeError("Hangul lock held")
            time.sleep(20)


def release_lock():
    try:
        if os.path.exists(os.path.join(LOCK, "owner.txt")):
            os.remove(os.path.join(LOCK, "owner.txt"))
        os.rmdir(LOCK)
    except OSError:
        pass


# ---------------------------------------------------------------- corpus and measurement

def corpus(directory, only=None):
    """(key, path) for every .hwp/.hwpx under `directory`, recursively; the key is the relative path with `/` as `__`."""
    out = []
    for root, _, names in os.walk(directory):
        for n in names:
            if n.lower().endswith((".hwp", ".hwpx")):
                p = os.path.join(root, n)
                rel = os.path.relpath(p, directory).replace(os.sep, "/")
                key = rel.replace("/", "__")
                if matches(key, only):
                    out.append((key, p))
    return sorted(out)


def load_jsonl(path):
    out = {}
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            for line in f:
                r = json.loads(line)
                out[r["file"]] = r
    return out


def measure(corpus_dir, product_dir, out_path, only=None):
    """Hangul's reading of every source and of each product save, one Hangul instance per source file."""
    done = load_jsonl(out_path)
    todo = [(k, p) for k, p in corpus(corpus_dir, only) if k not in done]
    if not todo:
        return
    acquire_lock()
    h = None
    try:
        with open(out_path, "a", encoding="utf-8", newline="\n") as f:
            for key, path in todo:
                t = time.time()
                if h is None:
                    h = Hangul()
                src = h.open_read(path)
                rec = {"file": key, "source": src, "outputs": {}}
                pj = os.path.join(product_dir, key + ".json")
                product = json.load(open(pj, encoding="utf-8")) if os.path.exists(pj) else None
                if product:
                    for kind, save in product.get("saves", {}).items():
                        if save.get("status") == "saved":
                            op = os.path.join(product_dir, save["file"])
                            if not os.path.exists(op):
                                rec["outputs"][kind] = {"opened": False, "hang": False, "error": "product output missing"}
                                continue
                            rec["outputs"][kind] = h.open_read(op)
                            if rec["outputs"][kind].get("hang"):
                                h.quit()
                                h = Hangul()
                # An instance killed on the source is replaced for the next file.
                if h is not None and src.get("hang"):
                    h.quit()
                    h = None
                rec["seconds"] = round(time.time() - t, 1)
                print(f"{key}: source={src.get('opened')} pages={src.get('pages')} outputs={ {k: v.get('opened') for k, v in rec['outputs'].items()} }", flush=True)
                f.write(json.dumps(rec, ensure_ascii=False) + "\n")
                f.flush()
    finally:
        if h is not None:
            h.quit()
        release_lock()


# ---------------------------------------------------------------- report

def missing(expected, actual):
    d = collections.Counter(expected) - collections.Counter(actual)
    return sum(d.values()), "".join(c * min(k, 3) for c, k in d.most_common(12))


def edit_expected(src_text, save):
    """Hangul's text the edited output should hold: the source, minus what the edit removed, plus what it added."""
    return collections.Counter(src_text) - collections.Counter(norm(save.get("removed", ""))) + collections.Counter(norm(save.get("added", "")))


def classify(key, product, src, outs):
    """(class, detail) for one source file from the product's record, Hangul's readings of the source and of the saves."""
    if product is None:
        return "missing", "no product record"
    o = product.get("open")
    if o in ("panic", "timeout"):
        return "crash", f"product {o} on open: {product.get('error', '')[:120]}"
    readonly = any("read_only" in d.get("code", "") for d in product.get("diagnostics", []))
    if o != "ok":
        if not src.get("opened"):
            return "source_unreadable", "Hangul and the product both refuse the source"
        return "open_error", f"{product.get('error', '')[:140]}"
    if not src.get("opened"):
        return "source_unreadable", "Hangul cannot open the source" + (" (hang)" if src.get("hang") else "")
    found = []  # (class, text)
    if "layout_error" in product:
        found.append(("crash" if product["layout_error"].startswith("panic") else "open_error", "layout: " + product["layout_error"][:120]))
    src_text = src["text"]
    p_norm = norm(product.get("text", ""))
    # Hangul's text of the source also holds note bodies, text box and equation text, and the guide text of empty fields,
    # which the product's body text does not hold by design (hwp_note_not_rendered and similar). The check is therefore
    # informational; a loss is judged by Hangul's reading of each save against Hangul's reading of the source below.
    n, sample = missing(src_text, p_norm)
    info = f"product body text lacks {n} of Hangul's source text ({sample})" if n else ""
    if "pages" in product and product["pages"] != src["pages"]:
        found.append(("pages", f"product {product['pages']} pages, Hangul {src['pages']} (bundled fonts)"))
    for kind, save in product.get("saves", {}).items():
        status = save.get("status")
        if status == "no_target":
            continue
        if status == "refused":
            found.append(("readonly" if readonly else "edit_refused", f"{kind}: {save.get('refusals', [''])[0][:100]}"))
            continue
        if status != "saved":
            cls = "crash" if "panic" in save.get("error", "") else "save_error"
            found.append((cls, f"{kind}: {status} {save.get('error', '')[:100]}"))
            continue
        out = outs.get(kind)
        if out is None or not out.get("opened"):
            why = "Hangul hang" if out and out.get("hang") else (out or {}).get("error", "not measured")
            found.append(("hangul_reject", f"{kind}: {why[:120]}"))
            continue
        if kind == "none":
            if out["pages"] != src["pages"]:
                found.append(("pages", f"none: Hangul pages {src['pages']} -> {out['pages']}"))
            expected = collections.Counter(src_text)
        else:
            expected = edit_expected(src_text, save)
        n, sample = missing(list(expected.elements()), out["text"])
        if n:
            found.append(("lost", f"{kind}: Hangul reads {n} of the expected text missing ({sample})"))
        for k in COUNT_KEYS:
            a, b = src["counts"][k], out["counts"][k]
            if b < a:
                found.append(("lost", f"{kind}: {k} {a}->{b}"))
    if not found:
        return "ok", "" if not info else "info: " + info
    found.sort(key=lambda x: RANK[x[0]])
    return found[0][0], "; ".join(f"{c}: {t}" for c, t in found)[:400] + ("; info: " + info if info else "")


def report(corpus_dir, product_dir, measured_path, md_path=None, only=None):
    measured = load_jsonl(measured_path)
    rows = []
    for key, _ in corpus(corpus_dir, only):
        rec = measured.get(key)
        pj = os.path.join(product_dir, key + ".json")
        product = json.load(open(pj, encoding="utf-8")) if os.path.exists(pj) else None
        if rec is None:
            rows.append((key, "missing", "not measured by Hangul"))
            continue
        cls, detail = classify(key, product, rec["source"], rec["outputs"])
        rows.append((key, cls, detail))
    counts = collections.Counter(r[1] for r in rows)
    ordered = sorted(rows, key=lambda r: (RANK.get(r[1], 99), r[0]))
    lines = [f"classes: {dict(counts.most_common())}"]
    for r in ordered:
        if r[1] != "ok":
            lines.append(f"{r[1]:16} {r[0]}: {r[2]}")
    text = "\n".join(lines) + "\n"
    if md_path:
        with open(md_path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
    print(text)


def run(corpus_dir, work, only=None):
    repo = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    out_dir = os.path.join(work, "out")
    os.makedirs(out_dir, exist_ok=True)
    env = dict(os.environ, DLT_HCORPUS_IN=os.path.abspath(corpus_dir), DLT_HCORPUS_OUT=os.path.abspath(out_dir))
    env.setdefault("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER", "rust-lld")
    env.setdefault("CARGO_INCREMENTAL", "0")
    if only:
        env["DLT_HCORPUS_ONLY"] = only
    cargo = os.path.join(os.environ.get("USERPROFILE", ""), ".cargo", "bin", "cargo.exe")
    for pkg in ("designllm-hwp", "designllm-hwpx"):
        p = subprocess.run([cargo, "+1.93.1", "test", "--locked", "-q", "-p", pkg, "--lib", "corpus_roundtrip::corpus_roundtrip", "--", "--ignored", "--exact"],
                           cwd=repo, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding="utf-8", errors="replace")
        if p.returncode != 0:
            print(p.stdout[-3000:], p.stderr[-3000:])
            raise SystemExit(f"product half failed: {pkg}")
    measure(corpus_dir, out_dir, os.path.join(work, "hangul.jsonl"), only)
    report(corpus_dir, out_dir, os.path.join(work, "hangul.jsonl"), os.path.join(work, "report.md"), only)


def main():
    a = sys.argv[1:]
    only = a[a.index("--only") + 1] if "--only" in a else None
    if a[0] == "run":
        run(a[1], a[2], only)
    elif a[0] == "measure":
        measure(a[1], a[2], a[3], only)
    elif a[0] == "report":
        report(a[1], a[2], a[3], a[4] if len(a) > 4 and a[4] != "--only" else None, only)


if __name__ == "__main__":
    main()
