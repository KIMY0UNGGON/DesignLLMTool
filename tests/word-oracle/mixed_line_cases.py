# -*- coding: utf-8 -*-
"""Word 16 line height of paragraphs that mix Hangul and Latin text (docs/office/word-ealine-model.md §9, bug 275).

    python -I tests/word-oracle/mixed_line_cases.py measure DIR OUT.jsonl
    python -I tests/word-oracle/mixed_line_cases.py summary OUT.jsonl

Every case is one DOCX (A4, margins 1 in): `B001 before` (TNR 12, 8 pt after), one test paragraph of three lines (Calibri ascii and
hAnsi, Malgun Gothic eastAsia, 11 pt, left aligned, no space before or after, a mark of the same font), `AFTER line` (TNR 12).
One variable per case against `m160_one` (one run, 1.6 multiple, Hangul only on line 1): the run split at the Hangul/Latin
boundary, the line rule (single, at least 16 pt, exact 20 pt), Hangul on the last line, Hangul only on the middle line, and a
Latin-only paragraph whose first two words are 20 pt (font size instead of face).

The summary prints, per case, each line's baseline pitch to the next line (AFTER after the last), whether the line holds Hangul, and
the pitch the two hypotheses predict: H1 every line is the line of the faces and sizes drawing its own characters (Calibri for a
Latin-only line, Malgun Gothic for a line with Hangul, Calibri 20 for the line of the 20 pt run); H0 every line is the line of the
whole run or paragraph (Malgun Gothic once the run holds Hangul, Calibri 20 once the paragraph holds the 20 pt run).
"""
import json
import os
import struct
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ealine_cases as E  # noqa: E402
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

RPC_REJECTED = (-2147418111, -2147417846)
SIZE = 11
KO = "한글과 영어가 섞인 문단입니다. 이 줄에는 한글이 있습니다. "
EN = ("The rest of this paragraph is written in English only so that the second and the third lines hold no Hangul at all "
      "and Word can measure their height alone without any help. Final words end here.")
EN_MID = "Opening words in English fill the first line of this paragraph completely before any Hangul text appears here. "
KO_MID = "가운데 줄에는 한글이 들어 있습니다. "
EN_END = "Closing English words come after that and fill the last line of the paragraph alone right here."
BIG = "Large words "
SPACING = {"m160": ("384", "auto"), "single": ("240", "auto"), "atleast16": ("320", "atLeast"), "exact20": ("400", "exact")}


def rpr(size=SIZE):
    return f'<w:rPr>{E.rfonts("cal", "mal")}<w:sz w:val="{2 * size}"/><w:szCs w:val="{2 * size}"/></w:rPr>'


def run(text, size=SIZE):
    return f'<w:r>{rpr(size)}<w:t xml:space="preserve">{L.escape(text)}</w:t></w:r>'


def para(runs, spacing="m160"):
    line, rule = SPACING[spacing]
    ppr = f'<w:spacing w:before="0" w:after="0" w:line="{line}" w:lineRule="{rule}"/><w:jc w:val="left"/>{rpr()}'
    return f"<w:p><w:pPr>{ppr}</w:pPr>{''.join(run(*t) if isinstance(t, tuple) else run(t) for t in runs)}</w:p>"


def case(cid, params, test):
    c = L.case8(f"mix/{cid}", "MIX", params, T.B001 + test + T.AFTER, chars=True)
    c["styles_xml"] = E.styles()
    return c


def all_cases():
    return [
        case("m160_one", {"runs": 1, "spacing": "m160", "hangul": "line1"}, para([KO + EN])),
        case("m160_two", {"runs": 2, "spacing": "m160", "hangul": "line1"}, para([KO, EN])),
        case("single_one", {"runs": 1, "spacing": "single", "hangul": "line1"}, para([KO + EN], "single")),
        case("atleast16_one", {"runs": 1, "spacing": "atleast16", "hangul": "line1"}, para([KO + EN], "atleast16")),
        case("exact20_one", {"runs": 1, "spacing": "exact20", "hangul": "line1"}, para([KO + EN], "exact20")),
        case("m160_ko_last", {"runs": 1, "spacing": "m160", "hangul": "line1+last"}, para([KO + EN + " 끝입니다."])),
        case("m160_size20", {"runs": 2, "spacing": "m160", "hangul": "none", "large": "line1"}, para([(BIG, 20), EN])),
        case("m160_mid", {"runs": 1, "spacing": "m160", "hangul": "line2"}, para([EN_MID + KO_MID + EN_END])),
    ]


