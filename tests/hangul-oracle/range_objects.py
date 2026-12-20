"""Hangul's keys over a selection that holds a table, a picture or a section break (record 451).

A document built in a hidden Hangul (no file is opened, the clipboard is not used): "가나다" (centred) | an object |
"사아자" (right), where the object is a 2x2 table ("1" "2" "3" "4"), a picture (60x40 PNG) or a section break before
"라마바" (left; the paragraph after the break starts section 2). Each case selects from (paragraph, position) to
(paragraph, position) with SelectText, presses the key and prints each paragraph's text and alignment, the tables,
pictures and sections left, and where the caret is.

Usage: python -I range_objects.py SCRATCH_DIR [OUT_DIR]
       (SCRATCH_DIR receives the picture file; with OUT_DIR each result is also saved as OUT_DIR/<object>_<case>.hwpx)
       python -I range_objects.py --open FILE...
       (opens each saved HWPX or HWP file in the hidden Hangul and prints its paragraphs and controls as above)
Only the Hwp process this script starts is killed.
"""
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hangul_axes import Hangul  # noqa: E402
from hangul_axes2 import PNG  # noqa: E402
from paragraph_keys import hwp_pids, para_shape, text_of  # noqa: E402

ALIGN = {0: "justify", 1: "left", 2: "right", 3: "center"}

# (name, (start paragraph, position | "end"), (end paragraph, position | "end"), key, typed text). Paragraph 1 is the
# object's (or, for the section break, "라마바", the first paragraph of section 2).
CASES = [
    ("delete_mid_mid", (0, 1), (2, 1), "delete", None),
    ("back_mid_mid", (0, 1), (2, 1), "back", None),
    ("type_mid_mid", (0, 1), (2, 1), "type", "X"),
    ("enter_mid_mid", (0, 1), (2, 1), "enter", None),
    ("delete_end_start", (0, "end"), (2, 0), "delete", None),
    ("type_end_start", (0, "end"), (2, 0), "type", "X"),
    ("delete_obj_para", (1, 0), (2, 0), "delete", None),
    ("delete_from_obj", (1, 0), (2, 1), "delete", None),
    ("type_from_obj", (1, 0), (2, 1), "type", "X"),
    ("delete_to_obj_end", (0, 1), (1, "end"), "delete", None),
    ("type_to_obj_end", (0, 1), (1, "end"), "type", "X"),
    ("delete_start_mid", (0, 0), (2, 1), "delete", None),
    ("all_delete", None, None, "delete", None),
    ("all_type", None, None, "type", "X"),
]


def build(s, kind, scratch):
    h = s.hwp
    h.Clear(1)
    s.insert_text("가나다")
    s.run("BreakPara")
    if kind == "table":
        ts = h.HParameterSet.HTableCreation
        h.HAction.GetDefault("TableCreate", ts.HSet)
        ts.Rows, ts.Cols = 2, 2
        if not h.HAction.Execute("TableCreate", ts.HSet):
            raise RuntimeError("TableCreate")
        for k, t in enumerate("1234"):
            if k:
                s.run("TableRightCell")
            s.insert_text(t)
        s.run("Cancel")
        # TableCreate in the last paragraph adds an empty paragraph after the table: "사아자" goes there.
        s.run("MoveDocEnd")
        s.insert_text("사아자")
    elif kind == "pic":
        path = os.path.join(scratch, "picture.png")
        with open(path, "wb") as f:
            f.write(PNG)
        if not h.InsertPicture(path, True, 1, False, False, 0, 30, 20):
            raise RuntimeError("InsertPicture")
        s.run("Cancel")
        s.run("MoveDocEnd")
    else:
        s.insert_text("라마바")
        # BreakSection at the end of a paragraph makes the next paragraph start section 2 (hangul_axes2.insert_block).
        h.SetPos(0, 0, 0)
        s.run("MoveParaEnd")
        if not s.run("BreakSection"):
            raise RuntimeError("BreakSection")
        # Section 2 landscape, so the section definition left after an edit tells whose it is.
        sd = h.HParameterSet.HSecDef
        h.HAction.GetDefault("PageSetup", sd.HSet)
        sd.PageDef.Landscape = 1
        sd.HSet.SetItem("ApplyTo", 2)
        if not h.HAction.Execute("PageSetup", sd.HSet):
            raise RuntimeError("PageSetup")
        s.run("MoveDocEnd")
    if kind != "table":
        s.run("BreakPara")
        s.insert_text("사아자")
    for para, align in ((0, 3), (2, 2)) + (((1, 1),) if kind == "section" else ()):
        h.SetPos(0, para, 0)
        para_shape(h, AlignType=align)


