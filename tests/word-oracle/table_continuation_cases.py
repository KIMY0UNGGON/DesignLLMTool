# -*- coding: utf-8 -*-
"""Word's PDF print positions of the table cases that the screen replay lists as known differences (record 186).

    python -I tests/word-oracle/table_continuation_cases.py measure OUT.jsonl CASE_ID [CASE_ID ...]
    python -I tests/word-oracle/table_continuation_cases.py compare OUT.jsonl YDUMP.jsonl

`measure` builds each case of word_axes.py (same parts, read only), reads Information(3) and Information(6) of every marked
line, exports the document to PDF and records the PyMuPDF origin (baseline) of each marked line. Word runs in its own
DispatchEx instance, invisible, read-only, and quits in `finally`.

`compare` reads the product's unsnapped line tops from a replay dump (`DLT_WORD_AXES_Y_OUT=YDUMP.jsonl`, cargo test
`word_axes_known_differences_only`) and prints, per case, the lines where a page starts or where the gap to the previous line
differs from Word's print by more than 0.12 pt. The PDF top is the baseline minus the font offset: the median of the
paragraph lines of the same font (the offset is not measured per font size).

The PDF is independent of the display DPI; the screen values (Information) are read at the display DPI of the run, which the
output records in its first line (`dpi`). Do not compare them with a recording of another DPI.
"""
import ctypes
import json
import os
import re
import statistics
import sys
import tempfile

HARNESS = os.path.dirname(os.path.abspath(__file__))


def dpi_info():
    user32 = ctypes.windll.user32
    gdi32 = ctypes.windll.gdi32
    hdc = user32.GetDC(0)
    logpix = gdi32.GetDeviceCaps(hdc, 88)
    user32.ReleaseDC(0, hdc)
    return {"logpixelsy": logpix, "get_dpi_for_system": user32.GetDpiForSystem()}


def measure(out, wanted):
    sys.path.insert(0, HARNESS)
    import pymupdf
    import pythoncom
    import win32com.client as wc
    import word_axes as wa

    cases = {c["id"]: c for c in wa.all_cases()}
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")
    word.Visible = False
    word.DisplayAlerts = 0
    results = [{"meta": {"word": word.Version, "build": word.Build, "dpi": dpi_info(), "cases": wanted}}]
    try:
        with tempfile.TemporaryDirectory() as scratch:
            for cid in wanted:
                case = cases[cid]
                path = os.path.join(scratch, "case.docx")
                wa.write_docx(wa.build_parts(case["doc"]), path)
                doc = wa.open_doc(word, path)
                try:
                    doc.Repaginate()
                    info = {}
                    for p in doc.Paragraphs:
                        text = p.Range.Text
                        m = wa.MARKER.match(text.lstrip("\x0c"))
                        if m:
                            offset = text.index(m.group(1))
                            start = doc.Range(p.Range.Start + offset, p.Range.Start + offset)
                            info[m.group(1)] = {"page": start.Information(3), "y": round(start.Information(6), 4)}
                    pdf = os.path.join(scratch, "case.pdf")
                    doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                            Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                            DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
                finally:
                    wa.close(doc)
                base = {}
                with pymupdf.open(pdf) as d:
                    for pno, page in enumerate(d, start=1):
                        for block in page.get_text("dict")["blocks"]:
                            for line in block.get("lines", []):
                                for span in line["spans"]:
                                    mm = re.match(r"^(P\d{3}|R\d{2}C\d)", span["text"])
                                    if mm and mm.group(1) not in base:
                                        base[mm.group(1)] = {"pdf_page": pno, "baseline": round(span["origin"][1], 4),
                                                             "font": span["font"], "size": span["size"]}
                results.append({"id": cid, "markers": case["markers"], "info": info, "pdf": base})
                print(cid, len(info), len(base), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8") as f:
        for r in results:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def compare(measured, ydump):
    rows = {(r["id"], r["marker"]): r for r in map(json.loads, open(ydump, encoding="utf-8"))}
    cases = [json.loads(line) for line in open(measured, encoding="utf-8")][1:]
    offsets = {}
    for c in cases:
        for m in c["markers"]:
            if m.startswith("P") and m in c["pdf"] and (c["id"], m) in rows:
                offsets.setdefault(c["pdf"][m]["font"], []).append(c["pdf"][m]["baseline"] - rows[(c["id"], m)]["product_y"])
    offset = {k: statistics.median(v) for k, v in offsets.items()}
    for c in cases:
        print("==", c["id"])
        lines, last_key = [], None
        for m in c["markers"]:
            if (c["id"], m) not in rows or m not in c["pdf"]:
                continue
            b, p = c["pdf"][m], rows[(c["id"], m)]
            if (round(p["product_y"], 4), b["pdf_page"]) == last_key:
                continue  # another cell of the same row
            last_key = (round(p["product_y"], 4), b["pdf_page"])
            lines.append((m, b["pdf_page"], b["baseline"] - offset[b["font"]], p["product_y"], p["product_page"]))
        prev = None
        for m, pg, pdf_top, prod, prod_page in lines:
            new_page = prev is None or prev[1] != pg
            if new_page or abs((pdf_top - prev[2]) - (prod - prev[3])) > 0.12:
                gap = "" if new_page else f"gap pdf {pdf_top - prev[2]:.2f} prod {prod - prev[3]:.2f}"
                print(f"  {m} pdf page {pg} (product {prod_page}) pdf_top {pdf_top:.2f} product {prod:.2f} "
                      f"diff {pdf_top - prod:+.2f} {'NEWPAGE' if new_page else ''} {gap}")
            prev = (m, pg, pdf_top, prod)


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3:])
    elif len(sys.argv) == 4 and sys.argv[1] == "compare":
        compare(sys.argv[2], sys.argv[3])
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
