# -*- coding: utf-8 -*-
"""Measure Excel's answers for worksheet functions over generated argument conditions (docs/office/excel-functions-axes.md).

    python -I tests/excel-oracle/excel_functions.py docs/office/excel-functions.jsonl

Cases are generated, not hand-picked: every function in target/agile/x5/fn_excel_list.txt has a signature (argument
kinds) in SIGS below. Each kind has a base value and a sweep pool (boundaries included). For each function:
- base: required arguments at their base values, once as literals and once as cell references;
- optional prefix: each optional argument added in turn at its base value;
- sweep: one argument through its whole pool, the others at base (date values cycle serial literal / DATE() / reference,
  other values alternate literal / reference);
- cross-kind: one scalar argument replaced by text, numeric text, TRUE, a blank cell, "" and #DIV/0!, as literal and as
  reference (a blank cell only as reference); a range argument by a scalar literal and numeric text;
- cross: for lookups the listed arguments are fully crossed (lookup value x table x match mode);
- random: three seeded combinations drawn from the pools and sources.
Array functions are also entered as CSE blocks (Range.FormulaArray) and every cell of the block is compared.
Date and financial functions with date arguments are generated again in a 1904 workbook (valid sweeps only).

All inputs sit on one sheet: scalar pool in column A, ranges in C:H, formulas in K (every other row, so a spill in the
product cannot overwrite the next case), CSE blocks from column M. Excel saves each book; the saved formula text, type and
value of every case are the truth. The input of the replay is the formula text Excel saved (with its _xlfn. prefixes).

Harness self-checks (the run stops on a failure):
- every pool cell is saved with the intended type and value;
- name probe: each function name is typed in lower case; Excel upper-cases names it knows (calibrated with ABS and an
  invented name), and this build saves unknown names without a prefix, so the probe decides what Excel knows;
- each saved formula is the generated formula up to Excel's prefixes and number spelling (mismatches are counted and
  listed in the meta line; more than 1% stops the run).
A function the name probe does not confirm, or whose every case Range.Formula refuses, is recorded as unknown to this
Excel and not replayed. Volatile and environment functions (RAND, NOW, TODAY, INFO, CELL("filename"), RANDBETWEEN) are wrapped in
deterministic expressions; RANDBETWEEN with fractional bounds is taken as the minimum of 20 calls, so a product that
draws at random where Excel does not cannot pass by chance. CALL, REGISTER.ID, RTD and WEBSERVICE only get fixed arguments that name nothing that exists.

Excel runs in its own DispatchEx instance, invisible, and is quit in `finally`; the user's Excel is never touched.
"""
import datetime
import json
import os
import random
import re
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

import pythoncom
import win32com.client as wc

NS = {"m": "http://schemas.openxmlformats.org/spreadsheetml/2006/main"}
REL = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"
SHEET = "Main"
TOUCH = "Z1"
FORMULA_COL = "K"
BLOCK_COL = 13  # M
BOOK_SIZE = 700
SEED = 20261213

# ---------------------------------------------------------------- value pool

DATE_NAMES = {}


def dt(y, m, d):
    return datetime.date(y, m, d)


def serial(day, date1904):
    base = dt(1904, 1, 1) if date1904 else dt(1899, 12, 30)
    return (day - base).days


def num_lit(x):
    if isinstance(x, int) or (isinstance(x, float) and x.is_integer() and abs(x) < 1e15):
        return str(int(x))
    if abs(x) >= 1e15 or abs(x) < 1e-4:
        return ("%.15G" % x).replace("E+0", "E+").replace("E-0", "E-")
    return repr(x)


def text_lit(s):
    if "\x07" in s:
        parts = s.split("\x07")
        return "&CHAR(7)&".join('"' + p.replace('"', '""') + '"' for p in parts)
    return '"' + s.replace('"', '""') + '"'


# Ranges: id -> (rows (list of row lists; None = blank), array literal or None)
RANGES = {
    "R:num": ([[3], [1], [4], [1.5], [9]], "{3;1;4;1.5;9}"),
    "R:sorted": ([[1], [2], [3], [4], [5]], "{1;2;3;4;5}"),
    "R:mixed": ([[2], ["x"], [True], [None], [5], ["7"]], None),
    "R:err": ([[1], ["#N/A"], [3]], "{1;#N/A;3}"),
    "R:blank": ([[None], [None], [None]], None),
    "R:bool": ([[True], [False], [True]], "{TRUE;FALSE;TRUE}"),
    "R:text": ([["apple"], ["Banana"], ["cherry"], ["사과"], ["banana"]], '{"apple";"Banana";"cherry";"사과";"banana"}'),
    "R:2d": ([[1, 2], [3, 4]], "{1,2;3,4}"),
    "R:y": ([[2], [4], [5], [4], [5]], "{2;4;5;4;5}"),
    "R:x": ([[1], [2], [3], [4], [5]], "{1;2;3;4;5}"),
    "R:mixed5": ([[2], ["x"], [True], [None], [6]], None),
    "R:err5": ([[2], [4], ["#DIV/0!"], [4], [5]], None),
    "R:const5": ([[3], [3], [3], [3], [3]], "{3;3;3;3;3}"),
    "R:x3": ([[1], [2], [3]], "{1;2;3}"),
    "R:pos5": ([[2], [8], [4], [16], [1]], "{2;8;4;16;1}"),
    "R:m2": ([[1, 2], [3, 4]], "{1,2;3,4}"),
    "R:m3": ([[2, 0, 1], [1, 3, 2], [1, 1, 1]], "{2,0,1;1,3,2;1,1,1}"),
    "R:m23": ([[1, 2, 3], [4, 5, 6]], "{1,2,3;4,5,6}"),
    "R:m32": ([[1, 2], [3, 4], [5, 6]], "{1,2;3,4;5,6}"),
    "R:sing": ([[1, 2], [2, 4]], "{1,2;2,4}"),
    "R:m2mixed": ([[1, "a"], [True, 4]], None),
    "R:hol": ([["d:2024-03-01"], ["d:2024-03-04"], ["d:2025-12-31"]], None),
    "R:cash": ([[-100], [30], [40], [50]], "{-100;30;40;50}"),
    "R:cashpos": ([[100], [30], [40], [50]], "{100;30;40;50}"),
    "R:casherr": ([[-100], [30], ["#N/A"], [50]], None),
    "R:cashdates": ([["d:2024-02-29"], ["d:2024-08-31"], ["d:2025-02-28"], ["d:2025-08-31"]], None),
    "R:cashdates2": ([["d:2024-02-29"], ["d:2025-02-28"], ["d:2024-08-31"], ["d:2025-08-31"]], None),
    "R:cashdates3": ([["d:2024-08-31"], ["d:2024-02-29"], ["d:2025-02-28"], ["d:2025-08-31"]], None),
    "R:sched": ([[0.05], [0.06]], "{0.05;0.06}"),
    "R:prob": ([[0.1], [0.2], [0.3], [0.4]], "{0.1;0.2;0.3;0.4}"),
    "R:probbad": ([[0.5], [0.2], [0.3], [0.4]], "{0.5;0.2;0.3;0.4}"),
    "R:obs": ([[10, 20], [30, 40]], "{10,20;30,40}"),
    "R:exp": ([[12, 18], [28, 42]], "{12,18;28,42}"),
    "R:crit": ([[1], [2], [2.5], ["x"], ["xy"], ["es"], [True], ["2"], [None], ["*"], ["apple"], ["?"]], None),
    "R:critsum": ([[10], [20], [30], [40], [50], [60], [70], [80], [90], [100], [110], [120]], None),
    "R:critsum2": ([[1], [1], [2], [2], [3], [3], [4], [4], [5], [5], [6], [6]], None),
    "R:coef": ([[1], [2], [3]], "{1;2;3}"),
    "R:ets_y": ([[v] for v in (10, 12, 14, 11, 13, 15, 12, 14, 16, 13, 15, 17)], None),
    "R:ets_t": ([[v] for v in range(1, 13)], None),
    "R:ets_t_gap": ([[v] for v in (1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13)], None),
    "R:bins": ([[2], [4]], "{2;4}"),
    "R:freqdata": ([[1], [2], [3], [4], [5], [2.5], ["x"]], None),
    "R:newx": ([[6], [7]], "{6;7}"),
    "R:mode": ([[1], [2], [2], [3], [3], [4]], "{1;2;2;3;3;4}"),
    "R:nomode": ([[1], [2], [3]], "{1;2;3}"),
    # lookup tables (vertical): key | text | number
    "T:num": ([[1, "a", 10], [2, "b", 20], [3, "c", 30], [5, "d", 50], [8, "e", 80]], '{1,"a",10;2,"b",20;3,"c",30;5,"d",50;8,"e",80}'),
    "T:text": ([["kiwi", 1, "k"], ["apple", 2, "a"], ["Banana", 3, "b"], ["사과", 4, "s"], ["a*b", 5, "w"]], None),
    "T:mixed": ([[1, "n1", 1], ["1", "t1", 2], [True, "bt", 3], ["apple", "ap", 4], [3, "n3", 5]], None),
    "T:dup": ([[1, "a", 1], [3, "b", 2], [3, "c", 3], [3, "d", 4], [5, "e", 5]], None),
    "T:desc": ([[9, "a", 1], [7, "b", 2], [5, "c", 3], [3, "d", 4], [1, "e", 5]], None),
    # horizontal tables for HLOOKUP: 3 rows x 5
    "H:num": ([[1, 2, 3, 5, 8], ["a", "b", "c", "d", "e"], [10, 20, 30, 50, 80]], '{1,2,3,5,8;"a","b","c","d","e";10,20,30,50,80}'),
    "H:text": ([["kiwi", "apple", "Banana", "사과", "a*b"], [1, 2, 3, 4, 5], ["k", "a", "b", "s", "w"]], None),
    "H:mixed": ([[1, "1", True, "apple", 3], ["n1", "t1", "bt", "ap", "n3"], [1, 2, 3, 4, 5]], None),
    # lookup vectors
    "V:num": ([[1], [2], [3], [5], [8]], "{1;2;3;5;8}"),
    "V:text": ([["kiwi"], ["apple"], ["Banana"], ["사과"], ["a*b"]], None),
    "V:desc": ([[9], [7], [5], [3], [1]], "{9;7;5;3;1}"),
    "V:mixed": ([[1], ["1"], [True], ["apple"], [3]], None),
    "V:dup": ([[1], [3], [3], [3], [5]], None),
    "V:blank": ([[1], [None], [0], ["es"], [2]], None),
    "Hv:num": ([[1, 2, 3, 5, 8]], "{1,2,3,5,8}"),
    "V:res": ([[10], [20], [30], [50], [80]], "{10;20;30;50;80}"),
    # database: header + 5 rows
    "DB:main": ([["Name", "Age", "Score", "Day"], ["apple", 25, 80, "d:2024-02-29"], ["Banana", 35, 90, "d:2024-03-01"],
                 ["cherry", 45, None, "d:2023-02-28"], ["사과", 30, "x", "d:2025-12-31"], ["apricot", 50, 70, "d:2024-02-29"]], None),
    "C:age": ([["Age"], [">30"]], None),
    "C:name": ([["Name"], ["a*"]], None),
    "C:or": ([["Age"], [">40"], ["<30"]], None),
    "C:and": ([["Age", "Score"], [">20", ">75"]], None),
    "C:blank": ([["Age"], [None]], None),
    "C:exact": ([["Name"], ["=apple"]], None),
    "C:korean": ([["Name"], ["사과"]], None),
    "C:none": ([["Age"], [">100"]], None),
    "C:badhead": ([["없음"], [">1"]], None),
}


