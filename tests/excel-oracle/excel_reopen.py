# -*- coding: utf-8 -*-
"""Open every workbook the product saved in the Excel replays in Excel, and record what Excel reads (docs/office/excel-reopen.md).

    DLT_EXCEL_DUMP=DIR cargo test -p designllm-xlsx --lib excel_reopen_known      # axes, sheets, pivot, data_tools, display
    DLT_EXCEL_DUMP=DIR cargo test -p designllm-workbook-parity reopen_known       # print, cf
    python -I tests/excel-oracle/excel_reopen.py DIR docs/office/excel-reopen.jsonl [--only MODULE]

The Rust replays write each product file as DIR/<module>/<name>.<xlsx|xlsm> with a sidecar <file>.json: the case id, the
format, a hash of the package content (clock values removed), a hash of the product view, and the view itself (sheets,
every cell's type, value and formula text, pivot ranges, chart series references), all read from the product's saved file.

For each file:
- Open without repair: Workbooks.Open with CorruptLoad=xlNormalLoad (0). With DisplayAlerts off, a file Excel would offer to
  repair ("일부 내용에 문제가 있습니다") makes Open fail with 0x800A03EC; that failure is the signal. Such a file is opened
  again with CorruptLoad=xlRepairFile (1); Excel then writes a recovery log %TEMP%/error*.xml whose removed and repaired
  records name the XML part. The log is recorded and deleted (only logs that name this file).
- Read as stored: the application is in manual calculation (set on a blank workbook first), so formula cells show the
  value saved in the file even with fullCalcOnLoad. Sheets (order, visibility), every non-empty cell (UsedRange Value2 and
  Formula), pivot TableRange1, chart Series.Formula.
  A formula cell the product saved without a value reads as "" here; that counts as read as written.
- Recalculate: Application.CalculateFull, then every cell's Value2 again.
- Notation Excel changes on display is not a difference (`notation`, `same_series`): the end sheets of a 3-D reference in
  sheet order, structured references as `[@C]`, `Table1[C]` and `Table1`, an area by its top-left and bottom-right
  corners, a #REF! series whose Series.Formula fails with #REF!.

Only differences from the product view are stored (`open`, `calc`, `formula`, `sheets`, `pivots`, `charts`), with the file's
SHA-256 and the two sidecar hashes; the Rust ratchet regenerates the product files and recomputes the view, so a record
whose hashes no longer match is unverified there. Numbers are equal within a relative 1e-10, as in the replays.

Excel runs in its own DispatchEx instance, invisible, macros disabled (AutomationSecurity 3), alerts off, quit in `finally`
and restarted every 200 files; the user's Excel is never touched. COM is initialized once for the run: uninitializing it
between instances left live proxies behind and broke the next instance (calls failed with "'bool' object is not callable",
or the process crashed), and Excel instances that did not quit piled up. An instance that has not exited 20 s after Quit is
ended by its own process id (from its window handle). Needs pywin32.
"""
import datetime
import gc
import glob
import hashlib
import json
import os
import re
import sys
import time
import xml.etree.ElementTree as ET

import pythoncom
import win32api
import win32con
import win32com.client as wc
import win32process

MODULES = ["axes", "sheets", "pivot", "data_tools", "display", "print", "cf"]
ERRORS = {2000: "#NULL!", 2007: "#DIV/0!", 2015: "#VALUE!", 2023: "#REF!", 2029: "#NAME?", 2036: "#NUM!", 2042: "#N/A",
          2043: "#GETTING_DATA", 2045: "#SPILL!", 2046: "#CONNECT!", 2047: "#BLOCKED!", 2048: "#UNKNOWN!", 2049: "#FIELD!",
          2050: "#CALC!"}
STATES = {-1: "visible", 0: "hidden", 2: "veryHidden"}
MAIN = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
RESTART = 200
E = pythoncom.Empty


def start():
    """A new invisible Excel and its process id. COM is initialized once for the whole run (see main)."""
    xl = wc.DispatchEx("Excel.Application")
    xl.Visible = False
    xl.DisplayAlerts = False
    xl.AutomationSecurity = 3
    xl.AskToUpdateLinks = False
    xl.EnableEvents = False
    holder = xl.Workbooks.Add()
    xl.Calculation = -4135  # manual: formula cells keep the stored value until CalculateFull
    xl.CalculateBeforeSave = False
    del holder
    return xl, win32process.GetWindowThreadProcessId(xl.Hwnd)[1]


