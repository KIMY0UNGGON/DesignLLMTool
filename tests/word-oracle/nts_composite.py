"""Compare NTS test documents to the text spans in a private Word instance's PDFs.

    $env:DLT_NTS_DIR = <empty absolute scratch directory>
    cargo +1.93.1 test -p designllm-docx nts_composite
    py -I tests/word-oracle/nts_composite.py $env:DLT_NTS_DIR
"""
import json
import multiprocessing
from pathlib import Path
import sys


def export(directory, pipe):
    import pythoncom
    import win32com.client
    import win32process
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from layout_model_cases import dpi_info
    from hwp_form_cases import retry

    before = set(win32process.EnumProcesses())
    word = win32com.client.DispatchEx("Word.Application")
    if word.Visible or word.Documents.Count:
        raise RuntimeError("Expected a private, hidden instance with no documents")
    owned = False
    try:
        blank = retry(word.Documents.Add, pythoncom.Missing, False, 0, False)
        try:
            pid = win32process.GetWindowThreadProcessId(blank.Windows(1).Hwnd)[1]
            if not pid or pid in before:
                raise RuntimeError("Cannot confirm a new Word PID")
            owned = True
            pipe.send(pid)
        finally:
            blank.Close(0)
        word.DisplayAlerts = 0
        word.AutomationSecurity = 3
        print(word.Version, word.Build, word.LanguageSettings.LanguageID(2), dpi_info(), pid, flush=True)
        for path in sorted(directory.glob("kr-nts__*.docx")):
            doc = retry(word.Documents.Open, str(path), False, True, False, *([pythoncom.Missing] * 7), False, False)
            try:
                retry(doc.Repaginate)
                retry(doc.ExportAsFixedFormat, str(path.with_suffix(".pdf")), 17, False)
                print(path.stem, doc.CompatibilityMode, flush=True)
            finally:
                doc.Close(0)
    finally:
        if owned:
            word.Quit(0)


def lines(pages):
    # Every nonempty line in these forms has a unique label and a distinct baseline on its page.
    result = {}
    for page, spans in enumerate(pages, 1):
        rows = {}
        for x, y, fonts, text in sorted(spans, key=lambda s: s[:2]):
            if text.strip():
                rows.setdefault(y, []).append((x, fonts, text))
        for y, row in rows.items():
            key = "".join("".join(s[2].split()) for s in row)
            if key in result:
                raise ValueError(f"Repeated line {key!r}")
            fonts = {f for _, faces, _ in row for f in ([faces] if isinstance(faces, str) else faces)}
            result[key] = page, row[0][0], y, fonts
    return result


def compare(path, pages):
    product = json.loads(path.with_suffix(".product.json").read_text(encoding="utf-8"))
    word, got = lines(pages), lines(product)
    if word.keys() != got.keys():
        raise ValueError(f"{path.stem}: unmatched lines {word.keys() ^ got.keys()}")
    moved = sum(got[k][0] != word[k][0] for k in word)
    dx = max(abs(got[k][1] - word[k][1]) for k in word)
    fonts = sum(got[k][3] != word[k][3] for k in word)
    dy = [[got[k][2] - word[k][2] for k in word if got[k][0] == word[k][0] == p] for p in range(1, len(pages) + 1)]
    worst = max(abs(v) for page in dy for v in page)
    drift = max(max(page) - min(page) for page in dy if page)
    print(f"{path.stem} pages={len(product)}/{len(pages)} lines={len(word)} moved={moved} "
          f"max_dx={dx:.3f} max_dy={worst:.3f} drift={drift:.3f} different_font_names={fonts}")
    return len(product) == len(pages) and not moved and max(worst, drift) <= 0.5


def measure(directory):
    import win32api
    import win32event
    import win32con
    import pymupdf
    reader, writer = multiprocessing.Pipe(False)
    worker = multiprocessing.Process(target=export, args=(directory, writer))
    worker.start()
    writer.close()
    handle = None
    try:
        if not reader.poll(30):
            raise TimeoutError("Word startup")
        handle = win32api.OpenProcess(win32con.SYNCHRONIZE | win32con.PROCESS_TERMINATE, False, reader.recv())
        worker.join(90)
        if worker.exitcode != 0:
            raise RuntimeError(f"Word worker failed or timed out ({worker.exitcode})")
    finally:
        if worker.is_alive():
            worker.kill()
            worker.join(5)
        if handle and win32event.WaitForSingleObject(handle, 3000) == win32event.WAIT_TIMEOUT:
            win32api.TerminateProcess(handle, 1)

    results = []
    for path in sorted(directory.glob("kr-nts__*.docx")):
        with pymupdf.open(path.with_suffix(".pdf")) as pdf:
            pages = [[[round(x, 2), round(y, 2), s["font"], s["text"]]
                      for b in page.get_text("dict")["blocks"] for line in b.get("lines", [])
                      for s in line["spans"] for x, y in [s["origin"]]] for page in pdf]
        path.with_suffix(".word.json").write_text(json.dumps(pages, ensure_ascii=False), encoding="utf-8")
        results.append(compare(path, pages))
    if not results or not all(results):
        raise SystemExit("Missing composites or Word layout mismatch")


if __name__ == "__main__":
    measure(Path(sys.argv[1]).resolve())