class Pool:
    """Scalar and range values of a book. Scalars sit in column A in first-use order; ranges stack in C:H."""

    def __init__(self, date1904):
        self.date1904 = date1904
        self.scalars = {}  # id -> addr
        self.cells = {}  # addr -> spec {"k": n|s|b|e|f|blank, "v": ...}
        self.ranges = {}  # id -> "C3:D5"
        self.next_row = 1
        self.next_range_row = 1

    def value_of(self, vid):
        """Python cell content for a scalar id."""
        kind, _, rest = vid.partition(":")
        if kind == "n":
            return {"k": "n", "v": float(rest)}
        if kind == "d":
            y, m, d = map(int, rest.split("-"))
            return {"k": "n", "v": float(serial(dt(y, m, d), self.date1904))}
        if kind == "s":
            return {"k": "s", "v": rest.replace("\\a", "\x07")}
        if kind == "b":
            return {"k": "b", "v": rest == "TRUE"}
        if kind == "e":
            return {"k": "e", "v": rest}
        if vid == "es":
            return {"k": "f", "v": '=""'}
        if kind == "f":
            return {"k": "f", "v": "=" + rest}
        raise ValueError(vid)

    def scalar(self, vid):
        if vid == "blank":
            vid = "blank"
        if vid not in self.scalars:
            addr = f"A{self.next_row}"
            self.next_row += 1
            self.scalars[vid] = addr
            if vid != "blank":
                self.cells[addr] = self.value_of(vid)
        return self.scalars[vid]

    def range(self, rid):
        if rid not in self.ranges:
            rows = RANGES[rid][0]
            h, w = len(rows), max(len(r) for r in rows)
            top = self.next_range_row
            self.next_range_row += h + 1
            for i, row in enumerate(rows):
                for j, v in enumerate(row):
                    addr = f"{col_name(3 + j)}{top + i}"
                    if v is None:
                        continue
                    if isinstance(v, bool):
                        spec = {"k": "b", "v": v}
                    elif isinstance(v, (int, float)):
                        spec = {"k": "n", "v": float(v)}
                    elif v.startswith("#"):
                        spec = {"k": "e", "v": v}
                    elif v.startswith("d:"):
                        spec = self.value_of(v)
                    elif v == "es":
                        spec = {"k": "f", "v": '=""'}
                    else:
                        spec = {"k": "s", "v": v}
                    self.cells[addr] = spec
            end = f"{col_name(2 + w)}{top + h - 1}"
            self.ranges[rid] = f"{col_name(3)}{top}" + (":" + end if (h, w) != (1, 1) else "")
        return self.ranges[rid]

    def layout(self):
        """Fix the pool layout so every book of a date system has the same input cells."""
        for vid in sorted(ALL_SCALARS):
            self.scalar(vid)
        for rid in RANGES:
            self.range(rid)
        self.scalar("blank")


def col_name(n):
    s = ""
    while n:
        n, r = divmod(n - 1, 26)
        s = chr(65 + r) + s
    return s


def col_num(name):
    n = 0
    for ch in name:
        n = n * 26 + ord(ch) - 64
    return n


# ---------------------------------------------------------------- kinds

