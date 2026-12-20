"""Hangul's Enter in the middle and at the end of a paragraph (record 412): the new paragraph's shape and its characters' shape.

A document built in a hidden Hangul (no file is opened or saved): paragraph "가나다라" centred, with a page break before it,
"다라" bold. Enter between "나" and "다", then Enter at the end of the second paragraph.
Prints each paragraph's text, alignment, page break and the bold at its start.

Usage: python -I paragraph_keys.py            (the Enter measurement)
       python -I paragraph_keys.py --join     (Backspace at a paragraph's start and Delete at its end: JOIN_CASES)
       python -I paragraph_keys.py FILE...    (opens each saved file in hidden Hangul, with hangul_axes.Hangul, and prints
                                               its paragraphs as above; no dialog is clicked)
       python -I paragraph_keys.py --keys FILE OUTDIR
                                              (opens FILE, an HWP or HWPX file, presses each key of KEY_CASES on it in
                                               Hangul and saves the result as OUTDIR/hangul_<case> in FILE's format; the
                                               product reads both files: paragraph_keys_tests::hangul_keys_on_a_file)
Only the Hwp process this script starts is killed.
"""
import subprocess
import sys
import time

import pythoncom
import win32com.client


def hwp_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq Hwp.exe", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(line.split('","')[1]) for line in out.splitlines() if line.startswith('"')}


def run(hwp, action):
    hwp.HAction.Run(action)


def insert(hwp, text):
    act = hwp.HAction
    pset = hwp.HParameterSet.HInsertText
    act.GetDefault("InsertText", pset.HSet)
    pset.Text = text
    act.Execute("InsertText", pset.HSet)


def para_shape(hwp, **items):
    act = hwp.HAction
    pset = hwp.HParameterSet.HParaShape
    act.GetDefault("ParagraphShape", pset.HSet)
    for name, value in items.items():
        pset.HSet.SetItem(name, value)
    act.Execute("ParagraphShape", pset.HSet)


def state(hwp, para):
    hwp.SetPos(0, para, 0)
    run(hwp, "MoveParaBegin")
    run(hwp, "MoveSelRight")
    p = hwp.ParaShape
    c = hwp.CharShape
    result = {"align": p.Item("AlignType"), "page_break": p.Item("PagebreakBefore"), "bold_at_start": c.Item("Bold")}
    run(hwp, "Cancel")
    return result


def text_of(hwp, para):
    hwp.SetPos(0, para, 0)
    run(hwp, "MoveSelParaEnd")
    text = hwp.GetTextFile("UNICODE", "saveblock")
    run(hwp, "Cancel")
    return (text or "").rstrip("\r\n")


def main():
    before = hwp_pids()
    pythoncom.CoInitialize()
    hwp = win32com.client.DispatchEx("HWPFrame.HwpObject")
    mine = hwp_pids() - before
    try:
        hwp.XHwpWindows.Item(0).Visible = False
        insert(hwp, "가나다라")
        run(hwp, "SelectAll")
        para_shape(hwp, AlignType=3, PagebreakBefore=1)
        run(hwp, "Cancel")
        run(hwp, "MoveDocBegin")
        run(hwp, "MoveRight")
        run(hwp, "MoveRight")
        run(hwp, "MoveSelRight")
        run(hwp, "MoveSelRight")
        run(hwp, "CharShapeBold")
        run(hwp, "Cancel")
        run(hwp, "MoveDocBegin")
        run(hwp, "MoveRight")
        run(hwp, "MoveRight")
        run(hwp, "BreakPara")
        run(hwp, "MoveParaEnd")
        run(hwp, "BreakPara")
        for para in range(3):
            print(para, repr(text_of(hwp, para)), state(hwp, para))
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


def build(hwp, first, second):
    """Two paragraphs from `first` and `second`, each (text, align, page break, bold), the caret nowhere in particular."""
    hwp.Clear(1)
    if first[0]:
        insert(hwp, first[0])
    run(hwp, "BreakPara")
    if second[0]:
        insert(hwp, second[0])
    for para, (text, align, page_break, bold) in enumerate((first, second)):
        hwp.SetPos(0, para, 0)
        para_shape(hwp, AlignType=align, PagebreakBefore=page_break)
        if bold and text:
            hwp.SetPos(0, para, 0)
            run(hwp, "MoveSelParaEnd")
            run(hwp, "CharShapeBold")
            run(hwp, "Cancel")


