"""Hangul 11 reopen check. Set DLT_HWP_AUTHOR_OUT to an empty directory, run
cargo +1.93.1 test -p designllm-hwp --lib author_tests, then run this file
with py -3 on a Windows host with pywin32 and a registered path checker.
"""

from collections import Counter
from pathlib import Path
import os
import subprocess
import sys
import threading

import win32api
import win32con
import win32event
import win32gui
import win32process


# Expected controls in addition to the opening section and column definitions.
SAMPLES = {
    "columns": "",
    "unequal": "",
    "borders": "tbl",
    "cleared": "tbl",
    "stories": "head head foot foot atno atno",
    "fields": "bokm %hlk %bmk",
    "notes": "fn en atno atno",
    "shapes": "gso " * 4,
    "boxes": "gso " * 9,
    "cell": "head atno tbl %hlk bokm fn atno",
    "combined": "bokm foot atno atno fn fn atno atno gso %hlk",
}


def reopen():
    from win32com.client import DispatchEx

    existing = set(win32process.EnumProcesses())
    hwp = DispatchEx("HWPFrame.HwpObject")
    hwnd = int(hwp.XHwpWindows.Item(0).WindowHandle)
    pid = win32process.GetWindowThreadProcessId(hwnd)[1]
    if pid in existing or win32gui.IsWindowVisible(hwnd):
        raise RuntimeError("Hangul did not create a new hidden window")
    print(pid, flush=True)
    try:
        if not any(hwp.RegisterModule("FilePathCheckDLL", name)
                   for name in ("FilePathCheckerModule", "raonkhwp")):
            raise RuntimeError("No registered file path checker")
        print(hwp.Version, flush=True)
        for name, controls in SAMPLES.items():
            path = Path(os.environ["DLT_HWP_AUTHOR_OUT"], name + ".hwp").resolve(strict=True)
            if not hwp.Open(str(path), "HWP", ""):
                raise RuntimeError(f"Open failed for {name}")
            actual = Counter()
            ctrl = hwp.HeadCtrl
            while ctrl is not None:
                actual[ctrl.CtrlID.strip()] += 1
                ctrl = ctrl.Next
            expected = Counter(("secd cold " + controls).split())
            pages = hwp.PageCount
            if actual != expected or pages != (2 if name == "notes" else 1):
                raise RuntimeError(f"{name} has {pages} pages and {actual}")
            print(name, pages, dict(actual), flush=True)
            hwp.Clear(1)
    finally:
        hwp.Quit()


def smoke():
    # Hold the specific process handle throughout. A PID could be reused after Quit.
    existing = set(win32process.EnumProcesses())
    worker = subprocess.Popen([sys.executable, __file__, "--worker"], stdout=subprocess.PIPE, text=True)
    timer = threading.Timer(90, worker.kill)
    timer.start()
    process = None
    try:
        pid = int(worker.stdout.readline())
        if pid in existing:
            raise RuntimeError("Refusing to manage a pre-existing process")
        process = win32api.OpenProcess(win32con.SYNCHRONIZE | win32con.PROCESS_TERMINATE, False, pid)
        print("Hangul PID", pid)
        for line in worker.stdout:
            print(line, end="")
        if worker.wait(timeout=5):
            raise RuntimeError("Hangul check failed or timed out")
    finally:
        timer.cancel()
        if worker.poll() is None:
            worker.kill()
        worker.wait(timeout=5)
        if process:
            try:
                if win32event.WaitForSingleObject(process, 6000) != win32con.WAIT_OBJECT_0:
                    win32api.TerminateProcess(process, 1)
                    win32event.WaitForSingleObject(process, 5000)
                    raise RuntimeError("Hangul did not quit normally")
            finally:
                process.Close()


if __name__ == "__main__":
    reopen() if "--worker" in sys.argv else smoke()