# kind -> (base, sweep pool). Ids: n:<number> d:<y-m-d> s:<text> b:TRUE/FALSE e:<error> es ("" from a formula)
# blank, omit (empty argument), f:<formula> (formula cell), R:/T:/H:/V:/DB:/C: (ranges), L:<array literal>, raw:<fragment>.
K = {
    "num": ("n:2.5", ["n:-2.5", "n:0", "n:0.5", "n:-0.5", "n:1", "n:10", "n:1E10", "n:1E-7", "n:1E300", "n:7.123456789"]),
    "unit": ("n:0.5", ["n:-0.5", "n:0", "n:1", "n:-1", "n:0.999", "n:1.5", "n:-1.5"]),
    "ge1": ("n:2", ["n:1", "n:0.5", "n:10", "n:1E10", "n:-2"]),
    "gt1": ("n:2", ["n:-2", "n:1", "n:-1", "n:0.5", "n:10"]),
    "pos": ("n:2.5", ["n:0.5", "n:1", "n:0", "n:-1", "n:100", "n:1E-7", "n:1E10"]),
    "int": ("n:2", ["n:0", "n:1", "n:-1", "n:1.9", "n:-1.9", "n:3", "n:10", "n:15", "n:-15"]),
    "idx": ("n:2", ["n:1", "n:3", "n:0", "n:-1", "n:1.9", "n:6", "n:100"]),
    "cnt": ("n:8", ["n:0", "n:1", "n:3", "n:2.5", "n:-1", "n:170", "n:171"]),
    "kk": ("n:3", ["n:0", "n:8", "n:9", "n:2.9", "n:-1"]),
    "fact": ("n:5", ["n:0", "n:1", "n:2.5", "n:-1", "n:170", "n:171", "n:20"]),
    "rate": ("n:0.05", ["n:0", "n:-0.05", "n:0.1", "n:1", "n:-1", "n:-2"]),
    "prob": ("n:0.25", ["n:0", "n:1", "n:0.5", "n:0.999", "n:1.5", "n:-0.1", "n:1E-7"]),
    "nper": ("n:10", ["n:1", "n:0", "n:12", "n:360", "n:-1", "n:2.5"]),
    "per": ("n:2", ["n:1", "n:10", "n:0", "n:11", "n:1.5"]),
    "money": ("n:-1000", ["n:1000", "n:0", "n:-100", "n:100"]),
    "pmt": ("n:-100", ["n:100", "n:0", "n:-1000"]),
    "fv": ("n:0", ["n:1000", "n:-500", "omit"]),
    "type01": ("n:0", ["n:1", "n:2", "n:-1", "n:0.5"]),
    "cost": ("n:2400", ["n:0", "n:-100", "n:300", "n:1E10"]),
    "salvage": ("n:300", ["n:0", "n:2400", "n:3000", "n:-1"]),
    "life": ("n:10", ["n:1", "n:0", "n:2.5", "n:-1", "n:100"]),
    "period": ("n:2", ["n:1", "n:10", "n:0", "n:11", "n:1.5", "n:-1"]),
    "month": ("n:7", ["n:12", "n:1", "n:0", "n:13", "n:6.5"]),
    "factor": ("n:2", ["n:1", "n:1.5", "n:0", "n:-1", "n:3"]),
    "sd": ("n:1.5", ["n:0", "n:-1", "n:1", "n:1E-7", "n:100"]),
    "mean": ("n:0", ["n:2.5", "n:-1", "n:1E10"]),
    "x": ("n:1.5", ["n:0", "n:-1", "n:0.5", "n:3", "n:10", "n:-10", "n:1E-7"]),
    "xpos": ("n:1.5", ["n:0", "n:-1", "n:0.5", "n:3", "n:10", "n:100"]),
    "df": ("n:5", ["n:1", "n:0", "n:0.5", "n:2.5", "n:1E10", "n:-1"]),
    "shape": ("n:2", ["n:0.5", "n:0", "n:-1", "n:1", "n:10"]),
    "cum": ("b:TRUE", ["b:FALSE", "n:1", "n:0", "n:2"]),
    "bool": ("b:TRUE", ["b:FALSE", "n:1", "n:0", "n:-2.5"]),
    "any": ("n:2.5", ["s:abc", "b:TRUE", "b:FALSE", "blank", "e:#N/A", "e:#DIV/0!", "es", "n:0", "s:12", "e:#VALUE!", "R:num", "L:{1,2;3,4}"]),
    "txt": ("s:abc", ["s:ABC def", "s:한글", "es", "s:12", "s:  a  b  ", "s:가나다라마", "s:ＡＢ漢字", "s:a\\ab", "s:A😃B"]),
    "chars": ("s:b", ["s:B", "es", "s:한", "s:z", "s:?", "s:*", "s:~?", "s: "]),
    "start": ("n:1", ["n:2", "n:0", "n:-1", "n:3.9", "n:100", "n:4"]),
    "nchars": ("n:2", ["n:0", "n:1", "n:-1", "n:1.9", "n:100", "n:1E10"]),
    "code": ("n:65", ["n:1", "n:255", "n:256", "n:0", "n:128", "n:44032", "n:65.9", "n:-1", "n:166"]),
    "ucode": ("n:44032", ["n:65", "n:1", "n:0", "n:1114111", "n:1114112", "n:55296", "n:128512", "n:65.9"]),
    "d": ("d:2024-02-29", ["d:2024-03-01", "d:2023-02-28", "d:2025-12-31", "n:60", "n:59", "n:61", "n:1", "n:0", "n:-1",
                           "d:9999-12-31", "n:2958466", "d:2000-01-01", "n:45351.75"]),
    "dS": ("d:2024-02-29", ["d:2024-03-01", "d:2024-02-28", "d:2023-12-31", "n:60", "n:0", "d:2029-08-31", "n:45351.75"]),
    "dM": ("d:2029-08-31", ["d:2027-02-28", "d:2024-08-31", "d:2024-02-29", "d:2034-02-28", "n:2958465", "n:47361.5"]),
    "dI": ("d:2023-12-15", ["d:2023-08-31", "d:2024-02-29", "n:0", "d:2024-03-01"]),
    "dF": ("d:2024-08-31", ["d:2024-03-31", "d:2024-02-29", "d:2029-08-31", "d:2025-02-28"]),
    "dL": ("d:2024-01-31", ["d:2024-02-29", "d:2023-07-31", "d:2024-02-28"]),
    "dM2": ("d:2024-06-30", ["d:2024-08-31", "d:2024-02-29", "d:2024-03-31"]),
    "dMt": ("d:2024-08-31", ["d:2025-02-28", "d:2025-03-01", "d:2024-02-29", "d:2024-03-01"]),
    "months": ("n:1", ["n:0", "n:-1", "n:12", "n:-13", "n:1.9", "n:-1.9", "n:1200"]),
    "days": ("n:5", ["n:0", "n:-5", "n:1", "n:250", "n:1.9", "n:-1.9"]),
    "tm": ("n:0.75", ["n:0", "n:0.5", "n:0.999988426", "n:1.25", "n:-0.25", "n:45351.75", "n:0.0000115740740740741", "s:12:30"]),
    "hh": ("n:12", ["n:0", "n:23", "n:24", "n:25", "n:-1", "n:1.9", "n:32768"]),
    "mi": ("n:30", ["n:0", "n:59", "n:60", "n:-1", "n:1.9", "n:1440"]),
    "yy": ("n:2024", ["n:1900", "n:1899", "n:0", "n:1904", "n:9999", "n:10000", "n:99", "n:-1", "n:2024.9"]),
    "mo": ("n:2", ["n:1", "n:12", "n:0", "n:13", "n:-1", "n:14", "n:2.9"]),
    "dd": ("n:29", ["n:1", "n:0", "n:31", "n:32", "n:-1", "n:60", "n:29.9"]),
    "freq": ("n:2", ["n:1", "n:4", "n:3", "n:2.9", "n:0"]),
    "basis": ("n:0", ["n:1", "n:2", "n:3", "n:4", "n:5", "n:-1", "n:1.9"]),
    "wdrt": ("n:1", ["n:2", "n:3", "n:11", "n:12", "n:17", "n:0", "n:4", "n:1.9"]),
    "wnrt": ("n:1", ["n:2", "n:11", "n:17", "n:21", "n:3", "n:0"]),
    "wkend": ("n:1", ["n:2", "n:7", "n:11", "n:17", "n:0", "n:8", "s:0000011", "s:1111111", "s:0000000", "s:000001"]),
    "hol": ("R:hol", ["R:blank", "d:2024-03-01", "R:mixed", "L:{45352,45355}"]),
    "datetext": ("s:2024-02-29", ["s:2024/2/29", "s:1900-02-29", "s:29-Feb-2024", "s:2024년 2월 29일", "s:2/29", "s:abc", "es",
                                  "s:9999-12-31", "s:10000-01-01", "s:2024-02-30", "s:1900-01-01"]),
    "timetext": ("s:12:30", ["s:23:59:59", "s:24:00", "s:12:30 PM", "s:오후 3:00", "s:2024-02-29 12:30", "s:abc", "es", "s:25:00",
                             "s:0:00:00.5"]),
    "difunit": ("s:Y", ["s:M", "s:D", "s:MD", "s:YM", "s:YD", "s:y", "s:x"]),
    "sig": ("n:2", ["n:1", "n:0.5", "n:0", "n:-2", "n:-0.5", "n:3"]),
    "mode01": ("n:0", ["n:1", "n:-1"]),
    "bin": ("s:1010", ["s:0", "s:1111111111", "s:11111111111", "s:102", "n:1010", "es", "s:1000000000", "s:0111111111"]),
    "hex": ("s:FF", ["s:0", "s:ff", "s:FFFFFFFFFF", "s:8000000000", "s:7FFFFFFFFF", "s:G1", "n:255", "es", "s:FFFFFFFFFFF"]),
    "oct": ("s:777", ["s:0", "s:7777777777", "s:4000000000", "s:3777777777", "s:8", "n:17", "es"]),
    "dec": ("n:10", ["n:0", "n:-1", "n:511", "n:-512", "n:512", "n:1.9", "n:-1.9", "n:549755813887", "n:-549755813888",
                     "n:536870911"]),
    "places": ("n:4", ["n:0", "n:1", "n:10", "n:11", "n:-1", "n:2.9", "omit"]),
    "nonneg": ("n:5", ["n:0", "n:3", "n:-1", "n:1.5", "n:281474976710655", "n:281474976710656"]),
    "shift": ("n:4", ["n:0", "n:-2", "n:53", "n:54", "n:1.9"]),
    "radix": ("n:16", ["n:2", "n:36", "n:1", "n:37", "n:10", "n:16.9"]),
    "minlen": ("n:4", ["n:0", "n:255", "n:256", "n:-1", "omit"]),
    "basetxt": ("s:ff", ["s:FF", "s:0", "s:zz", "s:1010", "es", "s:g", "n:11"]),
    "cx": ("s:3+4i", ["s:1-2j", "s:i", "s:-i", "s:0", "s:-2.5", "n:5", "s:abc", "es", "s:1E2+3i", "s:+i", "s:3+4j"]),
    "cx2": ("s:1-2i", ["s:0", "s:i", "n:2", "s:2+0i"]),
    "suffix": ("s:i", ["s:j", "s:I", "es", "s:k"]),
    "roman": ("s:MCMXCIV", ["s:iv", "s:MMMM", "s:IIII", "es", "s:abc", "s:-X", "s:  XL  ", "s:MMMCMXCIX"]),
    "romanform": ("n:0", ["n:1", "n:2", "n:3", "n:4", "n:5", "b:TRUE", "b:FALSE"]),
    "romannum": ("n:1994", ["n:0", "n:1", "n:3999", "n:4000", "n:-1", "n:499", "n:2.9"]),
    "crit": ("s:>2", ["n:2", "s:x*", "s:<>x", "s:=", "es", "s:>=2.5", "s:?", "s:~*", "b:TRUE", "s:<>", "s:2", "s:=x", "s:>x",
                      "s:<2", "blank", "s:X"]),
    "R": ("R:num", ["R:sorted", "R:mixed", "R:err", "R:blank", "R:bool", "R:text", "R:2d", "L:{3;1;4;1.5;9}",
                    "L:{1,2;3,4}", "n:2.5", "s:12"]),
    "Ry": ("R:y", ["R:mixed5", "R:err5", "R:const5", "L:{2;4;5;4;5}", "R:x3"]),
    "Rx": ("R:x", ["R:mixed5", "R:const5", "R:x3", "L:{1;2;3;4;5}", "R:pos5"]),
    "Rpos": ("R:pos5", ["R:num", "R:mixed", "R:err", "R:blank", "R:sorted", "L:{2;8;4;16;1}", "n:2.5", "s:12", "R:y"]),
    "M": ("R:m2", ["R:m3", "R:m23", "R:sing", "L:{1,2;3,4}", "R:m2mixed", "n:2.5", "R:blank"]),
    "M2": ("R:m2", ["R:m32", "R:m23", "L:{1,2;3,4}", "n:2", "R:m2mixed"]),
    "k": ("n:2", ["n:1", "n:5", "n:0", "n:6", "n:1.5", "n:-1"]),
    "pct": ("n:0.25", ["n:0", "n:1", "n:0.5", "n:0.1", "n:-0.1", "n:1.5", "n:0.9"]),
    "quart": ("n:1", ["n:0", "n:2", "n:3", "n:4", "n:5", "n:1.5", "n:-1"]),
    "order": ("n:0", ["n:1", "n:-1", "n:2"]),
    "fnum": ("n:9", ["n:%d" % i for i in list(range(1, 12)) + list(range(101, 112)) if i != 9] + ["n:0", "n:12"]),
    "aggf": ("n:9", ["n:%d" % i for i in range(1, 20) if i != 9] + ["n:0", "n:20"]),
    "aggo": ("n:6", ["n:%d" % i for i in range(0, 9) if i != 6]),
    "aggk": ("n:2", ["n:0.25", "n:1", "n:0", "n:6"]),
    "lk": ("n:3", ["n:4", "n:0", "n:9", "n:2.5", "s:apple", "s:APPLE", "s:a*", "s:?pple", "s:~*", "s:사과", "b:TRUE", "s:3",
                   "blank", "e:#N/A", "s:1", "s:a~*b"]),
    "tbl": ("T:num", ["T:text", "T:mixed", "T:dup", "T:desc", "L:{1,\"a\",10;2,\"b\",20;3,\"c\",30;5,\"d\",50;8,\"e\",80}"]),
    "htbl": ("H:num", ["H:text", "H:mixed"]),
    "col": ("n:2", ["n:1", "n:3", "n:0", "n:4", "n:1.9", "s:2"]),
    "rl": ("b:FALSE", ["b:TRUE", "n:0", "n:1", "omit"]),
    "mt": ("n:0", ["n:1", "n:-1", "n:2", "n:-2", "n:0.5"]),
    "vec": ("V:num", ["V:text", "V:desc", "V:mixed", "V:dup", "Hv:num", "V:blank", "L:{1;2;3;5;8}"]),
    "res": ("V:res", ["R:text", "Hv:num", "L:{10;20;30;50;80}"]),
    "cash": ("R:cash", ["R:cashpos", "R:casherr", "R:mixed", "L:{-100;30;40;50}"]),
    "guess": ("n:0.1", ["n:0", "n:-0.5", "n:-1", "n:10", "omit"]),
    "cdates": ("R:cashdates", ["R:cashdates2", "R:cashdates3", "R:mixed"]),
    "sched": ("R:sched", ["L:{0.05,0.06}", "R:mixed", "R:blank", "n:0.1"]),
    "db": ("DB:main", ["R:text"]),
    "field": ("s:Score", ["s:score", "n:3", "n:2", "n:0", "n:5", "s:없음", "s:Name", "es", "n:2.5"]),
    "dbcrit": ("C:age", ["C:name", "C:or", "C:and", "C:blank", "C:exact", "C:korean", "C:none", "C:badhead"]),
    "xml": ("s:<a><b>1</b><b>2</b></a>", ["s:<a>x</a>", "s:abc", "es", "s:<a><b>가</b></a>", "s:<a><b>2.5</b></a>"]),
    "xpath": ("s://b", ["s:/a", "s://c", "s:abc", "es", "s://b[2]", "s:/a/b[1]"]),
    "fmt": ("s:0.00", ["s:#,##0", "s:yyyy-mm-dd", "s:0%", "s:[h]:mm", "s:dddd", "s:@", "s:0.0E+00", "s:\"$\"#,##0", "es",
                       "s:General", "s:yyyy\"년\" m\"월\" d\"일\"", "s:# ?/?", "s:[$-ko-KR]aaaa", "s:00000", "s:mmm", "s:;;;"]),
    "numtext": ("s:12", ["s:1,234.5", "s:12%", "s:$12", "s:₩1,000", "s:(12)", "s:1E3", "s:12:30", "s:2024-02-29", "s:abc", "es",
                         "s: 12 ", "s:１２", "s:-0", "s:1 1/2", "s:TRUE"]),
    "decsep": ("s:.", ["s:,", "es", "s:ab"]),
    "grpsep": ("s:,", ["s:.", "es", "s: "]),
    "link": ("s:http://example.com", ["s:abc", "es", "s:#Main!A1"]),
    "cellinfo": ("s:row", ["s:col", "s:address", "s:contents", "s:type", "s:prefix", "s:protect", "s:width", "s:format",
                           "s:color", "s:parentheses", "s:abc", "s:ROW"]),
    "ref": ("n:2.5", ["s:abc", "blank", "f:1+1", "es", "b:TRUE", "e:#N/A", "R:num", "n:45351", "s:12"]),
    "reftext": ("s:A1", ["s:R1C1", "s:Main!A2", "s:A1:A3", "s:ZZ1", "s:abc", "es", "s:$A$1", "s:a1", "s:XFD1048576",
                         "s:XFE1"]),
    "a1": ("b:TRUE", ["b:FALSE", "n:0", "omit"]),
    "area": ("raw:A1", ["raw:A1:B2", "raw:(A1,B2)", "raw:(A1:A2,C1:C3,E5)", "raw:A1:C3 B2:D4"]),
    "cellref": ("raw:C3", ["raw:B2:D4", "raw:AB10", "raw:XFD1", "raw:A1048576"]),
    "absnum": ("n:1", ["n:2", "n:3", "n:4", "n:0", "n:5"]),
    "sheettxt": ("s:Main", ["s:Other Sheet", "es", "s:시트1"]),
    "rows": ("n:1", ["n:0", "n:-1", "n:2", "n:10", "n:1.9"]),
    "hw": ("n:1", ["n:2", "n:0", "n:-1", "omit"]),
    "subst": ("s:b", ["s:B", "es", "s:bc", "s:z", "s:한"]),
    "newtxt": ("s:X", ["es", "s:한글", "n:12"]),
    "inst": ("n:1", ["n:2", "n:0", "n:-1", "n:1.9"]),
    "rept": ("n:3", ["n:0", "n:1", "n:-1", "n:2.9", "n:32767", "n:32768"]),
    "conf": ("n:0.95", ["n:0", "n:1", "n:0.5", "n:2"]),
    "seas": ("n:1", ["n:0", "n:4", "n:-1", "n:8761", "omit"]),
    "compl": ("n:1", ["n:0", "n:2", "omit"]),
    "agg7": ("n:1", ["n:2", "n:3", "n:4", "n:5", "n:6", "n:7", "n:0", "n:8"]),
    "etsstat": ("n:1", ["n:2", "n:3", "n:4", "n:5", "n:6", "n:7", "n:8", "n:0", "n:9"]),
    "tails": ("n:2", ["n:1", "n:0", "n:3", "n:1.9"]),
    "ttype": ("n:1", ["n:2", "n:3", "n:0", "n:4"]),
    "unitf": ("s:m", ["s:ft", "s:kg", "s:C", "s:hr", "s:km", "s:mi", "s:lbm", "s:xx", "es", "s:M", "s:cm", "s:in"]),
    "unitt": ("s:ft", ["s:m", "s:in", "s:F", "s:K", "s:sec", "s:yd", "s:g", "s:xx", "es", "s:mm"]),
    "info": ("raw:\"system\"", ["raw:\"recalc\"", "raw:\"abc\"", "raw:\"origin\""]),
    "cubetxt": ("s:Conn", ["s:abc", "es"]),
    "frac": ("n:16", ["n:1", "n:0", "n:-16", "n:8", "n:2.5", "n:100"]),
    "dollar": ("n:1.125", ["n:1.02", "n:-1.125", "n:0", "n:1.5", "n:1.0625", "n:100.5"]),
    "rnd": ("n:2.5", ["n:-2.5", "n:0.5", "n:1.005", "n:2.675", "n:-0.5", "n:1234.5678", "n:1E15", "n:0.285", "n:-1.45"]),
    "mult": ("n:3", ["n:-3", "n:0", "n:0.5", "n:2.5", "n:1E-7"]),
    "pr": ("n:98", ["n:100", "n:0", "n:-1", "n:120"]),
    "redemp": ("n:100", ["n:105", "n:0", "n:-1"]),
    "yld": ("n:0.06", ["n:0", "n:-0.06", "n:1", "n:0.5"]),
    "cpn": ("n:0.05", ["n:0", "n:-0.05", "n:1"]),
    "disc": ("n:0.05", ["n:0", "n:-0.05", "n:1", "n:0.5"]),
    "invest": ("n:1000", ["n:0", "n:-1000", "n:1E10"]),
    "npery": ("n:12", ["n:1", "n:0", "n:0.5", "n:4.9", "n:-1"]),
    "arg2": ("n:2", ["n:0", "n:-2", "n:0.5", "n:3", "n:-0.5", "n:1E10"]),
    "small": ("n:2", ["n:0", "n:1", "n:0.5", "n:3", "n:-1", "n:200"]),
    "pmode": ("n:1", ["n:0", "n:2", "n:-1"]),
}

