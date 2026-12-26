# -*- coding: utf-8 -*-
"""Office half of the real-world PPTX/XLSX/XLSM round trip (crates/slides/src/corpus_roundtrip.rs,
crates/formats/xlsx/src/corpus_roundtrip.rs, docs/office/ooxml-corpus-roundtrip.md).

    python -I tests/office-oracle/ooxml_corpus_roundtrip.py measure pptx|xlsx SRC_DIR PRODUCT_OUT_DIR OUT.jsonl [--only A,B]
    python -I tests/office-oracle/ooxml_corpus_roundtrip.py report pptx|xlsx PRODUCT_OUT_DIR MEASURED_A.jsonl[,MEASURED_B.jsonl] REPORT.jsonl

`measure` opens every source and every product output in a hidden PowerPoint or Excel instance (DispatchEx). The process
of the new instance is found by its process id; when DispatchEx attaches to an automation process that is already
running (PowerPoint does this), the automation process started during the call is taken instead, and the call is
refused when there is not exactly one. Macros are never run: AutomationSecurity is set to 3 (disable all) before any
open, and workbooks are opened ReadOnly with UpdateLinks = 0. Each file is one JSON line: whether Office opened it and
the error if not, the slide count and the text of every shape of every slide (PowerPoint); the sheet names and, for every
non-empty cell, the formula, the value stored in the file, and after a full recalculation the value and, for formulas,
the text Excel shows (Excel). A file that Office does not answer within LIMIT seconds is recorded as a timeout and its
process is ended. When an instance ends during a file, the record gets `office_ended` and a new instance is started.
Results are appended per file, so a rerun skips the files already measured.

`report` compares the product's JSON (one per source, written by the Rust tests) with Office's readings and writes one
JSON line per source with the class of each step. Classes, worst first: crash, open_error, render_error, save_error,
office_reject, lost, edit_refused, wrong value, ok. A source that Office does not open is listed as source_unreadable and
is not counted in the classes.

Untrusted inputs: Python runs with -I; nothing from the files is executed.
"""
import collections
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import time

LIMIT = int(os.environ.get("DLT_OFFICE_LIMIT", "120"))  # seconds one open and read may take
OUT_EXT = {"pptx": "pptx", "xlsx": "xlsx"}
PROG = {"pptx": "PowerPoint.Application", "xlsx": "Excel.Application"}
IMAGE = {"pptx": "POWERPNT.EXE", "xlsx": "EXCEL.EXE"}
CLASSES = ["crash", "open_error", "render_error", "save_error", "office_reject", "lost", "edit_refused", "wrong value", "ok"]
RANK = {c: i for i, c in enumerate(CLASSES)}
VARIANTS = {"pptx": ["none", "word", "para", "struct"], "xlsx": ["none", "word", "cell", "struct"]}
START_LOCK = os.environ.get("DLT_OFFICE_START_LOCK") or os.path.join(tempfile.gettempdir(), "dlt-ooxml-office-start.lock")
RPC_DEAD = "-2147023174"


def automation_processes(image):
    """(pid, start time as unix seconds, command line) of the image processes started with /AUTOMATION."""
    script = (
        f"Get-CimInstance Win32_Process -Filter \"Name='{image}'\" | ForEach-Object {{ "
        "$t = [DateTimeOffset]::new($_.CreationDate).ToUnixTimeSeconds(); "
        "\"$($_.ProcessId)|$t|$($_.CommandLine)\" }"
    )
    out = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True).stdout
    rows = []
    for line in out.splitlines():
        parts = line.split("|", 2)
        if len(parts) == 3 and "/AUTOMATION" in parts[2].upper():
            rows.append((int(parts[0]), float(parts[1]), parts[2]))
    return rows