def stop(xl, pid):
    """Quits this run's Excel; the process is ended if it has not exited 20 s after every reference is released."""
    try:
        for wb in list(xl.Workbooks):
            try:
                wb.Close(False)
            except Exception:
                pass
        xl.Quit()
    except Exception:
        pass
    del xl
    gc.collect()
    try:
        handle = win32api.OpenProcess(0x1000 | win32con.SYNCHRONIZE | win32con.PROCESS_TERMINATE, False, pid)  # 0x1000: query limited information
    except Exception:
        return
    for _ in range(40):
        if win32process.GetExitCodeProcess(handle) != 259:  # STILL_ACTIVE
            return
        time.sleep(0.5)
    win32api.TerminateProcess(handle, 1)


def open_book(xl, path, corrupt):
    # Open(Filename, UpdateLinks, ReadOnly, Format, Password, WriteResPassword, IgnoreReadOnlyRecommended, Origin, Delimiter,
    #      Editable, Notify, Converter, AddToMru, Local, CorruptLoad)
    return xl.Workbooks.Open(path, 0, True, E, E, E, True, E, E, False, False, E, False, E, corrupt)


def recovery_logs():
    return set(glob.glob(os.path.join(os.environ["TEMP"], "error*.xml")))


def read_log(path, target):
    """The removed and repaired records of a recovery log, or None when the log is about another file."""
    try:
        root = ET.parse(path).getroot()
    except Exception:
        return None
    summary = root.findtext(MAIN + "summary") or ""
    if os.path.basename(target) not in summary:
        return None
    out = []
    for group in ("removedParts", "removedRecords", "repairedParts", "repairedRecords"):
        for el in root.iter(MAIN + group):
            out.extend((child.text or "").strip() for child in el)
    return out


def text(value):
    """A string as stored in the record: a lone UTF-16 surrogate (Excel cuts an emoji in two in LEFTB, MIDB and the like)
    is written as <U+D83D>, since UTF-8 and JSON parsers refuse it."""
    return "".join(f"<U+{ord(c):04X}>" if 0xD800 <= ord(c) <= 0xDFFF else c for c in value)


def cell_of(value):
    if value is None:
        return {"t": "blank", "v": None}
    if isinstance(value, bool):
        return {"t": "b", "v": "1" if value else "0"}
    if isinstance(value, int):
        return {"t": "e", "v": ERRORS.get(value & 0xFFFF, f"#ERR{value & 0xFFFF}")}
    if isinstance(value, float):
        return {"t": "n", "v": repr(value)}
    return {"t": "str", "v": text(str(value))}


def same(a, b):
    if a["t"] != b["t"]:
        return False
    if a["t"] == "n" and a["v"] is not None and b["v"] is not None:
        x, y = float(a["v"]), float(b["v"])
        return abs(x - y) <= 1e-10 * max(abs(x), abs(y), 1.0)
    return a["v"] == b["v"]


def col_letters(n):
    s = ""
    while n:
        n, r = divmod(n - 1, 26)
        s = chr(65 + r) + s
    return s


def grid(rng, prop):
    v = getattr(rng, prop)
    if not isinstance(v, tuple):
        return ((v,),)
    return v


def read_cells(ws, with_formula):
    """addr -> (value, formula or None) for every non-empty cell of the used range."""
    ur = ws.UsedRange
    r0, c0 = ur.Row, ur.Column
    values = grid(ur, "Value2")
    formulas = grid(ur, "Formula") if with_formula else None
    out = {}
    for i, row in enumerate(values):
        for j, v in enumerate(row):
            f = formulas[i][j] if formulas else None
            f = f if isinstance(f, str) and f.startswith("=") else None
            if v is None and f is None:
                continue
            out[f"{col_letters(c0 + j)}{r0 + i}"] = (v, f)
    return out


def address(rng):
    """A1 address without `$`. Late binding resolves Range.Address sometimes as a method and sometimes as its value."""
    a = rng.Address
    return (a() if callable(a) else a).replace("$", "")


def split_args(text):
    args, depth, quote, cur = [], 0, None, ""
    for ch in text:
        if quote:
            cur += ch
            if ch == quote:
                quote = None
            continue
        if ch in "'\"":
            quote = ch
        elif ch in "({":
            depth += 1
        elif ch in ")}":
            depth -= 1
        elif ch == "," and depth == 0:
            args.append(cur)
            cur = ""
            continue
        cur += ch
    args.append(cur)
    return args


