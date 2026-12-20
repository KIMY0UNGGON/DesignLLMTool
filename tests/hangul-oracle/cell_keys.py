"""Hangul's Enter, Backspace at a paragraph's start and Delete at its end inside a table cell (record 452).

A document built in a hidden Hangul (no file is opened, the clipboard is not used): a 1x1 table whose cell holds
"가나다라" (centred, "다라" bold) and "마바" (right). Each case puts the caret in the cell, presses the key and prints the
cell's paragraphs: text, alignment and the bold at their start, and the bold of the character before the caret.

Usage: python -I cell_keys.py [OUT_DIR]   (with OUT_DIR each result is also saved as OUT_DIR/cell_<case>.hwp)
       python -I cell_keys.py --open FILE...   (prints the body's and every cell's paragraphs of saved files)
Only the Hwp process this script starts is killed.
"""
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hangul_axes import Hangul  # noqa: E402
from paragraph_keys import hwp_pids, para_shape  # noqa: E402
from range_keys import set_bold  # noqa: E402

ALIGN = {0: "justify", 1: "left", 2: "right", 3: "center"}

# (name, first paragraph text, cell paragraph, position | "end", key)
CASES = [
    ("enter_mid", "가나다라", 0, 2, "enter"),
    ("enter_end", "가나다라", 0, "end", "enter"),
    ("enter_start", "가나다라", 0, 0, "enter"),
    ("back_join", "가나다라", 1, 0, "back"),
    ("delete_join", "가나다라", 0, "end", "delete"),
    ("back_empty_first", "", 1, 0, "back"),
    ("delete_empty_first", "", 0, "end", "delete"),
]


def build(s, first):
    h = s.hwp
    h.Clear(1)
    ts = h.HParameterSet.HTableCreation
    h.HAction.GetDefault("TableCreate", ts.HSet)
    ts.Rows, ts.Cols = 1, 1
    if not h.HAction.Execute("TableCreate", ts.HSet):
        raise RuntimeError("TableCreate")
    lst = h.GetPos()[0]
    if first:
        s.insert_text(first)
    s.run("BreakPara")
    s.insert_text("마바")
    h.SetPos(lst, 0, 0)
    para_shape(h, AlignType=3)
    h.SetPos(lst, 1, 0)
    para_shape(h, AlignType=2)
    for para, text in ((0, first), (1, "마바")):
        if not text:
            continue
        h.SetPos(lst, para, 0)
        s.run("MoveSelParaEnd")
        set_bold(h, False)
        s.run("Cancel")
    if first:
        h.SetPos(lst, 0, 2)
        s.run("MoveSelParaEnd")
        set_bold(h, True)
        s.run("Cancel")
    return lst


def cell_paragraphs(s, lst):
    h = s.hwp
    out = []
    p = 0
    while True:
        h.SetPos(lst, p, 0)
        if h.GetPos()[:2] != (lst, p):
            break
        s.run("MoveSelParaEnd")
        text = (h.GetTextFile("UNICODE", "saveblock") or "").rstrip("\r\n")
        s.run("Cancel")
        h.SetPos(lst, p, 0)
        s.run("MoveSelRight")
        out.append((text, ALIGN.get(h.ParaShape.Item("AlignType")), h.CharShape.Item("Bold")))
        s.run("Cancel")
        p += 1
    return out


def main(outdir=None):
    s = Hangul()
    mine = set(s.pids)
    try:
        h = s.hwp
        for name, first, para, at, key in CASES:
            s.deadline = time.time() + 60
            lst = build(s, first)
            h.SetPos(lst, para, 0)
            if at == "end":
                s.run("MoveParaEnd")
            else:
                for _ in range(at):
                    s.run("MoveRight")
            ok = s.run({"enter": "BreakPara", "back": "DeleteBack", "delete": "Delete"}[key])
            caret = h.GetPos()
            bold = None
            if caret[2] > 0:
                s.run("MoveSelLeft")
                bold = h.CharShape.Item("Bold")
                s.run("Cancel")
            print(name, "ok", ok, "caret", caret[1:], "bold before caret", bold, cell_paragraphs(s, lst))
            if outdir:
                out = os.path.abspath(os.path.join(outdir, f"cell_{name}.hwp"))
                if os.path.exists(out):
                    os.remove(out)
                h.SaveAs(out, "HWP", "")
            s.deadline = None
        h.Clear(1)
    finally:
        s.close()
        time.sleep(1)
        for pid in mine & hwp_pids():
            subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)
        print("killed" if s.killed or (mine & hwp_pids()) else "clean", sorted(mine))


def controls(h):
    c = h.HeadCtrl
    while c is not None:
        yield c
        c = c.Next


def read_files(paths):
    s = Hangul()
    mine = set(s.pids)
    try:
        h = s.hwp
        for path in paths:
            s.deadline = time.time() + 60
            kind = "HWPX" if path.lower().endswith(".hwpx") else "HWP"
            if not h.Open(os.path.abspath(path), kind, "forceopen:true;suspendpassword:true"):
                print(os.path.basename(path), "not opened")
                continue
            body = cell_paragraphs(s, 0)
            cell = None
            if any(c.CtrlID == "tbl" for c in controls(h)):
                s.enter_table()
                cell = cell_paragraphs(s, h.GetPos()[0])
            print(os.path.basename(path), "body", body, "cell", cell)
            s.deadline = None
            h.Clear(1)
    finally:
        s.close()
        time.sleep(1)
        for pid in mine & hwp_pids():
            subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)
        print("killed" if s.killed or (mine & hwp_pids()) else "clean", sorted(mine))


if __name__ == "__main__":
    if sys.argv[1:2] == ["--open"]:
        sys.exit(read_files(sys.argv[2:]))
    sys.exit(main(*sys.argv[1:2]))
