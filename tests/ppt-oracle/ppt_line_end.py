# -*- coding: utf-8 -*-
"""PowerPoint's line breaks around punctuation marks (bugs/slides-hangul-period-line-start.md).

    python -I tests/ppt-oracle/ppt_line_end.py lines <out.jsonl> [size-filter]
    python -I tests/ppt-oracle/ppt_line_end.py fonts <out.jsonl>

`lines`: one textbox per case, Pretendard bold, word wrap on, no autofit, default insets (7.2 pt left and right).
The text is PREFIX + MARK + TAIL, with the mark written once. The box width is swept in 2 pt steps (4 pt at 32 pt).
At each width PowerPoint's Lines are read and the mark is classified:
  start      the mark begins a line
  start+prev the previous character begins the line with the mark
  end        the mark ends a line and the line fits the inset width
  end+hang   the mark ends a line and the line is wider than the inset width (the mark hangs outside)
  mid        neither (the break is elsewhere)
Runs of equal classes are stored as [first_width, class] pairs.

`fonts`: which typeface PowerPoint draws Korean text with, read from COM (Font.NameFarEast) and from the PDF it exports.

PowerPoint runs as a new hidden instance (DispatchEx, windowless). A PowerPoint that the user already runs is never
attached to or closed. The new instance's process id is found by diffing the process list, and only that id is killed
if Quit does not end it. Needs pywin32 and PyMuPDF. Python: python -I.
"""
import json
import os
import subprocess
import sys
import tempfile
import time

import pythoncom
import win32com.client as wc

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
LAYOUT_BLANK = 7
MSO_TRUE, MSO_FALSE = -1, 0
TEXTBOX_LEFT, TEXTBOX_TOP = 80, 90
INSET = 7.2  # default left and right inset of a text box, pt

MARKS = {
    "closing": [".", ",", "!", "?", ")", "」", "』", "”", "…", '"'],
    "opening": ["(", "「", "『", "“"],
}
PREFIX_KO = "가나다라마바사아"
TAIL_KO = "차카타파하가나"
PREFIX_LA = "Revenuegrew"
TAIL_LA = " next words here"


def process_ids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq POWERPNT.EXE", "/NH", "/FO", "CSV"],
                         capture_output=True, text=True).stdout
    ids = set()
    for line in out.splitlines():
        parts = line.strip().strip('"').split('","')
        if len(parts) > 1 and parts[0].upper() == "POWERPNT.EXE":
            ids.add(int(parts[1]))
    return ids


def start():
    # Refuses to run while any PowerPoint is open: DispatchEx can attach to a running instance, which is the user's.
    before = process_ids()
    if before:
        sys.exit(f"PowerPoint is running ({sorted(before)}); not attaching. Run again when it is closed.")
    pythoncom.CoInitialize()
    app = wc.DispatchEx("PowerPoint.Application")
    if app.Presentations.Count != 0:
        sys.exit("attached to a PowerPoint that has presentations open; not touching it")
    app.DisplayAlerts = 1  # ppAlertsNone
    mine = set()
    for _ in range(30):
        mine = process_ids() - before
        if mine:
            break
        time.sleep(0.5)
    assert len(mine) == 1, f"could not identify the new PowerPoint process: {mine}"
    return app, mine.pop()


def stop(app, pid):
    try:
        app.Quit()
    except Exception:
        pass
    time.sleep(1)
    if pid in process_ids():
        subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)


def classify(lines, mark, prev, inner):
    """lines: [(text, bound_width)], mark: the single mark, prev: the character before it."""
    texts = [t.rstrip() for t, _ in lines]
    for (text, width), t in zip(lines, texts):
        if t.startswith(prev + mark):
            return "start+prev"
        if t.startswith(mark):
            return "start"
    for (text, width), t in zip(lines, texts):
        if t.endswith(mark):
            return "end+hang" if width > inner + 0.01 else "end"
    return "mid"


def case_text(prev_kind, mark):
    if prev_kind == "ko":
        return PREFIX_KO + mark + TAIL_KO, PREFIX_KO[-1]
    return PREFIX_LA + mark + TAIL_LA, PREFIX_LA[-1]


def sweep(app, pres, slide, size, prev_kind, mark, step):
    text, prev = case_text(prev_kind, mark)
    shp = slide.Shapes.AddTextbox(1, TEXTBOX_LEFT, TEXTBOX_TOP, 100, 60)
    try:
        tf = shp.TextFrame2
        tf.WordWrap = MSO_TRUE
        tf.AutoSize = 0
        tf.TextRange.Text = text
        f = tf.TextRange.Font
        f.Name, f.NameFarEast, f.Bold, f.Size = "Pretendard", "Pretendard", MSO_TRUE, size
        runs = []
        lo, hi = 40, int(size * 22)
        w = lo
        while w <= hi:
            shp.Width = w
            tr = tf.TextRange
            lines_obj = tr.Lines
            lines = [(lines_obj.Item(i).Text, 0.0) for i in range(1, lines_obj.Count + 1)]
            ends = [i for i, (t, _) in enumerate(lines) if t.rstrip().endswith(mark)]
            for i in ends:
                lines[i] = (lines[i][0], lines_obj.Item(i + 1).BoundWidth)
            cls = classify(lines, mark, prev, w - 2 * INSET)
            if not runs or runs[-1][1] != cls:
                runs.append([w, cls])
            w += step
        return runs
    finally:
        shp.Delete()