def series_refs(formula):
    m = re.match(r"^=SERIES\((.*)\)$", formula or "", re.S)
    if not m:
        return ["error", formula]
    args = split_args(m.group(1)) + ["", "", ""]

    def ref(a):
        a = a.strip()
        return None if a == "" or a[0] in "\"{" else a
    return [ref(args[0]), ref(args[1]), ref(args[2])]


def read_book(wb, product):
    """Excel's reading of an open workbook against the product view: the differences, and the number of cells compared."""
    result = {}
    sheets, stored, pivots, charts = [], {}, [], []
    for i in range(1, wb.Sheets.Count + 1):
        sh = wb.Sheets(i)
        sheets.append({"name": sh.Name, "state": STATES.get(sh.Visible, str(sh.Visible))})
        try:
            ws = wb.Worksheets(sh.Name)
        except Exception:
            continue
        for addr, vf in read_cells(ws, True).items():
            stored[f"{sh.Name}!{addr}"] = vf
        for k in range(1, ws.PivotTables().Count + 1):
            pt = ws.PivotTables(k)
            pivots.append({"sheet": sh.Name, "name": pt.Name, "ref": address(pt.TableRange1)})
        for k in range(1, ws.ChartObjects().Count + 1):
            chart = ws.ChartObjects(k).Chart
            series = []
            for s in range(1, chart.SeriesCollection().Count + 1):
                try:
                    series.append(series_refs(chart.SeriesCollection(s).Formula))
                except Exception as e:
                    series.append(["error", str(e)[:120]])
            charts.append({"sheet": sh.Name, "series": series})
    if sheets != product["sheets"]:
        result["sheets"] = sheets
    key = lambda p: (p["sheet"], p["name"] or "")
    if sorted(pivots, key=key) != sorted(product["pivots"], key=key):
        result["pivots"] = pivots
    if charts != product["charts"]:
        result["charts"] = charts
    cells = product["cells"]

    def mine(addr):
        c = cells.get(addr)
        return {"t": c["t"], "v": c["v"]} if c and c["v"] is not None else {"t": "blank", "v": None}

    def strip(f):
        return f.replace("_xlfn._xlws.", "").replace("_xlfn.", "").replace("_xlws.", "")
    keys = set(cells) | set(stored)
    opened, formula = {}, {}
    for addr in sorted(keys):
        read = cell_of(stored[addr][0]) if addr in stored else {"t": "blank", "v": None}
        # A formula saved without a value shows as "" until Excel calculates: the file read as written.
        unvalued = addr in cells and cells[addr].get("f") is not None and cells[addr]["v"] is None and read == {"t": "str", "v": ""}
        if not same(read, mine(addr)) and not unvalued:
            opened[addr] = read
        f = (cells.get(addr) or {}).get("f")
        if f:
            excel_f = text(stored[addr][1][1:]) if addr in stored and stored[addr][1] else ""
            if excel_f != strip(f):
                formula[addr] = excel_f
    wb.Application.CalculateFull()
    calc = {}
    recalculated = {}
    for i in range(1, wb.Sheets.Count + 1):
        try:
            ws = wb.Worksheets(wb.Sheets(i).Name)
        except Exception:
            continue
        for addr, vf in read_cells(ws, False).items():
            recalculated[f"{ws.Name}!{addr}"] = vf
    for addr in sorted(keys | set(recalculated)):
        read = cell_of(recalculated[addr][0]) if addr in recalculated else {"t": "blank", "v": None}
        if not same(read, mine(addr)):
            calc[addr] = read
    for name, part in (("open", opened), ("calc", calc), ("formula", formula)):
        if part:
            result[name] = part
    return result, len(keys | set(recalculated))


QUOTED_3D = re.compile(r"'((?:[^']|'')+?):((?:[^']|'')+?)'!")
PLAIN_3D = re.compile(r"(?<![\w.'])([A-Za-z_][\w.]*):([A-Za-z_][\w.]*)!")
COLUMN = r"((?:'.|[^\]'\[])+)"  # a column name inside brackets; `'` escapes the next character
THIS_ROW = re.compile(r"[A-Za-z_][\w.]*\[\[#This Row\],\[" + COLUMN + r"\]\]")
AT_COLUMN = re.compile(r"[A-Za-z_][\w.]*\[@")
AT_BRACKETED = re.compile(r"\[@\[" + COLUMN + r"\]\]")
ONE_COLUMN = re.compile(r"([A-Za-z_][\w.]*)\[\[" + COLUMN + r"\]\]")
WHOLE_TABLE = re.compile(r"([A-Za-z_][\w.]*)\[\]")
AREA = re.compile(r"(?<![\w.$])(\$?)([A-Z]{1,3})(\$?)(\d+):(\$?)([A-Z]{1,3})(\$?)(\d+)(?![\w(])")