def process_ids(image):
    out = subprocess.run(["tasklist", "/FI", f"IMAGENAME eq {image}", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(row.split(",")[1].strip('"')) for row in out.splitlines() if row.startswith('"') and "," in row}


def alive(office):
    try:
        office.app.Name
        return True
    except Exception:
        return False


class Office:
    """One hidden Office instance for one file at a time.

    Creation is serialized by a lock directory, so that two instances of this script do not take each other's process."""

    def __init__(self, kind):
        import pythoncom
        import win32com.client as wc
        pythoncom.CoInitialize()
        self.kind = kind
        self.pid = 0
        deadline = time.time() + 600
        while True:
            try:
                os.mkdir(START_LOCK)
                break
            except FileExistsError:
                # A lock older than a minute belongs to a run that ended while holding it.
                if time.time() - os.path.getmtime(START_LOCK) > 60:
                    os.rmdir(START_LOCK)
                    continue
                if time.time() > deadline:
                    raise RuntimeError("start lock held too long")
                time.sleep(0.5)
        try:
            before = process_ids(IMAGE[kind])
            started = time.time()
            self.app = wc.DispatchEx(PROG[kind])
            new = process_ids(IMAGE[kind]) - before
            if len(new) != 1:
                # DispatchEx attaches to the automation process that already runs (PowerPoint does). Only one
                # automation process may exist then; the caller ends the leftovers of earlier runs before it starts.
                new = {pid for pid, _, _ in automation_processes(IMAGE[kind])}
            if len(new) != 1:
                self.quit_app()
                raise RuntimeError(f"expected one new {IMAGE[kind]}, found {sorted(new)}")
            self.pid = new.pop()
        finally:
            os.rmdir(START_LOCK)
        for prop, value in [("DisplayAlerts", 1 if kind == "pptx" else False), ("AutomationSecurity", 3)]:
            try:
                setattr(self.app, prop, value)
            except Exception:
                pass
        try:
            self.app.Visible = False
        except Exception:
            pass
        self.deadline = None
        self.killed = False
        threading.Thread(target=self.watch, daemon=True).start()

    def watch(self):
        while True:
            time.sleep(1)
            if self.deadline and time.time() > self.deadline and self.pid and not self.killed:
                subprocess.run(["taskkill", "/F", "/T", "/PID", str(self.pid)], capture_output=True)
                self.killed = True

    def quit_app(self):
        try:
            self.app.Quit()
        except Exception:
            pass

    def quit(self):
        self.quit_app()
        if self.pid:
            subprocess.run(["taskkill", "/F", "/PID", str(self.pid)], capture_output=True)
        self.pid = 0


def col_letters(n):
    s = ""
    while n:
        n, r = divmod(n - 1, 26)
        s = chr(65 + r) + s
    return s


def as_grid(value):
    """COM returns a scalar for one cell and a tuple of tuples for a range."""
    if isinstance(value, tuple):
        return [list(row) if isinstance(row, tuple) else [row] for row in value]
    return [[value]]


def shape_texts(shape, out):
    try:
        if shape.Type == 6:  # msoGroup
            for item in shape.GroupItems:
                shape_texts(item, out)
            return
    except Exception:
        pass
    try:
        if shape.HasTextFrame and shape.TextFrame.HasText:
            out.append(shape.TextFrame.TextRange.Text)
    except Exception:
        pass
    try:
        if shape.HasTable:
            for r in range(1, shape.Table.Rows.Count + 1):
                for c in range(1, shape.Table.Columns.Count + 1):
                    t = shape.Table.Cell(r, c).Shape.TextFrame.TextRange.Text
                    if t:
                        out.append(t)
    except Exception:
        pass


def measure_pptx(office, path):
    pres = office.app.Presentations.Open(path, True, False, False)
    try:
        slides = []
        for slide in pres.Slides:
            texts = []
            for shape in slide.Shapes:
                shape_texts(shape, texts)
            slides.append([t.replace("\r", "\n") for t in texts])
        return {"slides": len(slides), "slide_texts": slides}
    finally:
        try:
            pres.Close()
        except Exception:
            pass


def measure_xlsx(office, path):
    app = office.app
    book = app.Workbooks.Open(path, 0, True)
    try:
        stored = []
        for ws in book.Worksheets:
            ur = ws.UsedRange
            stored.append((ws, ur.Row, ur.Column, as_grid(ur.Formula), as_grid(ur.Value2)))
        app.CalculateFull()
        names, sheets = [], []
        for ws, r0, c0, f, v in stored:
            recalc = as_grid(ws.UsedRange.Value2)
            cells = {}
            for i, row in enumerate(f):
                for j, fx in enumerate(row):
                    sv = v[i][j] if i < len(v) and j < len(v[i]) else None
                    rv = recalc[i][j] if i < len(recalc) and j < len(recalc[i]) else None
                    if fx in (None, "") and sv in (None, ""):
                        continue
                    is_formula = isinstance(fx, str) and fx.startswith("=")
                    text = ws.Cells(r0 + i, c0 + j).Text if is_formula else None
                    addr = f"{col_letters(c0 + j)}{r0 + i}"
                    cells[addr] = {"f": fx if is_formula else None, "v": sv, "r": rv, "t": text, "c": None if is_formula else fx}
            names.append(ws.Name)
            sheets.append({"name": ws.Name, "cells": cells})
        return {"sheet_names": names, "sheets": sheets}
    finally:
        try:
            book.Close(False)
        except Exception:
            pass


def sources_of(product_dir):
    return sorted(f[:-5] for f in os.listdir(product_dir) if f.endswith(".json"))


def measure(kind, src_dir, product_dir, out_path, only=None):
    done = set()
    if os.path.exists(out_path):
        with open(out_path, encoding="utf-8") as f:
            done = {(json.loads(line)["key"], json.loads(line)["role"]) for line in f if line.strip()}
    keys = sources_of(product_dir)
    if only:
        keys = [k for k in keys if any(s in k for s in only)]
    office = Office(kind)
    try:
        with open(out_path, "a", encoding="utf-8") as out:
            for key in keys:
                project, name = key.split("__", 1)
                roles = [("source", os.path.join(src_dir, project, name))]
                ext = os.path.splitext(name)[1].lstrip(".").lower()
                roles += [(v, os.path.join(product_dir, f"{key}__{v}.{ext}")) for v in VARIANTS[kind]]
                for role, path in roles:
                    if (key, role) in done or not os.path.exists(path):
                        continue
                    rec = {"key": key, "role": role, "file": path}
                    if not alive(office):
                        office.quit()
                        office = Office(kind)
                    office.killed = False
                    office.deadline = time.time() + LIMIT
                    started = time.time()
                    try:
                        if kind == "pptx":
                            rec.update(measure_pptx(office, os.path.abspath(path)))
                        else:
                            rec.update(measure_xlsx(office, os.path.abspath(path)))
                        rec["opened"] = True
                    except Exception as e:
                        rec["opened"] = False
                        rec["error"] = (str(e) or type(e).__name__)[:300]
                        if RPC_DEAD in rec["error"] or "RPC" in rec["error"]:
                            rec["office_ended"] = True
                    finally:
                        office.deadline = None
                    if office.killed:
                        rec["opened"] = False
                        rec["error"] = f"timeout after {LIMIT} s; instance ended"
                        office.quit()
                        office = Office(kind)
                    elif rec.get("office_ended"):
                        office.quit()
                        office = Office(kind)
                    rec["ms"] = int((time.time() - started) * 1000)
                    out.write(json.dumps(rec, ensure_ascii=False) + "\n")
                    out.flush()
    finally:
        office.quit()


def load(paths):
    """Merges measured files (comma separated paths)."""
    rows = {}
    for path in paths.split(","):
        if os.path.exists(path):
            with open(path, encoding="utf-8-sig") as f:
                for line in f:
                    if line.strip():
                        r = json.loads(line)
                        rows[(r["key"], r["role"])] = r
    return rows


def norm_tokens(texts):
    return collections.Counter(tok for t in texts for tok in re.findall(r"\S+", t))


def same_value(display, value):
    """The product's displayed value against a number or text from Office."""
    if value is None or value == "":
        return display in (None, "")
    if isinstance(value, bool):
        return str(display).upper() == str(value).upper()
    if isinstance(value, (int, float)):
        try:
            d = float(str(display).replace(",", "").rstrip("%"))
        except ValueError:
            return False
        return abs(d - float(value)) <= 1e-9 * max(1.0, abs(float(value)))
    return str(display).strip() == str(value).strip()


def inputs(cell):
    """What a cell holds: its formula text, or its constant."""
    if cell is None:
        return None
    return (cell["f"], cell["c"])


def outcome(cell):
    """What a cell shows: its constant, or the value a formula recalculates to."""
    if cell is None:
        return None
    return cell["r"] if cell["f"] else cell["c"]


def same_recalc(display, oc):
    """A product value of a formula against what Excel shows after a full recalculation: its text, or its number."""
    return str(display).strip() == str(oc.get("t")).strip() or same_value(display, oc.get("r"))


def check_pptx(key, product, office_rows):
    steps = {}
    src = office_rows.get((key, "source"))
    if not src or not src.get("opened"):
        return {"source": ("source_unreadable", (src or {}).get("error", "not measured"))}
    src_tokens = norm_tokens(sum(src["slide_texts"], []))
    prod_tokens = norm_tokens(sum(product.get("source_texts", []), []))
    missing = src_tokens - prod_tokens
    steps["source"] = ("lost", f"product reading lacks {sum(missing.values())} tokens, e.g. {list(missing)[:5]}") if missing else ("ok", "")
    for kind, v in product.get("variants", {}).items():
        rec = office_rows.get((key, kind))
        status = v.get("status", "ok")
        if status in ("crash", "open_error", "render_error", "save_error"):
            steps[kind] = (status, v.get("message", ""))
            continue
        if status == "edit_refused":
            steps[kind] = ("edit_refused", v.get("message", ""))
            continue
        if status == "no_target":
            continue
        if not rec:
            steps[kind] = ("lost", "not measured by Office")
            continue
        if not rec.get("opened"):
            steps[kind] = ("office_reject", rec.get("error", ""))
            continue
        out_tokens = norm_tokens(sum(rec["slide_texts"], []))
        added, removed = out_tokens - src_tokens, src_tokens - out_tokens
        if kind == "none":
            ok = not added and not removed and rec["slides"] == len(src["slide_texts"])
        elif kind == "word":
            ok = dict(added) == {"DLTWORD": 1} and sum(removed.values()) == 1 and rec["slides"] == len(src["slide_texts"])
        elif kind == "para":
            ok = dict(added) == {"DLTPARA": 1} and not removed and rec["slides"] == len(src["slide_texts"])
        else:  # struct: one more slide, the new last slide reads as the first one
            ok = rec["slides"] == len(src["slide_texts"]) + 1 and rec["slide_texts"][-1] == src["slide_texts"][0]
        diff = list((added + removed).keys())[:5]
        steps[kind] = ("ok", "") if ok else ("lost", f"Office reads {rec['slides']} slides, token diff {diff}")
    return steps


def check_xlsx(key, product, office_rows):
    steps = {}
    src = office_rows.get((key, "source"))
    if not src or not src.get("opened"):
        return {"source": ("source_unreadable", (src or {}).get("error", "not measured"))}
    src_sheets = {s["name"]: s["cells"] for s in src["sheets"]}
    wrong = []
    for sheet in product.get("source_cells", []):
        cells = src_sheets.get(sheet["name"], {})
        for addr, pc in sheet["cells"].items():
            oc = cells.get(addr)
            if oc is None or not oc["f"]:
                continue
            if not same_recalc(pc["display"], oc):
                wrong.append(f"{sheet['name']}!{addr} product {pc['display']!r} excel {oc['t']!r}")
    steps["source"] = ("wrong value", f"{len(wrong)} formula cells, e.g. {wrong[:3]}") if wrong else ("ok", "")
    for kind, v in product.get("variants", {}).items():
        rec = office_rows.get((key, kind))
        status = v.get("status", "ok")
        if status in ("crash", "open_error", "render_error", "save_error"):
            steps[kind] = (status, v.get("message", ""))
            continue
        if status == "edit_refused":
            steps[kind] = ("edit_refused", v.get("message", ""))
            continue
        if status == "no_target":
            continue
        if not rec:
            steps[kind] = ("lost", "not measured by Office")
            continue
        if not rec.get("opened"):
            steps[kind] = ("office_reject", rec.get("error", ""))
            continue
        out_sheets = {s["name"]: s["cells"] for s in rec["sheets"]}
        problems = []
        if rec["sheet_names"] != src["sheet_names"]:
            problems.append(f"sheet names {rec['sheet_names']} != {src['sheet_names']}")
        if kind == "none":
            for name, cells in src_sheets.items():
                if out_sheets.get(name) != cells:
                    problems.append(f"{name}: cells differ")
        elif kind == "word":
            changed = [(s, a) for s, cells in src_sheets.items() for a in set(cells) | set(out_sheets.get(s, {})) if inputs(cells.get(a)) != inputs(out_sheets.get(s, {}).get(a))]
            if not (len(changed) == 1 and "DLTWORD" in str(out_sheets[changed[0][0]][changed[0][1]]["v"])):
                problems.append(f"{len(changed)} cells changed, expected 1 with DLTWORD")
        elif kind == "cell":
            changed = [(s, a) for s, cells in out_sheets.items() for a in set(cells) | set(src_sheets.get(s, {})) if inputs(cells.get(a)) != inputs(src_sheets.get(s, {}).get(a))]
            if not (len(changed) == 1 and "DLTCELL" in str(out_sheets[changed[0][0]][changed[0][1]]["v"])):
                problems.append(f"{len(changed)} cells changed, expected 1 with DLTCELL")
        else:  # struct: row 1 inserted on the first sheet, every cell below it moved down by one row
            first = src["sheets"][0]["name"]
            moved = {}
            for a, c in src_sheets[first].items():
                m = re.match(r"([A-Z]+)(\d+)$", a)
                moved[f"{m.group(1)}{int(m.group(2)) + 1}"] = c
            got = out_sheets.get(first, {})
            bad = [a for a in set(moved) | set(got) if outcome(moved.get(a)) != outcome(got.get(a))]
            if bad:
                problems.append(f"{len(bad)} cells differ after the row insert, e.g. {sorted(bad)[:3]}")
        out_wrong = []
        for sheet in v.get("cells_dump", []):
            cells = out_sheets.get(sheet["name"], {})
            for addr, pc in sheet["cells"].items():
                oc = cells.get(addr)
                if oc is None or not oc["f"]:
                    continue
                if not same_recalc(pc["display"], oc):
                    out_wrong.append(f"{sheet['name']}!{addr}")
        if problems:
            steps[kind] = ("lost", "; ".join(problems))
        elif out_wrong:
            steps[kind] = ("wrong value", f"{len(out_wrong)} formula cells, e.g. {out_wrong[:3]}")
        else:
            steps[kind] = ("ok", "")
    return steps


def report(product_dir, kind, measured_path, out_path):
    measured = load(measured_path)
    results = []
    for key in sources_of(product_dir):
        with open(os.path.join(product_dir, key + ".json"), encoding="utf-8") as f:
            product = json.load(f)
        if "variants" not in product:
            results.append({"key": key, "kind": kind, "class": product.get("status", "crash"), "message": product.get("message", ""), "steps": {}})
            continue
        steps = check_pptx(key, product, measured) if kind == "pptx" else check_xlsx(key, product, measured)
        if "source" in steps and steps["source"][0] == "source_unreadable":
            results.append({"key": key, "kind": kind, "class": "source_unreadable", "message": steps["source"][1], "steps": steps})
            continue
        worst = ("ok", "")
        for name, (cls, msg) in steps.items():
            if RANK[cls] < RANK[worst[0]]:
                worst = (cls, f"{name}: {msg}")
        results.append({"key": key, "kind": kind, "class": worst[0], "message": worst[1], "steps": steps})
    with open(out_path, "w", encoding="utf-8") as f:
        for r in results:
            f.write(json.dumps(r, ensure_ascii=False, default=str) + "\n")
    counts = collections.Counter(r["class"] for r in results)
    for c in CLASSES + ["source_unreadable"]:
        print(f"{c}\t{counts.get(c, 0)}")


def main(argv):
    if len(argv) < 2 or argv[0] not in ("measure", "report"):
        print(__doc__)
        return 2
    if argv[0] == "measure":
        only = argv[argv.index("--only") + 1].split(",") if "--only" in argv else None
        measure(argv[1], argv[2], argv[3], argv[4], only)
        return 0
    report(argv[2], argv[1], argv[3], argv[4])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