# Cross-kind replacements for scalar arguments: (value, sources).
CROSS = [("s:abc", ("lit", "ref")), ("s:12", ("lit", "ref")), ("b:TRUE", ("lit", "ref")), ("blank", ("ref",)),
         ("es", ("lit", "ref")), ("e:#DIV/0!", ("lit",))]
CROSS_RANGE = [("n:2.5", ("lit",)), ("s:12", ("lit", "ref"))]
RANGE_KINDS = {"R", "Ry", "Rx", "Rpos", "M", "M2", "tbl", "htbl", "vec", "res", "cash", "cdates", "sched", "db", "dbcrit",
               "hol"}
REF_ONLY_KINDS = {"ref"}
DATE_KINDS = {"d", "dS", "dM", "dI", "dF", "dL", "dM2", "dMt", "hol", "cdates", "tm", "datetext", "timetext"}

# Signatures: tokens are kinds; "?" optional, "*" repeatable. "cross:i,j" fully crosses those argument pools.
# "fixed:" lists literal formulas instead of generating. "array:RxC" adds CSE blocks of that size.
SIGS = {
    "ABS": "num", "ACCRINT": "dI dF dS rate redemp freq basis? bool?", "ACCRINTM": "dI dS rate redemp basis?",
    "ACOS": "unit", "ACOSH": "ge1", "ACOT": "num", "ACOTH": "gt1",
    "AGGREGATE": "aggf aggo R aggk?", "ADDRESS": "idx idx absnum? a1? sheettxt?",
    "AMORDEGRC": "cost dS dF salvage period rate basis?", "AMORLINC": "cost dS dF salvage period rate basis?",
    "AND": "bool*", "ARABIC": "roman", "AREAS": "area", "ARRAYTOTEXT": "R", "ASC": "txt",
    "ASIN": "unit", "ASINH": "num", "ATAN": "num", "ATAN2": "num arg2", "ATANH": "unit",
    "AVEDEV": "R*", "AVERAGE": "R*", "AVERAGEA": "R*", "AVERAGEIF": "crR crit crR?", "AVERAGEIFS": "crS crR crit",
    "BAHTTEXT": "rnd", "BASE": "nonneg radix minlen?",
    "BESSELI": "x small", "BESSELJ": "x small", "BESSELK": "xpos small", "BESSELY": "xpos small",
    "BETADIST": "prob shape shape num? num?", "BETA.DIST": "prob shape shape cum num? num?",
    "BETAINV": "prob shape shape num? num?", "BETA.INV": "prob shape shape num? num?",
    "BIN2DEC": "bin", "BIN2HEX": "bin places?", "BIN2OCT": "bin places?",
    "BINOMDIST": "kk cnt prob cum", "BINOM.DIST": "kk cnt prob cum", "BINOM.DIST.RANGE": "cnt prob kk kk?",
    "BINOM.INV": "cnt prob prob", "BITAND": "nonneg nonneg", "BITLSHIFT": "nonneg shift", "BITOR": "nonneg nonneg",
    "BITRSHIFT": "nonneg shift", "BITXOR": "nonneg nonneg", "BYCOL": "R", "BYROW": "R",
    "CALL": "fixed:CALL(\"DLTNoSuchLib.dll\",\"DLTNoSuchProc\",\"J\")",
    "CEILING": "num sig", "CEILING.MATH": "num sig? mode01?", "CEILING.PRECISE": "num sig?",
    "CELL": "cellinfo ref", "CHAR": "code", "CHIDIST": "xpos df", "CHIINV": "prob df", "CHITEST": "M M",
    "CHISQ.DIST": "xpos df cum", "CHISQ.DIST.RT": "xpos df", "CHISQ.INV": "prob df", "CHISQ.INV.RT": "prob df",
    "CHISQ.TEST": "M M", "CHOOSE": "idx any any*", "CHOOSECOLS": "M idx", "CHOOSEROWS": "M idx", "CLEAN": "txt",
    "CODE": "txt", "COLUMN": "cellref?", "COLUMNS": "R", "COMBIN": "cnt kk", "COMBINA": "cnt kk",
    "COMPLEX": "num num suffix?", "CONCAT": "txt*", "CONCATENATE": "txt*", "CONFIDENCE": "prob sd cnt",
    "CONFIDENCE.NORM": "prob sd cnt", "CONFIDENCE.T": "prob sd cnt", "CONVERT": "num unitf unitt cross:1,2",
    "CORREL": "Ry Rx", "COS": "num", "COSH": "num", "COT": "num", "COTH": "num", "COUNT": "R*", "COUNTA": "R*",
    "COUNTBLANK": "R", "COUNTIF": "crR crit", "COUNTIFS": "crR crit",
    "COUPDAYBS": "dS dM freq basis?", "COUPDAYS": "dS dM freq basis?", "COUPDAYSNC": "dS dM freq basis?",
    "COUPNCD": "dS dM freq basis?", "COUPNUM": "dS dM freq basis?", "COUPPCD": "dS dM freq basis?",
    "COVAR": "Ry Rx", "COVARIANCE.P": "Ry Rx", "COVARIANCE.S": "Ry Rx", "CRITBINOM": "cnt prob prob",
    "CSC": "num", "CSCH": "num",
    "CUBEKPIMEMBER": "cubetxt cubetxt idx", "CUBEMEMBER": "cubetxt cubetxt", "CUBEMEMBERPROPERTY": "cubetxt cubetxt cubetxt",
    "CUBERANKEDMEMBER": "cubetxt cubetxt idx", "CUBESET": "cubetxt cubetxt", "CUBESETCOUNT": "cubetxt",
    "CUBEVALUE": "cubetxt cubetxt?",
    "CUMIPMT": "rate nper money period period type01", "CUMPRINC": "rate nper money period period type01",
    "DATE": "yy mo dd", "DATEDIF": "dS dM difunit", "DATEVALUE": "datetext", "DAVERAGE": "db field dbcrit cross:1,2",
    "DAY": "d", "DAYS": "dM dS", "DAYS360": "dS dM bool?", "DB": "cost salvage life period month?", "DBCS": "txt",
    "DCOUNT": "db field dbcrit cross:1,2", "DCOUNTA": "db field dbcrit cross:1,2", "DDB": "cost salvage life period factor?",
    "DEC2BIN": "dec places?", "DEC2HEX": "dec places?", "DEC2OCT": "dec places?", "DECIMAL": "basetxt radix",
    "DEGREES": "num", "DELTA": "num num?", "DETECTLANGUAGE": "txt", "DEVSQ": "R*", "DGET": "db field dbcrit cross:1,2",
    "DISC": "dS dM pr redemp basis?", "DMAX": "db field dbcrit cross:1,2", "DMIN": "db field dbcrit cross:1,2",
    "DOLLAR": "rnd int?", "DOLLARDE": "dollar frac", "DOLLARFR": "dollar frac",
    "DPRODUCT": "db field dbcrit cross:1,2", "DROP": "M idx", "DSTDEV": "db field dbcrit cross:1,2",
    "DSTDEVP": "db field dbcrit cross:1,2", "DSUM": "db field dbcrit cross:1,2",
    "DURATION": "dS dM cpn yld freq basis?", "DVAR": "db field dbcrit cross:1,2", "DVARP": "db field dbcrit cross:1,2",
    "EDATE": "d months", "EFFECT": "rate npery", "ENCODEURL": "txt", "ENTITY": "txt", "EOMONTH": "d months",
    "ERF": "x x?", "ERF.PRECISE": "x", "ERFC": "x", "ERFC.PRECISE": "x", "ERROR.TYPE": "any",
    "EUROCONVERT": "num txt txt", "EVEN": "num", "EXACT": "txt txt", "EXP": "num", "EXPAND": "M idx",
    "EXPON.DIST": "x pos cum", "EXPONDIST": "x pos cum", "FACT": "fact", "FACTDOUBLE": "fact", "FALSE": "",
    "F.DIST": "xpos df df cum", "FDIST": "xpos df df", "F.DIST.RT": "xpos df df", "FIELDVALUE": "txt txt",
    "FILTER": "R R", "FILTERXML": "xml xpath", "FIND": "chars txt start?", "FINDB": "chars txt start?",
    "F.INV": "prob df df", "F.INV.RT": "prob df df", "FINV": "prob df df", "FISHER": "unit", "FISHERINV": "num",
    "FIXED": "rnd int? bool?", "FLOOR": "num sig", "FLOOR.MATH": "num sig? mode01?", "FLOOR.PRECISE": "num sig?",
    "FORECAST": "x Ry Rx", "FORECAST.ETS": "etsx etsy etst seas? compl? agg7?",
    "FORECAST.ETS.CONFINT": "etsx etsy etst conf? seas? compl? agg7?", "FORECAST.ETS.SEASONALITY": "etsy etst compl? agg7?",
    "FORECAST.ETS.STAT": "etsy etst etsstat seas? compl? agg7?", "FORECAST.LINEAR": "x Ry Rx",
    "FORMATNUMBER": "num txt", "FORMULATEXT": "ref", "FREQUENCY": "freqdata bins array:3x1", "F.TEST": "Ry Rx",
    "FTEST": "Ry Rx", "FV": "rate nper pmt fv? type01?", "FVSCHEDULE": "money sched",
    "GAMMA": "num", "GAMMA.DIST": "xpos shape shape cum", "GAMMADIST": "xpos shape shape cum", "GAMMA.INV": "prob shape shape",
    "GAMMAINV": "prob shape shape", "GAMMALN": "pos", "GAMMALN.PRECISE": "pos", "GAUSS": "x", "GCD": "nonneg*",
    "GEOMEAN": "Rpos*", "GESTEP": "num num?",
    "GETPIVOTDATA": "fixed:GETPIVOTDATA(\"Age\",A1);GETPIVOTDATA(\"x\",C1:D4)", "GROUPBY": "R R R",
    "GROWTH": "Ry Rx? newx? bool? array:2x1", "HARMEAN": "Rpos*",
    "HEX2BIN": "hex places?", "HEX2DEC": "hex", "HEX2OCT": "hex places?",
    "HLOOKUP": "lk htbl col rl? cross:0,1,3", "HOUR": "tm", "HSTACK": "R R",
    "HYPERLINK": "link txt?", "HYPGEOM.DIST": "small cnt kk cnt cum", "HYPGEOMDIST": "small cnt kk cnt",
    "IF": "bool any any?", "IFERROR": "any any", "IFNA": "any any", "IFS": "bool any bool any",
    "IMABS": "cx", "IMAGE": "txt", "IMAGINARY": "cx", "IMARGUMENT": "cx", "IMCONJUGATE": "cx", "IMCOS": "cx",
    "IMCOSH": "cx", "IMCOT": "cx", "IMCSC": "cx", "IMCSCH": "cx", "IMDIV": "cx cx2", "IMEXP": "cx", "IMLN": "cx",
    "IMLOG10": "cx", "IMLOG2": "cx", "IMPOWER": "cx arg2", "IMPRODUCT": "cx cx2*", "IMREAL": "cx", "IMSEC": "cx",
    "IMSECH": "cx", "IMSIN": "cx", "IMSINH": "cx", "IMSQRT": "cx", "IMSUB": "cx cx2", "IMSUM": "cx cx2*", "IMTAN": "cx",
    "INDEX": "tbl idx col?", "INDIRECT": "reftext a1?", "INFO": "info", "INT": "num", "INTERCEPT": "Ry Rx",
    "INTRATE": "dS dM invest invest basis?", "IPMT": "rate per nper money fv? type01?", "IRR": "cash guess?",
    "ISBLANK": "any", "ISERR": "any", "ISERROR": "any", "ISEVEN": "num", "ISFORMULA": "ref", "ISLOGICAL": "any",
    "ISNA": "any", "ISNONTEXT": "any", "ISNUMBER": "any", "ISODD": "num", "ISOMITTED": "any", "ISREF": "any",
    "ISTEXT": "any", "ISO.CEILING": "num sig?", "ISOWEEKNUM": "d", "ISPMT": "rate per nper money", "JIS": "txt",
    "KURT": "R*", "LAMBDA": "R", "LARGE": "R k", "LCM": "nonneg*", "LEFT": "txt nchars?", "LEFTB": "txt nchars?",
    "LEN": "txt", "LENB": "txt", "LET": "R", "LINEST": "Ry Rx? bool? bool? array:5x2", "LN": "pos", "LOG": "pos pos?",
    "LOG10": "pos", "LOGEST": "Ry Rx? bool? bool? array:5x2", "LOGINV": "prob mean sd", "LOGNORM.DIST": "xpos mean sd cum",
    "LOGNORMDIST": "xpos mean sd", "LOGNORM.INV": "prob mean sd", "LOOKUP": "lk vec res? cross:0,1",
    "LOWER": "txt", "MAKEARRAY": "R", "MAP": "R", "MATCH": "lk vec mt? cross:0,1,2", "MAX": "R*", "MAXA": "R*",
    "MAXIFS": "crS crR crit", "MDETERM": "M", "MDURATION": "dS dM cpn yld freq basis?", "MEDIAN": "R*",
    "MID": "txt start nchars", "MIDB": "txt start nchars", "MIN": "R*", "MINIFS": "crS crR crit", "MINA": "R*",
    "MINUTE": "tm", "MINVERSE": "M array:2x2", "MIRR": "cash rate rate", "MMULT": "M M2 array:2x2", "MOD": "num arg2",
    "MODE": "modeR*", "MODE.MULT": "modeR* array:3x1", "MODE.SNGL": "modeR*", "MONTH": "d", "MROUND": "num mult",
    "MULTINOMIAL": "fact*", "MUNIT": "idx array:3x3", "N": "any", "NA": "", "NEGBINOM.DIST": "kk cnt prob cum",
    "NEGBINOMDIST": "kk cnt prob", "NETWORKDAYS": "dS dM hol?", "NETWORKDAYS.INTL": "dS dM wkend? hol?",
    "NOMINAL": "rate npery", "NORM.DIST": "x mean sd cum", "NORMDIST": "x mean sd cum", "NORMINV": "prob mean sd",
    "NORM.INV": "prob mean sd", "NORM.S.DIST": "x cum", "NORMSDIST": "x", "NORM.S.INV": "prob", "NORMSINV": "prob",
    "NOT": "bool", "NOW": "fixed:NOW()-NOW();INT(NOW())=TODAY();NOW()>45000;ISNUMBER(NOW())",
    "NPER": "rate pmt money fv? type01?", "NPV": "rate cash", "NUMBERVALUE": "numtext decsep? grpsep?",
    "OCT2BIN": "oct places?", "OCT2DEC": "oct", "OCT2HEX": "oct places?", "ODD": "num",
    "ODDFPRICE": "dS dM dI dF cpn yld redemp freq basis?", "ODDFYIELD": "dS dM dI dF cpn pr redemp freq basis?",
    "ODDLPRICE": "dS dM2 dL cpn yld redemp freq basis?", "ODDLYIELD": "dS dM2 dL cpn pr redemp freq basis?",
    "OFFSET": "cellref rows rows hw? hw?", "OR": "bool*", "PDURATION": "rate money money", "PEARSON": "Ry Rx",
    "PERCENTILE.EXC": "R pct", "PERCENTILE.INC": "R pct", "PERCENTILE": "R pct", "PERCENTOF": "R R",
    "PERCENTRANK.EXC": "R x idx?", "PERCENTRANK.INC": "R x idx?", "PERCENTRANK": "R x idx?",
    "PERMUT": "cnt kk", "PERMUTATIONA": "cnt kk", "PHI": "x", "PHONETIC": "ref", "PI": "", "PIVOTBY": "R R R R",
    "PMT": "rate nper money fv? type01?", "POISSON.DIST": "small xpos cum", "POISSON": "small xpos cum", "POWER": "num arg2",
    "PPMT": "rate per nper money fv? type01?", "PRICE": "dS dM cpn yld redemp freq basis?",
    "PRICEDISC": "dS dM disc redemp basis?", "PRICEMAT": "dS dM dI cpn yld basis?", "PROB": "R prob1 prob1 small?",
    "PRODUCT": "R*", "PROPER": "txt", "PV": "rate nper pmt fv? type01?",
    "QUARTILE": "R quart", "QUARTILE.EXC": "R quart", "QUARTILE.INC": "R quart", "QUOTIENT": "num arg2",
    "RADIANS": "num", "RAND": "fixed:RAND()>=0;RAND()<1;INT(RAND())", "RANDARRAY": "",
    "RANDBETWEEN": "fixed:RANDBETWEEN(3,3);RANDBETWEEN(5,1);RANDBETWEEN(\"a\",1);RANDBETWEEN(TRUE,TRUE);" + ";".join("MIN(" + ",".join([f"RANDBETWEEN({a},{b})"] * 20) + ")" for a, b in (("-2.5", "-2.5"), ("2.2", "2.8"), ("1.5", "3.5"))),
    "RANK.AVG": "x R order?", "RANK.EQ": "x R order?", "RANK": "x R order?",
    "RATE": "nper pmt money fv? type01? guess?", "RECEIVED": "dS dM invest disc basis?", "REDUCE": "R",
    "REGEXEXTRACT": "txt txt", "REGEXREPLACE": "txt txt txt", "REGEXTEST": "txt txt",
    "REGISTER.ID": "fixed:REGISTER.ID(\"DLTNoSuchLib.dll\",\"DLTNoSuchProc\")",
    "REPLACE": "txt start nchars newtxt", "REPLACEB": "txt start nchars newtxt", "REPT": "txt rept",
    "RIGHT": "txt nchars?", "RIGHTB": "txt nchars?", "ROMAN": "romannum romanform?", "ROUND": "rnd int",
    "ROUNDDOWN": "rnd int", "ROUNDUP": "rnd int", "ROW": "cellref?", "ROWS": "R", "RRI": "nper money money",
    "RSQ": "Ry Rx", "RTD": "fixed:RTD(\"DLT.NoSuchServer\",\"\",\"x\")", "SCAN": "R",
    "SEARCH": "chars txt start?", "SEARCHB": "chars txt start?", "SEC": "num", "SECH": "num", "SECOND": "tm",
    "SEQUENCE": "idx", "SERIESSUM": "x idx idx sched", "SHEET": "ref?", "SHEETS": "ref?", "SIGN": "num", "SIN": "num",
    "SINH": "num", "SKEW": "R*", "SKEW.P": "R*", "SLN": "cost salvage life", "SLOPE": "Ry Rx", "SMALL": "R k",
    "SORT": "R", "SORTBY": "R R", "SQRT": "num", "SQRTPI": "num", "STANDARDIZE": "x mean sd",
    "STDEV": "R*", "STDEV.P": "R*", "STDEV.S": "R*", "STDEVA": "R*", "STDEVP": "R*", "STDEVPA": "R*", "STEYX": "Ry Rx",
    "STOCKHISTORY": "txt", "SUBSTITUTE": "txt subst newtxt inst?", "SUBTOTAL": "fnum R*", "SUM": "R*",
    "SUMIF": "crR crit crS?", "SUMIFS": "crS crR crit", "SUMPRODUCT": "M M?", "SUMSQ": "R*",
    "SUMX2MY2": "Ry Rx", "SUMX2PY2": "Ry Rx", "SUMXMY2": "Ry Rx", "SWITCH": "any any any any?",
    "SYD": "cost salvage life period", "T": "any", "TAN": "num", "TANH": "num", "TAKE": "M idx",
    "TBILLEQ": "dS dMt disc", "TBILLPRICE": "dS dMt disc", "TBILLYIELD": "dS dMt pr",
    "T.DIST": "x df cum", "T.DIST.2T": "xpos df", "T.DIST.RT": "x df", "TDIST": "xpos df tails",
    "TEXT": "rnd fmt", "TEXTAFTER": "txt txt", "TEXTBEFORE": "txt txt", "TEXTJOIN": "txt bool txt*",
    "TEXTSPLIT": "txt txt", "TIME": "hh mi mi", "TIMEVALUE": "timetext", "T.INV": "prob df", "T.INV.2T": "prob df",
    "TINV": "prob df", "TOCOL": "M", "TOROW": "M",
    "TODAY": "fixed:TODAY()-TODAY();TODAY()>45000;ISNUMBER(TODAY());TODAY()=INT(TODAY())",
    "TRANSLATE": "txt", "TRANSPOSE": "M array:2x2", "TREND": "Ry Rx? newx? bool? array:2x1", "TRIM": "txt",
    "TRIMMEAN": "R pct", "TRIMRANGE": "R", "TRUE": "", "TRUNC": "rnd int?", "T.TEST": "Ry Rx tails ttype",
    "TTEST": "Ry Rx tails ttype", "TYPE": "any", "UNICHAR": "ucode", "UNICODE": "txt", "UNIQUE": "R", "UPPER": "txt",
    "VALUE": "numtext", "VALUETOTEXT": "any", "VAR": "R*", "VAR.P": "R*", "VAR.S": "R*", "VARA": "R*", "VARP": "R*",
    "VARPA": "R*", "VDB": "cost salvage life period period factor? bool?", "VLOOKUP": "lk tbl col rl? cross:0,1,3",
    "VSTACK": "R R", "WEBSERVICE": "fixed:WEBSERVICE(\"dlt-not-a-url\");WEBSERVICE(\"\")", "WEEKDAY": "d wdrt?",
    "WEEKNUM": "d wnrt?", "WEIBULL": "xpos shape shape cum", "WEIBULL.DIST": "xpos shape shape cum",
    "WORKDAY": "d days hol?", "WORKDAY.INTL": "d days wkend? hol?", "WRAPCOLS": "R idx", "WRAPROWS": "R idx",
    "XIRR": "cash cdates guess?", "XLOOKUP": "lk vec res", "XMATCH": "lk vec", "XNPV": "rate cash cdates", "XOR": "bool*",
    "YEAR": "d", "YEARFRAC": "dS dM basis?", "YIELD": "dS dM cpn pr redemp freq basis?",
    "YIELDDISC": "dS dM pr redemp basis?", "YIELDMAT": "dS dM dI cpn pr basis?",
    "Z.TEST": "R x sd?", "ZTEST": "R x sd?",
}