def column_number(letters):
    n = 0
    for ch in letters:
        n = n * 26 + ord(ch) - 64
    return n


def area(m):
    """An area with its corners as top-left and bottom-right, each column and row keeping its own `$`."""
    c1, r1, c2, r2 = (m.group(1), m.group(2)), (m.group(3), int(m.group(4))), (m.group(5), m.group(6)), (m.group(7), int(m.group(8)))
    (ca, cb) = sorted([c1, c2], key=lambda c: column_number(c[1]))
    (ra, rb) = sorted([r1, r2], key=lambda r: r[1])
    return f"{ca[0]}{ca[1]}{ra[0]}{ra[1]}:{cb[0]}{cb[1]}{rb[0]}{rb[1]}"
REF_ERROR = "-2146826265"  # 0x800A07E7: the #REF! error (2023)


def notation(formula):
    """Formula text with the notation Excel changes on display made equal: the end sheets of a 3-D reference in either
    order, `Table1[[#This Row],[C]]`, `Table1[@C]` and `[@[C]]` as `[@C]`, `Table1[[C]]` as `Table1[C]`, `Table1[]` as
    `Table1`, and an area such as `$A$3:A1` by its corners (`$A1:A$3`)."""
    f = QUOTED_3D.sub(lambda m: "'" + ":".join(sorted((m.group(1), m.group(2)))) + "'!", formula)
    f = PLAIN_3D.sub(lambda m: ":".join(sorted((m.group(1), m.group(2)))) + "!", f)
    f = THIS_ROW.sub(lambda m: f"[@{m.group(1)}]", f)
    f = AT_COLUMN.sub("[@", f)
    f = AT_BRACKETED.sub(lambda m: f"[@{m.group(1)}]", f)
    f = ONE_COLUMN.sub(lambda m: f"{m.group(1)}[{m.group(2)}]", f)
    f = AREA.sub(area, f)
    return WHOLE_TABLE.sub(lambda m: m.group(1), f)


def same_series(excel, product):
    # Series.Formula fails with the #REF! error for a series whose reference is #REF!, as the product wrote it.
    if excel and excel[0] == "error" and REF_ERROR in excel[1]:
        return any(x and "#REF!" in x for x in product)
    return excel == product


def refine(record, product, path):
    """Drops differences of notation only (see `notation`, `same_series`) and writes the workbook's own file name, which
    Excel shows in a formula naming a workbook-level name, as `[book]`; also applied to checkpoint entries on resume."""
    cells = product["cells"]
    name = os.path.basename(path)
    own = {a: f.replace("'" + name.replace("'", "''") + "'!", "[book]!").replace(name + "!", "[book]!")
           for a, f in record.get("formula", {}).items()}
    formula = {a: f for a, f in own.items()
               if notation(f) != notation((cells.get(a, {}).get("f") or "").replace("_xlfn._xlws.", "").replace("_xlfn.", "").replace("_xlws.", ""))}
    record.pop("formula", None)
    if formula:
        record["formula"] = formula
    if "charts" in record:
        e, p = record["charts"], product["charts"]
        if len(e) == len(p) and all(a["sheet"] == b["sheet"] and len(a["series"]) == len(b["series"])
                                    and all(same_series(x, y) for x, y in zip(a["series"], b["series"])) for a, b in zip(e, p)):
            del record["charts"]
    return record


def measure(xl, path, side):
    data = open(path, "rb").read()
    record = {"sha256": hashlib.sha256(data).hexdigest()[:16], "content": side["content"], "view": side["view"]}
    wb = None
    try:
        wb = open_book(xl, path, 0)
        record["opened"] = True
    except Exception as e:
        record["opened"] = False
        record["error"] = str(e)[:200]
        before = recovery_logs()
        repair = {}
        try:
            wb = open_book(xl, path, 1)
            repair["opened"] = True
        except Exception as e2:
            repair["opened"] = False
            repair["error"] = str(e2)[:200]
        records = []
        for log in sorted(recovery_logs() - before):
            found = read_log(log, path)
            if found is not None:
                records.extend(found)
                os.remove(log)
        repair["records"] = records
        record["repair"] = repair
    if wb is not None:
        try:
            diff, count = read_book(wb, side["product"])
            record.update(diff)
            record["cells"] = count
        finally:
            wb.Close(False)
    return refine(record, side["product"], path)