def run_lines(out_path, size_filter):
    app, pid = start()
    try:
        pres = app.Presentations.Add(MSO_FALSE)
        try:
            slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_BLANK))
            rows = []
            for size in (18, 32):
                if size_filter and str(size) != size_filter:
                    continue
                step = 2 if size == 18 else 4
                for kind, marks in MARKS.items():
                    for mark in marks:
                        preps = ["ko", "la"] if size == 18 else ["ko"]
                        for prev_kind in preps:
                            runs = sweep(app, pres, slide, size, prev_kind, mark, step)
                            rows.append({"size": size, "prev": prev_kind, "mark": mark, "kind": kind, "runs": runs})
                            print(size, prev_kind, mark, [r[1] for r in runs], flush=True)
            meta = {"meta": {"powerpoint": app.Version, "build": app.Build, "pid": pid,
                             "measured": time.strftime("%Y-%m-%d"), "generator": "tests/ppt-oracle/ppt_line_end.py lines",
                             "box": {"left": TEXTBOX_LEFT, "top": TEXTBOX_TOP, "inset_lr": INSET},
                             "font": "Pretendard Bold", "prefix": {"ko": PREFIX_KO, "la": PREFIX_LA},
                             "tail": {"ko": TAIL_KO, "la": TAIL_LA}}}
            with open(out_path, "w", encoding="utf-8") as f:
                f.write(json.dumps(meta, ensure_ascii=False) + "\n")
                for row in rows:
                    f.write(json.dumps(row, ensure_ascii=False) + "\n")
        finally:
            pres.Close()
    finally:
        stop(app, pid)


def run_fonts(out_path):
    """Korean run drawn with each font setting; reads COM NameFarEast and the typeface in the exported PDF."""
    import fitz  # PyMuPDF

    cases = [
        ("theme_default", {}, None),
        ("direct_latin", {"name": "Pretendard"}, None),
        ("direct_ea", {"name": "Pretendard", "ea": "Batang"}, None),
        ("theme_fonts", {}, {"latin": "Georgia", "ea": "Batang"}),
        ("theme_fonts_direct_latin", {"name": "Pretendard"}, {"latin": "Georgia", "ea": "Batang"}),
        ("theme_fonts_direct_ea", {"name": "Pretendard", "ea": "Pretendard"}, {"latin": "Georgia", "ea": "Batang"}),
        ("lang_en_us", {"name": "Pretendard", "lang": 1033}, None),
        ("lang_ko_kr", {"name": "Pretendard", "lang": 1042}, None),
    ]
    text = "분기 매출이 늘었다 Quarterly"
    app, pid = start()
    rows = []
    try:
        with tempfile.TemporaryDirectory() as scratch:
            for label, direct, theme in cases:
                pres = app.Presentations.Add(MSO_FALSE)
                try:
                    if theme:
                        scheme = pres.SlideMaster.Theme.ThemeFontScheme
                        scheme.MajorFont.Item(1).Name = theme["latin"]
                        scheme.MinorFont.Item(1).Name = theme["latin"]
                        scheme.MinorFont.Item(3).Name = theme["ea"]
                    slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_BLANK))
                    shp = slide.Shapes.AddTextbox(1, 80, 90, 600, 60)
                    tr = shp.TextFrame2.TextRange
                    tr.Text = text
                    if "name" in direct:
                        tr.Font.Name = direct["name"]
                    if "ea" in direct:
                        tr.Font.NameFarEast = direct["ea"]
                    if "lang" in direct:
                        tr.LanguageID = direct["lang"]
                    ko = tr.Characters(1, 5)
                    com = {"name": ko.Font.Name, "ea": ko.Font.NameFarEast, "lang": ko.LanguageID}
                    path = os.path.join(scratch, f"{label}.pdf")
                    pres.SaveAs(path, 32)  # ppSaveAsPDF
                    pdf_fonts = set()
                    doc = fitz.open(path)
                    for page in doc:
                        for block in page.get_text("dict")["blocks"]:
                            for line in block.get("lines", []):
                                for span in line["spans"]:
                                    if any("\uac00" <= ch <= "\ud7a3" for ch in span["text"]):
                                        pdf_fonts.add(span["font"])
                    doc.close()
                    rows.append({"case": label, "com": com, "pdf_korean_fonts": sorted(pdf_fonts)})
                    print(label, com, sorted(pdf_fonts), flush=True)
                finally:
                    pres.Close()
    finally:
        stop(app, pid)
    with open(out_path, "w", encoding="utf-8") as f:
        for row in rows:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")


def main(argv):
    if len(argv) < 3:
        sys.exit(__doc__)
    if argv[1] == "lines":
        run_lines(argv[2], argv[3] if len(argv) > 3 else None)
    elif argv[1] == "fonts":
        run_fonts(argv[2])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv)