# extra kinds used above
K.update({
    "crR": ("R:crit", ["R:critsum", "R:text", "R:mixed", "L:{1;2;3}"]),
    "crS": ("R:critsum", ["R:critsum2", "R:crit", "R:x3"]),
    "modeR": ("R:mode", ["R:nomode", "R:mixed", "R:text", "L:{1;2;2;3;3;4}", "R:err"]),
    "etsx": ("n:13", ["n:12", "n:14", "n:25", "n:0", "n:13.5"]),
    "etsy": ("R:ets_y", ["R:mixed", "R:x3"]),
    "etst": ("R:ets_t", ["R:ets_t_gap", "R:x3"]),
    "freqdata": ("R:freqdata", ["R:num", "R:blank", "L:{1;2;3;4;5}"]),
    "bins": ("R:bins", ["L:{2;4}", "n:3", "R:blank"]),
    "newx": ("R:newx", ["n:6", "L:{6;7}"]),
    "prob1": ("n:0.2", ["n:0.1", "n:0.4", "n:0", "n:1"]),
})

CROSS_PAIRS = {}  # filled from "cross:" tokens

# INFO / CELL wrappers keep the environment out of the comparison.
FIXED_EXTRA = {
    "INFO": ["ISNUMBER(INFO(\"numfile\"))", "ISTEXT(INFO(\"osversion\"))", "ISTEXT(INFO(\"directory\"))",
             "ISTEXT(INFO(\"release\"))"],
    "CELL": ["ISTEXT(CELL(\"filename\"))"],
    "TRUE": ["TRUE()+0", "NOT(TRUE())", "TRUE()&\"\""],
    "FALSE": ["FALSE()+0", "NOT(FALSE())", "FALSE()&\"\""],
    "NA": ["ISNA(NA())", "NA()+1", "IFERROR(NA(),2)"],
    "PI": ["PI()*2", "PI()-3.14159265358979", "SIN(PI())"],
}