def main():
    args = sys.argv[1:]
    directory, out = args[0], args[1]
    only = args[3] if len(args) > 3 and args[2] == "--only" else None
    sides = []
    for module in MODULES:
        if only and module != only:
            continue
        for side_path in sorted(glob.glob(os.path.join(directory, module, "*.json"))):
            sides.append(side_path)
    records = {}
    # Every measured file is appended to a checkpoint beside the dump; a rerun keeps the entries whose hashes still match.
    checkpoint = os.path.join(directory, "excel_reopen.partial.jsonl")
    done = {}
    if os.path.exists(checkpoint):
        with open(checkpoint, encoding="utf-8") as f:
            for line in f:
                e = json.loads(line)
                done[(e["module"], e["id"], e["kind"])] = e["record"]
    log = open(checkpoint, "a", encoding="utf-8", newline="\n")
    pythoncom.CoInitialize()
    xl, pid = start()
    try:
        meta = {"meta": {"excel": xl.Version, "build": xl.Build, "language": xl.LanguageSettings.LanguageID(2),
                         "measured": datetime.date.today().isoformat(), "generator": "tests/excel-oracle/excel_reopen.py",
                         "files": len(sides), "open": "CorruptLoad=0, then CorruptLoad=1 with the recovery log",
                         "read": "manual calculation (stored values), then CalculateFull"}}
        for n, side_path in enumerate(sides, start=1):
            with open(side_path, encoding="utf-8") as f:
                side = json.load(f)
            path = os.path.abspath(side_path[:-5])
            old = done.get((side["module"], side["id"], side["kind"]))
            if old and old["content"] == side["content"] and old["view"] == side["view"]:
                records.setdefault((side["module"], side["id"]), {"module": side["module"], "id": side["id"]})[side["kind"]] = refine(old, side["product"], path)
                continue
            try:
                record = measure(xl, path, side)
            except Exception as e:
                # Excel itself failed (not the file): restart and measure once more; a second failure is recorded.
                print("harness failure", side["module"], side["id"], side["kind"], str(e)[:200], flush=True)
                stop(xl, pid)
                xl, pid = start()
                try:
                    record = measure(xl, path, side)
                except Exception as e2:
                    record = {"harness": str(e2)[:200]}
                    stop(xl, pid)
                    xl, pid = start()
            entry = records.setdefault((side["module"], side["id"]), {"module": side["module"], "id": side["id"]})
            entry[side["kind"]] = record
            log.write(json.dumps({"module": side["module"], "id": side["id"], "kind": side["kind"], "record": record}, ensure_ascii=False) + "\n")
            log.flush()
            if n % RESTART == 0:
                stop(xl, pid)
                xl, pid = start()
                print(f"{n}/{len(sides)}", flush=True)
    finally:
        stop(xl, pid)
        pythoncom.CoUninitialize()
        log.close()
    lines = [json.dumps(meta, ensure_ascii=False)]
    order = {m: i for i, m in enumerate(MODULES)}
    for key in sorted(records, key=lambda k: (order[k[0]], k[1])):
        lines.append(json.dumps(records[key], ensure_ascii=False, sort_keys=True))
    meta["meta"]["cases"] = len(records)
    lines[0] = json.dumps(meta, ensure_ascii=False)
    if only:
        print("\n".join(lines[1:])[:4000])
        return
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    files = [(k, kind, r) for k, e in records.items() for kind, r in e.items() if kind in ("xlsx", "xlsm")]
    print(f"{len(files)} files, {len(records)} cases -> {out}")
    print("not opened without repair:", sum(1 for f in files if not f[2]["opened"]))
    for k, kind, r in files:
        if not r["opened"]:
            print("  ", k[0], k[1], kind, r["repair"].get("records"))
    for part in ("sheets", "pivots", "charts", "open", "calc", "formula"):
        print(part, sum(1 for f in files if part in f[2]), "files")


if __name__ == "__main__":
    main()
