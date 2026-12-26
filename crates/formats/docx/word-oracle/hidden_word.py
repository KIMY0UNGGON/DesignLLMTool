"""Word's own hidden instance for the measurement scripts of this folder: only the instance started here is closed, and its PID
is killed only when it stays after Quit."""
import contextlib
import subprocess
import time
import zipfile

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111


def word_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq WINWORD.EXE", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(line.split('","')[1]) for line in out.splitlines() if line.startswith('"WINWORD')}


def retry(call, *args):
    for _ in range(100):
        try:
            return call(*args)
        except pythoncom.com_error as error:
            if error.hresult != RPC_E_CALL_REJECTED:
                raise
            time.sleep(0.1)
    raise RuntimeError("Word kept rejecting the call")


def basic(word, name):
    """Runs a WordBasic command, as the button of that name does."""
    commands = word.WordBasic._oleobj_
    return retry(commands.Invoke, commands.GetIDsOfNames(name), 0, pythoncom.DISPATCH_METHOD, False)


def part(path, name):
    with zipfile.ZipFile(path) as z:
        return z.read(name).decode("utf-8") if name in z.namelist() else ""


def document_xml(path):
    return part(path, "word/document.xml")


@contextlib.contextmanager
def word_instance():
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    try:
        yield word
    finally:
        try:
            word.Quit(0)
        except pythoncom.com_error:
            pass
        pythoncom.CoUninitialize()
        for _ in range(50):
            if pid not in word_pids():
                break
            time.sleep(0.1)
        else:
            if pid:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