ALL_SCALARS = set()


def parse_sig(sig):
    args, opts = [], {}
    if sig.startswith("fixed:"):
        return None, {"fixed": sig[6:].split(";")}
    for tok in sig.split():
        if tok.startswith("cross:"):
            opts["cross"] = [int(x) for x in tok[6:].split(",")]
        elif tok.startswith("array:"):
            r, c = tok[6:].split("x")
            opts["array"] = (int(r), int(c))
        else:
            mod = tok[-1] if tok[-1] in "?*" else ""
            args.append((tok.rstrip("?*"), mod))
    return args, opts


# ---------------------------------------------------------------- formula rendering

def date_parts(vid):
    y, m, d = map(int, vid[2:].split("-"))
    return y, m, d


def render(vid, source, pool):
    """Formula fragment for value id under a source: lit, date (DATE() call), ref."""
    if vid == "omit":
        return ""
    if vid.startswith("raw:"):
        return vid[4:]
    if vid.startswith("L:"):
        return vid[2:]
    if vid.split(":")[0] in ("R", "T", "H", "V", "Hv", "DB", "C"):
        lit = RANGES[vid][1]
        if source == "lit" and lit is not None:
            return lit
        return pool.range(vid)
    if vid == "blank" or source == "ref":
        return pool.scalar(vid)
    if vid == "es":
        return '""'
    kind, _, rest = vid.partition(":")
    if kind == "n":
        return num_lit(float(rest))
    if kind == "d":
        y, m, d = date_parts(vid)
        if source == "date":
            return f"DATE({y},{m},{d})"
        return num_lit(serial(dt(y, m, d), pool.date1904))
    if kind == "s":
        return text_lit(rest.replace("\\a", "\x07"))
    if kind == "b":
        return rest
    if kind == "e":
        return rest
    if kind == "f":
        return pool.scalar(vid)
    raise ValueError(vid)