# The join cases (record 412): (name, first paragraph, second paragraph, key). Alignment: 1 left, 2 right, 3 centre.
JOIN_CASES = [
    ("back_text_text", ("가나", 3, 1, False), ("다라", 2, 0, True), "back"),
    ("delete_text_text", ("가나", 3, 1, False), ("다라", 2, 0, True), "delete"),
    ("back_empty_text", ("", 1, 0, False), ("다라", 3, 1, True), "back"),
    ("delete_empty_text", ("", 1, 0, False), ("다라", 3, 1, True), "delete"),
    ("back_text_empty", ("가나", 3, 0, False), ("", 2, 1, False), "back"),
    ("delete_text_empty", ("가나", 3, 0, False), ("", 2, 1, False), "delete"),
    ("back_empty_empty", ("", 3, 0, False), ("", 2, 1, False), "back"),
]


def join_main():
    """Backspace at the start of the second paragraph and Delete at the end of the first, for each case of JOIN_CASES."""
    before = hwp_pids()
    pythoncom.CoInitialize()
    hwp = win32com.client.DispatchEx("HWPFrame.HwpObject")
    mine = hwp_pids() - before
    try:
        hwp.XHwpWindows.Item(0).Visible = False
        for name, first, second, key in JOIN_CASES:
            build(hwp, first, second)
            print(name, "before", [(repr(text_of(hwp, p)), state(hwp, p)) for p in range(2)])
            if key == "back":
                hwp.SetPos(0, 1, 0)
                run(hwp, "DeleteBack")
            else:
                hwp.SetPos(0, 0, 0)
                run(hwp, "MoveParaEnd")
                run(hwp, "Delete")
            run(hwp, "MoveDocEnd")
            last = hwp.GetPos()[1]
            print(name, "after", last + 1, [(repr(text_of(hwp, p)), state(hwp, p)) for p in range(last + 1)])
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


def open_files(paths):
    import os
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from hangul_axes import Hangul
    session = Hangul()
    try:
        for path in paths:
            session.deadline = time.time() + 60
            session.open(path)
            hwp = session.hwp
            count = 0
            hwp.HAction.Run("MoveDocEnd")
            last = hwp.GetPos()[1]
            for para in range(last + 1):
                print(os.path.basename(path), para, repr(text_of(hwp, para)), state(hwp, para))
                count += 1
            session.deadline = None
    finally:
        mine = set(session.pids)
        session.close()
        time.sleep(1)
        for pid in mine & hwp_pids():
            subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)
        print("killed" if session.killed else "clean", sorted(mine))


# The key cases on a file (record 412): (name, paragraph, position or "end", key). The file's first paragraph is
# "가나다라" (centred, page break, "다라" bold) and the second "마바".
KEY_CASES = [
    ("enter_mid", 0, 2, "enter"),
    ("enter_end", 0, "end", "enter"),
    ("enter_start", 0, 0, "enter"),
    ("back_join", 1, 0, "back"),
    ("delete_join", 0, "end", "delete"),
]


def keys_main(path, outdir):
    import os
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from hangul_axes import Hangul
    ext = os.path.splitext(path)[1].lower()
    fmt = "HWPX" if ext == ".hwpx" else "HWP"
    session = Hangul()
    try:
        for name, para, pos, key in KEY_CASES:
            session.deadline = time.time() + 60
            session.open(path)
            hwp = session.hwp
            # A section's first paragraph starts with its section and column definitions: the caret moves over characters.
            hwp.SetPos(0, para, 0)
            run(hwp, "MoveParaBegin")
            if pos == "end":
                run(hwp, "MoveParaEnd")
            else:
                for _ in range(pos):
                    run(hwp, "MoveRight")
            run(hwp, {"enter": "BreakPara", "back": "DeleteBack", "delete": "Delete"}[key])
            out = os.path.abspath(os.path.join(outdir, f"hangul_{name}{ext}"))
            if os.path.exists(out):
                os.remove(out)
            if not hwp.SaveAs(out, fmt, ""):
                raise RuntimeError(f"Hangul did not save {out}")
            run(hwp, "MoveDocEnd")
            last = hwp.GetPos()[1]
            print(name, [(repr(text_of(hwp, p)), state(hwp, p)) for p in range(last + 1)])
            session.deadline = None
    finally:
        mine = set(session.pids)
        session.close()
        time.sleep(1)
        for pid in mine & hwp_pids():
            subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)
        print("killed" if session.killed else "clean", sorted(mine))


if __name__ == "__main__":
    if sys.argv[1:2] == ["--keys"] and len(sys.argv) == 4:
        sys.exit(keys_main(sys.argv[2], sys.argv[3]))
    if sys.argv[1:] == ["--join"]:
        sys.exit(join_main())
    sys.exit(open_files(sys.argv[1:]) if len(sys.argv) > 1 else main())
