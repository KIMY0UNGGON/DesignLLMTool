# -*- coding: utf-8 -*-
"""Where Word 16 breaks the page in a table whose rows are tied by a vertical merge (w:vMerge) (bug record 308).

    python -I tests/word-oracle/vmerge_break_cases.py run DIR

Found in the corpus: kr-nts__10 (Korean NTS form) has a column merged down seven rows (r8..r14) near the bottom of page 1. Word
breaks the page between r13 and r14; the product moves the seven rows to page 2 as one block (5 pages, Word 4).

Every case: A4, 1 inch margins, 48 filler paragraphs (Arial 11, single), then a two-column table of 12 rows; column 2 holds
`r1`..`r12`, one line each, so the table crosses the bottom of page 1. One variable per case:
  ctrl       column 1: `M` in row 1, other cells empty, no merge
  vm         column 1 merged over the 12 rows (restart in row 1 with `M`, continue below)
  vm_cant    vm, and every row w:cantSplit
  vm_text    vm, the merged cell holds 12 paragraphs `m1`..`m12` instead of `M`
Measured: page and baseline of each `rK`, `M`, `mK` in Word's PDF.
Round 2: column 1 merged over rows 6..9 only, row 6 the last row that fits on page 1:
  lt_one     the merged cell holds `M` (one line, fits row 6)
  lt_top     it holds `m1`, `m2` (two lines; row 6 has room for one)
  lt_center  lt_top with w:vAlign center (its first line lies below row 6)
Hypotheses:
  H4  Word breaks below row 6 only when the first line of each merged cell that crosses the break fits above it; otherwise the
      break moves up to the row the cell starts in: lt_one and lt_top r6 on page 1 (lt_top m1 page 1, m2 page 2), lt_center r6
      on page 2
  H5  Word breaks inside a merged cell only when all of its content fits above the break: lt_top r6 on page 2 too
  H0  (product) the merged rows move to page 2 as one block: r1 on page 2 in vm
  H1  Word breaks between merged rows as between other rows: vm puts the same rows on page 1 as ctrl
  H2  cantSplit does not tie rows together: vm_cant breaks where vm breaks
  H3  the merged cell's text splits with its rows: in vm_text the `mK` below the break go to page 2, and `m1`..`mK` on page 1
      keep the baselines of `r1`..`rK` (each paragraph as tall as a row's line)
Measured 2026-12-19: ctrl, vm, vm_cant r1..r6 page 1, r7..r12 page 2 (r7 82.8): H0 0/3, H1 3/3, H2 1/1; vm_text m6 page 1 753.34,
m7 page 2 82.8: H3 1/1. Round 2: r6 on page 1 in all three; lt_top and lt_center m1 page 1 755.86, m2 page 2 82.8: H4 2/3
(lt_center: a merged cell split by the break starts its content at the top of its first piece in spite of w:vAlign center),
H5 0/1.
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import body_level_cases as BL  # noqa: E402
import justify_break_cases as JB  # noqa: E402

ROWS = 12
FILL = 48


def para(text):
    return f'<w:p><w:r><w:t>{text}</w:t></w:r></w:p>' if text else '<w:p/>'


def table(merge, cant, merged_text):
    rows = []
    for k in range(1, ROWS + 1):
        trpr = '<w:trPr><w:cantSplit/></w:trPr>' if cant else ''
        if merge:
            vm = '<w:vMerge w:val="restart"/>' if k == 1 else '<w:vMerge/>'
            first = "".join(para(t) for t in merged_text) if k == 1 else para("")
        else:
            vm = ''
            first = para("M" if k == 1 else "")
        rows.append(f'<w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/>{vm}</w:tcPr>{first}</w:tc>'
                    f'<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{para(f"r{k}")}</w:tc></w:tr>')
    borders = ('<w:tblBorders>' + "".join(f'<w:{e} w:val="single" w:sz="4" w:space="0" w:color="auto"/>'
                                          for e in ("top", "left", "bottom", "right", "insideH", "insideV")) + '</w:tblBorders>')
    return (f'<w:tbl><w:tblPr><w:tblW w:w="6000" w:type="dxa"/>{borders}</w:tblPr><w:tblGrid><w:gridCol w:w="3000"/>'
            f'<w:gridCol w:w="3000"/></w:tblGrid>{"".join(rows)}</w:tbl>')


def late_table(merged_text, valign=""):
    """Column 1 merged over rows 6..9 only (restart in row 6, the last row that fits on page 1), other rows unmerged."""
    rows = []
    for k in range(1, ROWS + 1):
        if k == 6:
            vm, first = f'<w:vMerge w:val="restart"/>{valign}', "".join(para(t) for t in merged_text)
        elif 6 < k <= 9:
            vm, first = '<w:vMerge/>', para("")
        else:
            vm, first = '', para("")
        rows.append(f'<w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/>{vm}</w:tcPr>{first}</w:tc>'
                    f'<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{para(f"r{k}")}</w:tc></w:tr>')
    return table(False, False, ["M"]).split("<w:tr>")[0] + "".join(rows) + "</w:tbl>"


FILLER = "".join(para(f"f{k}") for k in range(1, FILL + 1))
CASES = {
    "ctrl": FILLER + table(False, False, ["M"]) + para("") + BL.LAST,
    "vm": FILLER + table(True, False, ["M"]) + para("") + BL.LAST,
    "vm_cant": FILLER + table(True, True, ["M"]) + para("") + BL.LAST,
    "vm_text": FILLER + table(True, False, [f"m{k}" for k in range(1, ROWS + 1)]) + para("") + BL.LAST,
    # Round 2 (kr-nts__13: Word moves the row a merged cell starts in to page 2 although the row fits on page 1).
    "lt_one": FILLER + late_table(["M"]) + para("") + BL.LAST,
    "lt_top": FILLER + late_table(["m1", "m2"]) + para("") + BL.LAST,
    "lt_center": FILLER + late_table(["m1", "m2"], '<w:vAlign w:val="center"/>') + para("") + BL.LAST,
}


def export(directory):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance; a running Word is not touched
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for cid, body in CASES.items():
            path = os.path.abspath(os.path.join(directory, f"vm_{cid}.docx"))
            BL.write(path, body)
            doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
            finally:
                JB.retry(doc.Close, SaveChanges=0)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


def score(directory):
    for cid in CASES:
        _, got = BL.lines(os.path.join(directory, f"vm_{cid}.pdf"))
        cells = {k: v for k, v in got.items() if k[0] in "rmM"}
        page1 = sorted((k for k, v in cells.items() if v[0] == 1), key=lambda k: cells[k][1])
        page2 = sorted((k for k, v in cells.items() if v[0] == 2), key=lambda k: cells[k][1])
        print(f"{cid:8} page1 {' '.join(f'{k}@{cells[k][1]}' for k in page1)}")
        print(f"{'':8} page2 {' '.join(f'{k}@{cells[k][1]}' for k in page2)}")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "run":
        export(sys.argv[2])
        score(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "score":
        score(sys.argv[2])
    else:
        print(__doc__)
