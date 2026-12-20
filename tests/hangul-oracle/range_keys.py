"""Hangul's keys over a selection across paragraphs (record 439): Delete, Backspace, typing and Enter.

A document built in a hidden Hangul (no file is opened or saved, the clipboard is not used): paragraphs "가나다" (centred,
"나다" bold), "라마바" (right), "사아자" (left). Each case selects from an anchor to a focus with MoveSelRight over
characters (a paragraph end counts as one), or selects all (SelectAll, the `all_` cases), presses the key and prints each paragraph's text, alignment and the bold at its
start, and the bold of the character before the caret.

Usage: python -I range_keys.py
Only the Hwp process this script starts is killed.
"""
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pythoncom  # noqa: E402
import win32com.client  # noqa: E402

from paragraph_keys import hwp_pids, insert, para_shape, run, state, text_of  # noqa: E402

PARAS = [("가나다", 3, (1, 3)), ("라마바", 2, None), ("사아자", 1, None)]

# (name, anchor paragraph, anchor offset, characters selected, key, typed text)
CASES = [
    ("delete_mid_mid", 0, 1, 5, "delete", None),
    ("back_mid_mid", 0, 1, 5, "back", None),
    ("type_mid_mid", 0, 1, 5, "type", "X"),
    ("enter_mid_mid", 0, 1, 5, "enter", None),
    ("delete_start_mid", 0, 0, 6, "delete", None),
    ("type_start_mid", 0, 0, 6, "type", "X"),
    ("delete_mid_end", 0, 1, 6, "delete", None),
    ("delete_mid_next_start", 0, 1, 3, "delete", None),
    ("delete_three", 0, 1, 9, "delete", None),
    ("type_over_bold", 0, 2, 3, "type", "X"),
    ("delete_whole_first", 0, 0, 4, "delete", None),
    ("all_delete", 0, 0, "all", "delete", None),
    ("all_type", 0, 0, "all", "type", "X"),
    ("all_enter", 0, 0, "all", "enter", None),
]


def build(hwp):
    hwp.Clear(1)
    for k, (text, align, bold) in enumerate(PARAS):
        if k:
            run(hwp, "BreakPara")
        insert(hwp, text)
    for k, (text, align, bold) in enumerate(PARAS):
        hwp.SetPos(0, k, 0)
        para_shape(hwp, AlignType=align)
    for k, (text, align, bold) in enumerate(PARAS):
        hwp.SetPos(0, k, 0)
        run(hwp, "MoveParaBegin")
        run(hwp, "MoveSelParaEnd")
        set_bold(hwp, False)
        run(hwp, "Cancel")
        if bold:
            hwp.SetPos(0, k, 0)
            run(hwp, "MoveParaBegin")
            for _ in range(bold[0]):
                run(hwp, "MoveRight")
            for _ in range(bold[1] - bold[0]):
                run(hwp, "MoveSelRight")
            set_bold(hwp, True)
            run(hwp, "Cancel")


def set_bold(hwp, on):
    act = hwp.HAction
    pset = hwp.HParameterSet.HCharShape
    act.GetDefault("CharShape", pset.HSet)
    pset.Bold = 1 if on else 0
    act.Execute("CharShape", pset.HSet)


def caret_bold(hwp):
    run(hwp, "MoveSelLeft")
    bold = hwp.CharShape.Item("Bold")
    run(hwp, "Cancel")
    return bold


def main():
    before = hwp_pids()
    pythoncom.CoInitialize()
    hwp = win32com.client.DispatchEx("HWPFrame.HwpObject")
    mine = hwp_pids() - before
    try:
        hwp.XHwpWindows.Item(0).Visible = False
        for name, para, offset, count, key, typed in CASES:
            build(hwp)
            if name == CASES[0][0]:
                print("before", [(repr(text_of(hwp, p)), state(hwp, p)) for p in range(len(PARAS))])
            hwp.SetPos(0, para, 0)
            run(hwp, "MoveParaBegin")
            for _ in range(offset):
                run(hwp, "MoveRight")
            if count == "all":
                run(hwp, "SelectAll")
            for _ in range(0 if count == "all" else count):
                run(hwp, "MoveSelRight")
            if key == "delete":
                run(hwp, "Delete")
            elif key == "back":
                run(hwp, "DeleteBack")
            elif key == "enter":
                run(hwp, "BreakPara")
            else:
                insert(hwp, typed)
            where = hwp.GetPos()
            bold = caret_bold(hwp) if where[2] > 0 else None
            run(hwp, "MoveDocEnd")
            last = hwp.GetPos()[1]
            print(name, "caret", where[1:], "bold before caret", bold, [(repr(text_of(hwp, p)), state(hwp, p)) for p in range(last + 1)])
        hwp.Clear(1)
    finally:
        try:
            hwp.Quit()
        except Exception:
            pass
        time.sleep(1)
        for pid in mine & hwp_pids():
            subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)
        print("killed" if mine & hwp_pids() else "clean", sorted(mine))


if __name__ == "__main__":
    sys.exit(main())