def sources_for(vid):
    if vid in ("omit",) or vid.startswith(("raw:", "L:")):
        return ["lit"]
    if vid == "blank" or vid.startswith("f:"):
        return ["ref"]
    if vid.startswith("d:"):
        return ["lit", "date", "ref"]
    return ["lit", "ref"]


def collect_scalars():
    for kind, (base, pool) in K.items():
        for vid in [base] + pool:
            if vid.split(":")[0] in ("n", "d", "s", "b", "e", "f") or vid in ("es", "blank"):
                ALL_SCALARS.add(vid)
    for vid, _ in CROSS + CROSS_RANGE:
        ALL_SCALARS.add(vid)
    ALL_SCALARS.discard("blank")


def generate_function(name, sig, rng, date_only):
    """List of plans: each plan is a list of (vid, source) per argument, or ("fixed", text)."""
    args, opts = parse_sig(sig)
    extra = [("fixed", f) for f in FIXED_EXTRA.get(name, [])]
    if args is None:
        return [("fixed", f) for f in opts["fixed"]] + extra, opts
    plans = []
    req = [i for i, (_, m) in enumerate(args) if m != "?"]
    base = [K[k][0] for k, _ in args]

    def plan(values, srcs, upto):
        present = [i for i in range(len(args)) if args[i][1] != "?" or i <= upto]
        return [(values[i], srcs[i]) for i in present]

    def default_src(vid, i, alt):
        s = sources_for(vid)
        if args[i][0] in REF_ONLY_KINDS and "ref" in s:
            return "ref"
        return s[alt % len(s)]

    last_req = max(req) if req else -1
    if not args:
        return [[]] + extra, opts
    # base: literal and reference
    for alt in (0, 1):
        plans.append(plan(base, [default_src(base[i], i, alt) for i in range(len(args))], last_req))
    # optional prefixes
    for i, (_, m) in enumerate(args):
        if m == "?":
            plans.append(plan(base, [default_src(base[j], j, 0) for j in range(len(args))], i))
    # repeated argument: two and three instances
    for i, (k, m) in enumerate(args):
        if m == "*":
            pool = K[k][1]
            for more in (1, 2):
                vals = [(base[i], default_src(base[i], i, 0))] + [(pool[j % len(pool)], default_src(pool[j % len(pool)], i, j)) for j in range(more)]
                p = plan(base, [default_src(base[j], j, 0) for j in range(len(args))], last_req)
                # insert the instances in place of argument i
                pos = [j for j in range(len(args)) if args[j][1] != "?" or j <= last_req].index(i)
                plans.append(p[:pos] + vals + p[pos + 1:])
    crossed = opts.get("cross")
    if crossed and not date_only:
        pools = [[K[args[i][0]][0]] + K[args[i][0]][1] for i in crossed]
        combos = [[]]
        for p in pools:
            combos = [c + [v] for c in combos for v in p]
        if len(combos) > 160:
            combos = rng.sample(combos, 160)
        upto = max(crossed)
        for n, combo in enumerate(combos):
            vals = list(base)
            for i, v in zip(crossed, combo):
                vals[i] = v
            plans.append(plan(vals, [default_src(vals[j], j, n) for j in range(len(args))], max(upto, last_req)))
    # one-factor sweep
    for i, (k, m) in enumerate(args):
        for n, vid in enumerate(K[k][1]):
            vals = list(base)
            vals[i] = vid
            srcs = [default_src(base[j], j, 0) for j in range(len(args))]
            srcs[i] = default_src(vid, i, n)
            plans.append(plan(vals, srcs, max(i, last_req)))
    if date_only:
        return plans, opts
    # cross-kind
    for i, (k, m) in enumerate(args):
        cross = CROSS_RANGE if k in RANGE_KINDS else CROSS
        for vid, srcs_allowed in cross:
            if k in REF_ONLY_KINDS:
                srcs_allowed = ("ref",)
            for src in srcs_allowed:
                vals = list(base)
                vals[i] = vid
                srcs = [default_src(base[j], j, 0) for j in range(len(args))]
                srcs[i] = src
                plans.append(plan(vals, srcs, max(i, last_req)))
        if m == "?":
            vals = list(base)
            vals[i] = "omit"
            plans.append(plan(vals, [default_src(vals[j], j, 0) for j in range(len(args))], max(i, last_req)))
    plans.extend(extra)
    # random combinations
    for _ in range(3):
        vals, srcs = [], []
        for i, (k, m) in enumerate(args):
            choices = [K[k][0]] + K[k][1]
            vid = rng.choice(choices)
            vals.append(vid)
            srcs.append(default_src(vid, i, rng.randrange(3)))
        plans.append(plan(vals, srcs, len(args) - 1))
    return plans, opts


def formula_of(name, plan, pool):
    if plan and plan[0] == "fixed":
        return plan[1]
    return f"{name}(" + ",".join(render(v, s, pool) for v, s in plan) + ")"


def function_names():
    here = os.path.dirname(os.path.abspath(__file__))
    path = os.path.join(here, "..", "..", "target", "agile", "x5", "fn_excel_list.txt")
    if os.path.exists(path):
        names = [l.strip() for l in open(path, encoding="utf-8") if l.strip()]
        missing = [n for n in names if n not in SIGS]
        extra = [n for n in SIGS if n not in names]
        assert not missing and not extra, (missing, extra)
        return names
    return list(SIGS)


def date_function(name):
    args, opts = parse_sig(SIGS[name])
    if args is None:
        return False
    return any(k in DATE_KINDS for k, _ in args) or name in ("DATE", "TIME", "TIMEVALUE", "DATEVALUE")


def build_cases():
    collect_scalars()
    names = function_names()
    only = os.environ.get("DLT_ONLY")
    if only:
        names = [n for n in names if n in only.split(",")]
    books = []
    for date1904 in (False, True):
        pool = Pool(date1904)
        pool.layout()
        cases, blocks, seen = [], [], set()
        for name in names:
            if date1904 and not date_function(name):
                continue
            rng = random.Random(f"{SEED}/{name}/{date1904}")
            plans, opts = generate_function(name, SIGS[name], rng, date1904)
            for p in plans:
                f = formula_of(name, p, pool)
                if f in seen:
                    continue
                seen.add(f)
                cases.append({"fn": name, "formula": f})
            if "array" in opts and not date1904:
                r, c = opts["array"]
                for p in plans[:2] + plans[-3:]:
                    f = formula_of(name, p, pool)
                    blocks.append({"fn": name, "formula": f, "size": [r, c]})
        system = "1904" if date1904 else "1900"
        for i in range(0, len(cases), BOOK_SIZE):
            chunk = cases[i:i + BOOK_SIZE]
            for j, case in enumerate(chunk):
                case["cell"] = f"{FORMULA_COL}{2 * j + 1}"
            books.append({"id": f"{system}/{i // BOOK_SIZE:02d}", "date1904": date1904, "pool": pool, "cases": chunk,
                          "blocks": []})
        # CSE blocks go into the first book of the system.
        row = 1
        for b in blocks:
            r, c = b["size"]
            b["ref"] = f"{col_name(BLOCK_COL)}{row}:{col_name(BLOCK_COL + c - 1)}{row + r - 1}"
            row += r + 1
        if blocks:
            first = next(bk for bk in books if bk["date1904"] == date1904)
            first["blocks"] = blocks
    return books


# ---------------------------------------------------------------- Excel side

def put_spec(ws, addr, spec):
    cell = ws.Range(addr)
    k, v = spec["k"], spec["v"]
    if k == "n":
        cell.Value = v
    elif k == "b":
        cell.Value = bool(v)
    elif k == "e":
        cell.Formula = v
    elif k == "f":
        cell.Formula = v
    elif k == "s":
        try:
            cell.Value = v
            kept = isinstance(cell.Value, str) and cell.Value == v and not cell.HasFormula
        except Exception:
            kept = False
        if not kept:
            cell.ClearContents()
            cell.Value = "'" + v
        if cell.Value != v:
            raise ValueError(f"Excel did not keep {addr}={v!r} as text")
    else:
        raise ValueError(k)


def unescape(text):
    """OOXML ST_Xstring escapes (_xHHHH_) for characters XML cannot hold."""
    def one(m):
        code = int(m.group(1), 16)
        return m.group(0) if 0xD800 <= code <= 0xDFFF else chr(code)  # a lone surrogate stays escaped
    return re.sub(r"_x([0-9A-Fa-f]{4})_", one, text) if text else text