def pos(h, para, at):
    """(para, position) in Hangul's positions: "end" is the paragraph's end (a control counts as one or more units)."""
    h.SetPos(0, para, 0)
    if at == "end":
        h.HAction.Run("MoveParaEnd")
    else:
        h.HAction.Run("MoveParaBegin")
        for _ in range(at):
            h.HAction.Run("MoveRight")
    return h.GetPos()[1:]


def controls(h):
    """Control counts by id; a section definition as secd-L (landscape) or secd-P, and a table as tbl-C when it is treated
    as a character."""
    out = {}
    c = h.HeadCtrl
    while c is not None:
        key = c.CtrlID
        try:
            if key == "secd":
                key += "-L" if c.Properties.Item("PageDef").Item("Landscape") else "-P"
            elif key == "tbl":
                key += "-C" if c.Properties.Item("TreatAsChar") else "-F"
        except Exception as e:  # noqa: BLE001 (an unknown item: keep the bare id)
            key += "-?" + type(e).__name__
        out[key] = out.get(key, 0) + 1
        c = c.Next
    return out


def paragraphs(h):
    h.HAction.Run("MoveDocEnd")
    last = h.GetPos()[1]
    out = []
    for p in range(last + 1):
        h.SetPos(0, p, 0)
        align = ALIGN.get(h.ParaShape.Item("AlignType"))
        out.append((text_of(h, p), align))
    return out


def main(scratch, outdir=None):
    s = Hangul()
    mine = set(s.pids)
    try:
        h = s.hwp
        for kind in ("table", "pic", "section"):
            for name, a, b, key, typed in CASES:
                s.deadline = time.time() + 60
                build(s, kind, scratch)
                if name == CASES[0][0]:
                    print(kind, "before", paragraphs(h), controls(h))
                if a is None:
                    s.run("SelectAll")
                else:
                    pa, pb = pos(h, *a), pos(h, *b)
                    if not h.SelectText(pa[0], pa[1], pb[0], pb[1]):
                        raise RuntimeError(f"SelectText {pa} {pb}")
                ok = {"delete": lambda: s.run("Delete"), "back": lambda: s.run("DeleteBack"), "enter": lambda: s.run("BreakPara"),
                      "type": lambda: s.insert_text(typed)}[key]()
                caret = h.GetPos()
                result = paragraphs(h)
                print(kind, name, "ok", ok, "caret", caret[1:], result, controls(h))
                if outdir:
                    out = os.path.abspath(os.path.join(outdir, f"{kind}_{name}.hwpx"))
                    if os.path.exists(out):
                        os.remove(out)
                    h.SaveAs(out, "HWPX", "")
                s.deadline = None
        h.Clear(1)
    finally:
        s.close()
        time.sleep(1)
        for pid in mine & hwp_pids():
            subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)
        print("killed" if s.killed or (mine & hwp_pids()) else "clean", sorted(mine))


def open_files(paths):
    s = Hangul()
    mine = set(s.pids)
    try:
        for path in paths:
            s.deadline = time.time() + 60
            s.open(path)
            print(os.path.basename(path), paragraphs(s.hwp), controls(s.hwp))
            s.deadline = None
    finally:
        s.close()
        time.sleep(1)
        for pid in mine & hwp_pids():
            subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)
        print("killed" if s.killed or (mine & hwp_pids()) else "clean", sorted(mine))


if __name__ == "__main__":
    if sys.argv[1:2] == ["--open"]:
        sys.exit(open_files(sys.argv[2:]))
    sys.exit(main(*sys.argv[1:3]))