def os2(path):
    """usWinAscent, usWinDescent and unitsPerEm of a TrueType font."""
    with open(path, "rb") as f:
        data = f.read()
    if data[:4] == b"ttcf":
        data_off = struct.unpack(">I", data[12:16])[0]
    else:
        data_off = 0
    count = struct.unpack(">H", data[data_off + 4:data_off + 6])[0]
    tables = {}
    for i in range(count):
        rec = data[data_off + 12 + 16 * i:data_off + 28 + 16 * i]
        tables[rec[:4]] = struct.unpack(">I", rec[8:12])[0]
    upem = struct.unpack(">H", data[tables[b"head"] + 18:tables[b"head"] + 20])[0]
    o = tables[b"OS/2"]
    win_ascent, win_descent = struct.unpack(">HH", data[o + 74:o + 78])
    return win_ascent, win_descent, upem


def faces():
    """(above, below) of the single line at SIZE: Calibri (hhea line, winDescent below), Malgun Gothic (1.3 x Windows height)."""
    cal_line, cal_d = SIZE * 2500 / 2048, SIZE * 550 / 2048
    wa, wd, upem = os2(r"C:\Windows\Fonts\malgun.ttf")
    win = wa + wd
    line = -(-13 * win // 10)
    mal_line = SIZE * line / upem
    mal_d = SIZE * (2 * wd + line - win) / (2 * upem)
    big = 20 / SIZE
    return {"C": (cal_line - cal_d, cal_d), "M": (mal_line - mal_d, mal_d), "B": ((cal_line - cal_d) * big, cal_d * big)}


def box(kind, spacing):
    """(above, below) of a line of face `kind` under the paragraph's line rule (word-layout-model.md §4.1)."""
    above, below = faces()[kind]
    h = above + below
    if spacing == "m160":
        return above, below + 0.6 * h
    if spacing == "atleast16":
        return above + max(0.0, 16 - h), below
    if spacing == "exact20":
        return 16.0, 4.0
    return above, below


def retry(f, tries=40):
    for _ in range(tries):
        try:
            return f()
        except Exception as e:  # pywintypes.com_error
            if getattr(e, "hresult", None) in RPC_REJECTED or (e.args and e.args[0] in RPC_REJECTED):
                time.sleep(0.5)
                continue
            raise
    return f()


def measure(directory, out):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance; a running Word is never used
    word.Visible = False
    word.DisplayAlerts = 0
    records = []
    try:
        meta = {"word": retry(lambda: word.Version), "build": retry(lambda: word.Build), "date": time.strftime("%Y-%m-%d"),
                "generator": "tests/word-oracle/mixed_line_cases.py measure"}
        for c in all_cases():
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            E.write(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            doc = retry(lambda: word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                                    Visible=False, OpenAndRepair=False, NoEncodingDialog=True))
            try:
                retry(doc.Repaginate)
                retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                                      Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                                      DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False))
            finally:
                retry(lambda: doc.Close(SaveChanges=0))
            rec = {"id": c["id"], "params": c["params"]}
            rec.update(L.read_pdf8(pdf, c))
            records.append(rec)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def has_hangul(text):
    return any("\uac00" <= ch <= "\ud7a3" for ch in text)


def summary(path):
    tnr_above = 13.80 - 12 * 443 / 2048
    held = {"H1": 0, "H0": 0}
    total = 0
    with open(path, encoding="utf-8") as f:
        rows = [json.loads(x) for x in f if x.strip()][1:]
    for rec in rows:
        spacing = rec["params"]["spacing"]
        lines = [(ln["w"][0][2], "".join(w[0] for w in ln["w"])) for ln in rec["lines"]]
        test = lines[1:-1]
        after_y = lines[-1][0]
        kinds = ["M" if has_hangul(t) else "B" if t.startswith("Large") else "C" for _, t in test]
        run_kind = "M" if "M" in kinds else "B" if "B" in kinds else "C"
        out = []
        for i, (y, _) in enumerate(test):
            nxt = test[i + 1][0] if i + 1 < len(test) else after_y
            pitch = nxt - y
            above_next = (lambda k: box(k, spacing)[0]) if i + 1 < len(test) else (lambda k: tnr_above)
            nk = kinds[i + 1] if i + 1 < len(test) else None
            h1 = box(kinds[i], spacing)[1] + (above_next(nk) if nk else tnr_above)
            h0 = box(run_kind, spacing)[1] + (box(run_kind, spacing)[0] if nk else tnr_above)
            ok1, ok0 = abs(pitch - h1) < 0.25, abs(pitch - h0) < 0.25
            if abs(h1 - h0) >= 0.25:
                total += 1
                held["H1"] += ok1
                held["H0"] += ok0
            out.append(f"L{i + 1}{kinds[i]} {pitch:6.2f} (H1 {h1:6.2f}{'*' if ok1 else ' '} H0 {h0:6.2f}{'*' if ok0 else ' '})")
        print(f"{rec['id']:<20} lines {len(test)}  " + "  ".join(out))
    print(f"discriminating pitches {total}: H1 held {held['H1']}, H0 held {held['H0']} (* = within 0.25 pt)")


def main():
    if len(sys.argv) == 4 and sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3])
        summary(sys.argv[3])
    elif len(sys.argv) == 3 and sys.argv[1] == "summary":
        summary(sys.argv[2])
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