def saved_cells(path):
    with zipfile.ZipFile(path) as z:
        strings = []
        if "xl/sharedStrings.xml" in z.namelist():
            for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall("m:si", NS):
                strings.append(unescape("".join(t.text or "" for t in si.iter("{%s}t" % NS["m"]))))
        book = ET.fromstring(z.read("xl/workbook.xml"))
        rels = {r.get("Id"): r.get("Target") for r in ET.fromstring(z.read("xl/_rels/workbook.xml.rels"))}
        sheet = book.find("m:sheets", NS)[0]
        target = rels[sheet.get(REL)].lstrip("/")
        target = target if target.startswith("xl/") else "xl/" + target
        root = ET.fromstring(z.read(target))
        out = {}
        for c in root.iter("{%s}c" % NS["m"]):
            f, v = c.find("m:f", NS), c.find("m:v", NS)
            t = c.get("t", "n")
            value = v.text if v is not None else None
            if t == "s":
                t, value = "str", strings[int(value)]
            elif t == "inlineStr":
                t, value = "str", unescape("".join(x.text or "" for x in c.iter("{%s}t" % NS["m"])))
            elif t == "str":
                value = unescape(value)
            if f is None and value is None:
                continue
            cell = {"t": t, "v": value}
            if f is not None:
                cell["f"] = f.text or ""
                if f.get("t") == "array":
                    cell["array"] = f.get("ref")
            out[c.get("r")] = cell
        return out


def norm_formula(f):
    f = f.replace("_xlfn._xlws.", "").replace("_xlfn.", "").replace("_xlws.", "")
    f = re.sub(r"(?<![A-Z$])(\d+\.?\d*(?:E[+-]?\d+)?)", lambda m: repr(float(m.group(1))), f.upper())
    return f.replace(" ", "")


def measure_book(xl, book, scratch):
    wb = xl.Workbooks.Add()
    try:
        if book["date1904"]:
            wb.Date1904 = True
        ws = wb.Worksheets(1)
        ws.Name = SHEET
        while wb.Worksheets.Count > 1:
            wb.Worksheets(2).Delete()
        xl.Calculation = -4135  # manual while typing
        for addr, spec in book["pool"].cells.items():
            put_spec(ws, addr, spec)
        ws.Range(TOUCH).Value = 17
        refused = []
        for case in book["cases"]:
            try:
                ws.Range(case["cell"]).Formula = "=" + case["formula"]
            except Exception:
                refused.append(case)
                ws.Range(case["cell"]).ClearContents()
        for b in book["blocks"]:
            try:
                ws.Range(b["ref"]).FormulaArray = "=" + b["formula"]
            except Exception:
                b["refused"] = True
        xl.Calculation = -4105  # automatic
        xl.CalculateFull()
        path = os.path.join(scratch, "book.xlsx")
        if os.path.exists(path):
            os.remove(path)
        wb.SaveAs(path, 51)
        return saved_cells(path), refused
    finally:
        wb.Close(False)


def check_pool(book, cells):
    bad = []
    for addr, spec in book["pool"].cells.items():
        got = cells.get(addr)
        k, v = spec["k"], spec["v"]
        if k == "n":
            ok = got and got["t"] == "n" and "f" not in got and abs(float(got["v"]) - v) <= 1e-12 * max(1, abs(v))
        elif k == "s":
            ok = got and got["t"] == "str" and got["v"] == v and "f" not in got
        elif k == "b":
            ok = got and got["t"] == "b" and got["v"] == ("1" if v else "0")
        elif k == "e":
            ok = got and got["t"] == "e" and got["v"] == v and "f" not in got
        else:
            ok = got and "f" in got
        if not ok:
            bad.append((addr, spec, got))
    assert not bad, f"pool cells not saved as specified: {bad[:5]}"
    blank = book["pool"].scalars["blank"]
    assert blank not in cells, f"blank pool cell {blank} is not empty"


def known_names(xl, books):
    """Functions this Excel recognises. Excel upper-cases a function name it knows and keeps the case of one it does
    not (this build saves unknown names without the _xludf. prefix), so each name is typed in lower case into its
    generated formulas, one after another until Range.Formula accepts one, and the formula text is read back. A name
    whose every formula is refused counts as unknown; so does a wrapped fixed formula whose name never leads a case."""
    formulas = {"ABS": ["ABS(-2.5)"], "DLTNOSUCHFN": ["DLTNOSUCHFN(1)"]}
    for book in books:
        for case in book["cases"]:
            if case["formula"].startswith(case["fn"] + "("):
                formulas.setdefault(case["fn"], []).append(case["formula"])
    wb = xl.Workbooks.Add()
    known, refused = set(), set()
    try:
        ws = wb.Worksheets(1)
        for name, texts in formulas.items():
            accepted = False
            for formula in texts:
                try:
                    ws.Range("A1").Formula = "=" + name.lower() + formula[len(name):]
                except Exception:
                    continue
                accepted = True
                back = ws.Range("A1").Formula
                ws.Range("A1").ClearContents()
                if back.startswith("=" + name + "("):
                    known.add(name)
                elif not back.startswith("=" + name.lower() + "("):
                    raise AssertionError(f"unexpected formula text for {name}: {back}")
                break
            if not accepted:
                refused.add(name)
    finally:
        wb.Close(False)
    assert "ABS" in known and "DLTNOSUCHFN" not in known, "name probe calibration failed"
    known.discard("DLTNOSUCHFN")
    return known, refused


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "docs/office/excel-functions.jsonl"
    books = build_cases()
    pythoncom.CoInitialize()
    xl = wc.DispatchEx("Excel.Application")
    lines, mismatch, total = [], [], 0
    fn_cases, fn_known, fn_refused = {}, {}, {}
    seen_f = set()
    try:
        xl.Visible = False
        xl.DisplayAlerts = False
        xl.ScreenUpdating = False
        meta = {"excel": xl.Version, "build": xl.Build, "language": xl.LanguageSettings.LanguageID(2),
                "decimal": xl.DecimalSeparator, "measured": datetime.date.today().isoformat(),
                "generator": "tests/excel-oracle/excel_functions.py", "seed": SEED}
        with tempfile.TemporaryDirectory() as scratch:
            known, refused_names = known_names(xl, books)
            pools = {}
            for book in books:
                cells, refused = measure_book(xl, book, scratch)
                check_pool(book, cells)
                system = "1904" if book["date1904"] else "1900"
                pools[system] = {a: [s["k"], s["v"]] for a, s in book["pool"].cells.items()}
                refused_ids = {id(c) for c in refused}
                rows = []
                for case in book["cases"]:
                    total += 1
                    fn = case["fn"]
                    fn_cases[fn] = fn_cases.get(fn, 0) + 1
                    if id(case) in refused_ids:
                        fn_refused[fn] = fn_refused.get(fn, 0) + 1
                        continue
                    got = cells.get(case["cell"])
                    if got is None or "f" not in got:
                        raise AssertionError(f"{case} has no saved formula: {got}")
                    if "_xludf." in got["f"] or fn not in known:
                        fn_refused[fn] = fn_refused.get(fn, 0) + 1
                        continue
                    if norm_formula(got["f"]) != norm_formula(case["formula"]):
                        mismatch.append([case["formula"], got["f"]])
                    if (system, got["f"]) in seen_f:
                        continue
                    seen_f.add((system, got["f"]))
                    fn_known[fn] = fn_known.get(fn, 0) + 1
                    rows.append([case["cell"], fn, got["f"], got["t"], got["v"]])
                blocks = []
                for b in book["blocks"]:
                    if b.get("refused"):
                        continue
                    top = b["ref"].split(":")[0]
                    got = cells.get(top)
                    if got is None or b["fn"] not in known:
                        continue
                    assert got.get("array") == b["ref"], (b, got)
                    vals = {}
                    for addr in cells_in(b["ref"]):
                        c = cells.get(addr, {"t": "blank", "v": None})
                        vals[addr] = [c["t"], c["v"]]
                    blocks.append([b["ref"], b["fn"], got["f"], vals])
                lines.append({"id": book["id"], "date1904": book["date1904"], "cases": rows, "blocks": blocks})
                print(f"{book['id']}: {len(rows)} cases, {len(blocks)} blocks, {len(refused)} refused", flush=True)
    finally:
        xl.Quit()
        del xl
        pythoncom.CoUninitialize()
    unknown = sorted(fn for fn in fn_cases if not fn_known.get(fn))
    meta["name_probe_refused"] = sorted(refused_names)
    assert len(mismatch) <= total // 100, f"saved formulas differ from the generated text: {mismatch[:10]}"
    meta.update({"books": len(lines), "pools": pools, "excel_unknown": unknown,
                 "functions": len(fn_cases), "functions_measured": len(fn_known),
                 "cases_generated": total, "cases_measured": sum(fn_known.values()),
                 "refused_by_excel": fn_refused, "formula_text_mismatch": mismatch})
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for line in lines:
            f.write(json.dumps(line, ensure_ascii=False, separators=(",", ":")) + "\n")
    print(f"{sum(fn_known.values())}/{total} cases of {len(fn_known)}/{len(fn_cases)} functions -> {out}")
    print("unknown to this Excel:", unknown)
    print("formula text mismatches:", len(mismatch), mismatch[:10])


def cells_in(rng):
    a, b = rng.split(":")
    ma, mb = re.match(r"([A-Z]+)(\d+)", a), re.match(r"([A-Z]+)(\d+)", b)
    c1, r1, c2, r2 = col_num(ma.group(1)), int(ma.group(2)), col_num(mb.group(1)), int(mb.group(2))
    return [f"{col_name(c)}{r}" for r in range(r1, r2 + 1) for c in range(c1, c2 + 1)]


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--plan":
        bs = build_cases()
        from collections import Counter
        cnt = Counter(c["fn"] for b in bs for c in b["cases"])
        print(len(bs), "books", sum(cnt.values()), "cases", sum(len(b["blocks"]) for b in bs), "blocks")
        print("pool rows", bs[0]["pool"].next_row, "range rows", bs[0]["pool"].next_range_row)
        print(cnt.most_common(15))
        print(min(cnt.values()), [n for n, c in cnt.items() if c < 3])
        for b in bs[:1]:
            for c in b["cases"][:30]:
                print(c["cell"], c["formula"])
    else:
        main()
