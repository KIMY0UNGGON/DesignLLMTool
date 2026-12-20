# -*- coding: utf-8 -*-
"""Word 16 oracle: the height of a line with a run of only spaces in a larger size (docs/office/word-balance-model.md §6 U2).

Word left a 20 pt run of one space out of the height of a TNR 12 / Batang 12 line (balance_cases.py `runsplit`). These cases
vary what the larger run holds and where it is. One DOCX per case, A4, margins 1 in, compatibility mode 15, no document grid,
each test paragraph one line between `B001 before` and `AFTER line`.

    python -I tests/word-oracle/spacerun_cases.py build DIR
    python -I tests/word-oracle/spacerun_cases.py measure DIR OUT.jsonl
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import docgrid_cases as D  # noqa: E402
import ealine_cases as E  # noqa: E402
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402


def run(text, size=12, latin="tnr", east="bat"):
    return E.r(text, latin=latin, east=east, size=size)


def tab(size):
    return f"<w:r>{E.rpr('tnr', 'bat', size)}<w:tab/></w:r>"


# (name, paragraph body): 12 pt TNR / Batang text around one larger run.
LINES = [
    ("mid", run("가") + run(" ", 20) + run("abc")),
    ("start", run(" ", 20) + run("abc def")),
    ("end", run("abc def") + run(" ", 20)),
    ("three", run("abc") + run("   ", 20) + run("def")),
    ("tab", run("abc") + tab(20) + run("def")),
    ("nbsp", run("abc") + run(" ", 20) + run("def")),
    ("ideo", run("abc") + run("　", 20) + run("def")),
    ("letter", run("abc") + run(" d", 20) + run("ef")),
    ("alone", run(" ", 20)),
    ("batang", run("abc") + run(" ", 20, "bat", "bat") + run("def")),
    ("big", run("abc") + run(" ", 40) + run("def")),
    ("small", run("abc", 20) + run(" ", 12) + run("def", 20)),
    ("two", run("abc") + run(" ", 20) + run("def") + run(" ", 28) + run("ghi")),
]


def case(name, body, after=""):
    c = L.case8(f"sr/{name}", "SR", {"line": name}, T.B001 + D.para(body) + after + T.AFTER, chars=True)
    c["styles_xml"] = D.styles()
    c["doc_grid"] = ""
    return c


def all_cases():
    out = [case(name, body) for name, body in LINES]
    # A line that wraps at the larger space run: the run ends the first line.
    words = " ".join(["abcdefgh"] * 9)
    out.append(case("wrap", run(words) + run(" ", 20) + run(" ".join(["ijklmnop"] * 4))))
    # The middle line in a paragraph of at-least 12 pt line spacing.
    out.append(case("atleast", "", D.para(run("abc") + run(" ", 20) + run("def"), line=240, rule="atLeast")))
    return out


def main():
    T.all_cases = all_cases
    T.write = D.write
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        T.build(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure":
        T.measure(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
        out = sys.argv[3]
        with open(out, encoding="utf-8") as f:
            lines = f.read().split("\n")
        lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/spacerun_cases.py measure", 1)
        with open(out, "w", encoding="utf-8", newline="\n") as f:
            f.write("\n".join(lines))
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
