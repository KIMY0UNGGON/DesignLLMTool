# -*- coding: utf-8 -*-
"""Word 16 tab stop matrix (docs/office/word-tab-model.md): custom tab stops (w:tabs) of paragraphs, their alignment, leaders,
bar tabs, default stops around them, the hanging indent stop, stops past the margins, style inheritance, justified lines, table
cells, headers.

    python -I tests/word-oracle/tab_cases.py build DIR
    python -I tests/word-oracle/tab_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX (A4, margins 1 in, TNR 12, compatibility mode 15, w:defaultTabStop 720): `B001 before` (8 pt after), the
test paragraph(s), `AFTER line`. The PDF is read as layout_model_cases.py measure9 reads it: words with x (`lines`), every character
of page 1 with its origin and advance (`chars`), and the drawings (`drawings`, for bar tabs and leaders).
"""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import layout_model_cases as L  # noqa: E402

TAB = L.TAB8
AFTER = L.AFTER8
B001 = L.B001_8


def runs(*parts, font="tnr", size=12):
    """Runs of `parts`: "\\t" is a tab run (TNR 12), "\\n" a line break, other text a run in `font` at `size`."""
    out = []
    for p in parts:
        if p == "\t":
            out.append(TAB)
        elif p == "\n":
            out.append(L.BR8)
        elif font == "tnr" and size == 12:
            out.append(L.r8(p))
        else:
            out.append(L.run(p, font, size))
    return "".join(out)


def tab_run(font, size):
    """A tab run in `font` at `size` (the leader's font)."""
    return f'<w:r><w:rPr>{L.fonts_xml(font)}<w:sz w:val="{L.half(size)}"/><w:szCs w:val="{L.half(size)}"/></w:rPr><w:tab/></w:r>'


def tabs_xml(tabs):
    """w:tabs of [(val, pos) or (val, pos, leader)]."""
    if not tabs:
        return ""
    items = "".join(f'<w:tab w:val="{t[0]}"' + (f' w:leader="{t[2]}"' if len(t) > 2 else "") + f' w:pos="{t[1]}"/>' for t in tabs)
    return f"<w:tabs>{items}</w:tabs>"


def p(body, tabs=None, ind=None, jc=None, style=None):
    """A paragraph: w:pStyle `style`, w:tabs `tabs`, single spacing without space, w:ind `ind` (twips), w:jc, a TNR 12 mark."""
    attrs = "".join(f' w:{k}="{v}"' for k, v in (ind or {}).items())
    ppr = ((f'<w:pStyle w:val="{style}"/>' if style else "") + tabs_xml(tabs)
           + '<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>'
           + (f"<w:ind{attrs}/>" if attrs else "") + (f'<w:jc w:val="{jc}"/>' if jc else "") + L.mark8())
    return f"<w:p><w:pPr>{ppr}</w:pPr>{body}</w:p>"


def pstyle(sid, tabs=None, based=None):
    return (f'<w:style w:type="paragraph" w:customStyle="1" w:styleId="{sid}"><w:name w:val="{sid}"/>'
            + f'<w:basedOn w:val="{based or "Normal"}"/><w:pPr>{tabs_xml(tabs)}</w:pPr></w:style>')


def case(cid, params, test, **extra):
    c = L.case8(f"tab/{cid}", "TAB", params, B001 + test + AFTER, chars=True)
    c.update(extra)
    return c


A30 = "A" * 30
A22 = "A" * 22


def fam_align():
    out = []
    for val in ("left", "center", "right", "decimal"):
        out.append(case(f"align/{val}", {"tabs": [[val, 4320]]}, p(runs("A001", "\t", "X001 word"), [(val, 4320)])))
        out.append(case(f"align/{val}_over", {"tabs": [[val, 4320]], "prefix": "30 A"}, p(runs(A30, "\t", "X001 word"), [(val, 4320)])))
        out.append(case(f"align/{val}_near", {"tabs": [[val, 4320]], "prefix": "22 A"}, p(runs(A22, "\t", "X001 word"), [(val, 4320)])))
    for name, text in (("nodot", "12345"), ("two", "1.2.3"), ("word", "abc def"), ("comma", "1,234.5"), ("lead", "X.5 rest"),
                       ("long", "123456789.25")):
        out.append(case(f"decimal/{name}", {"tabs": [["decimal", 4320]], "text": text}, p(runs("A001", "\t", text), [("decimal", 4320)])))
    for val in ("right", "center"):
        out.append(case(f"align/{val}_trail", {"tabs": [[val, 4320]], "text": "X001 + 3 spaces"},
                        p(runs("A001", "\t", "X001   "), [(val, 4320)])))
    out.append(case("align/right_then_left", {"tabs": [["right", 4320], ["left", 6480]]},
                    p(runs("A001", "\t", "X001", "\t", "Y001"), [("right", 4320), ("left", 6480)])))
    out.append(case("align/center_then_right", {"tabs": [["center", 4320], ["right", 8640]]},
                    p(runs("A001", "\t", "X001 middle", "\t", "Y001"), [("center", 4320), ("right", 8640)])))
    out.append(case("align/header", {"tabs": [["center", 4513], ["right", 9026]]},
                    p(runs("L001", "\t", "C001", "\t", "R001"), [("center", 4513), ("right", 9026)])))
    return out


def fam_default():
    out = []
    for name, tabs, parts in (
        ("none", None, ("A", "\t", "B001", "\t", "C001")),
        ("after1000", [("left", 1000)], ("A", "\t", "B001", "\t", "C001", "\t", "D001")),
        ("before3000", [("left", 3000)], ("A", "\t", "B001", "\t", "C001")),
        ("center3000", [("center", 3000)], ("A", "\t", "B001", "\t", "C001")),
        ("two", [("left", 2000), ("left", 5000)], ("A", "\t", "B001", "\t", "C001", "\t", "D001", "\t", "E001")),
        ("past", [("left", 1000)], ("AAAAAAAAAA", "\t", "B001", "\t", "C001")),
        ("clear720", [("clear", 720)], ("A", "\t", "B001", "\t", "C001")),
        ("consec", [("left", 2000), ("left", 4000)], ("A", "\t", "\t", "B001")),
        ("right_next", [("right", 4000)], ("A", "\t", "B001", "\t", "C001")),
    ):
        out.append(case(f"default/{name}", {"tabs": tabs}, p(runs(*parts), tabs)))
    return out


def fam_hang():
    out = []
    for name, ind, tabs in (
        ("plain", {"left": 1440, "hanging": 720}, None),
        ("custom_before", {"left": 1440, "hanging": 720}, [("left", 1000)]),
        ("custom_after", {"left": 1440, "hanging": 720}, [("left", 2500)]),
        ("firstline", {"left": 720, "firstLine": 720}, None),
        ("left_only", {"left": 1440}, None),
        ("hang_past", {"left": 1440, "hanging": 720}, None),
    ):
        first = "AAAAAAAAAA" if name == "hang_past" else "A"
        out.append(case(f"hang/{name}", {"ind": ind, "tabs": tabs}, p(runs(first, "\t", "B001", "\t", "C001"), tabs, ind)))
    return out


def fam_margin():
    out = []
    A50, A52 = "A" * 50, "A" * 52
    for name, tabs, ind, parts in (
        ("left_beyond", [("left", 10000)], None, ("A001", "\t", "B001")),
        ("right_beyond", [("right", 10000)], None, ("A001", "\t", "B001")),
        ("center_beyond", [("center", 10000)], None, ("A001", "\t", "B001")),
        ("right_at", [("right", 9026)], None, ("A001", "\t", "B001")),
        ("right_ind", [("right", 9026)], {"right": 1440}, ("A001", "\t", "B001")),
        ("right_ind_inside", [("right", 7586)], {"right": 1440}, ("A001", "\t", "B001")),
        ("left_ind_beyond", [("left", 8000)], {"right": 1440}, ("A001", "\t", "B001")),
        ("no_stop", None, None, (A50, "\t", "B001")),
        ("no_stop_wrap", None, None, (A52, "\t", "B001")),
        ("no_stop_ind", None, {"right": 1440}, ("A" * 40, "\t", "B001")),
    ):
        out.append(case(f"margin/{name}", {"tabs": tabs, "ind": ind}, p(runs(*parts), tabs, ind)))
    return out


def fam_leader():
    out = []
    for leader in ("dot", "hyphen", "underscore", "heavy", "middleDot", "none"):
        out.append(case(f"leader/{leader}", {"tabs": [["right", 8640, leader]]}, p(runs("Chapter", "\t", "12"), [("right", 8640, leader)])))
    out.append(case("leader/left", {"tabs": [["left", 6000, "dot"]]}, p(runs("A001", "\t", "B001"), [("left", 6000, "dot")])))
    out.append(case("leader/center", {"tabs": [["center", 6000, "dot"]]}, p(runs("A001", "\t", "B001"), [("center", 6000, "dot")])))
    for name, font, size in (("cal11", "cal", 11), ("tnr20", "tnr", 20)):
        body = L.r8("Chapter") + tab_run(font, size) + L.r8("12")
        out.append(case(f"leader/run_{name}", {"tabs": [["right", 8640, "dot"]], "tab_run": [font, size]}, p(body, [("right", 8640, "dot")])))
    return out


def fam_bar():
    out = []
    out.append(case("bar/with_left", {"tabs": [["bar", 2880], ["left", 4320]]}, p(runs("A001", "\t", "B001"), [("bar", 2880), ("left", 4320)])))
    out.append(case("bar/only", {"tabs": [["bar", 2880]]}, p(runs("A001", "\t", "B001", "\t", "C001"), [("bar", 2880)])))
    out.append(case("bar/two_lines", {"tabs": [["bar", 2880]]}, p(runs("A001", "\n", "B001"), [("bar", 2880)])))
    out.append(case("bar/no_tab", {"tabs": [["bar", 2880]]}, p(runs("A001 B001"), [("bar", 2880)])))
    return out


def fam_style():
    out = []
    s1 = pstyle("TabA", [("center", 4513), ("right", 9026)])
    s2 = pstyle("TabB", [("clear", 9026), ("left", 6000)], based="TabA")
    styles = s1 + s2
    lcr = runs("L001", "\t", "C001", "\t", "R001")
    for name, tabs, sid in (
        ("basic", None, "TabA"),
        ("clear", [("clear", 4513)], "TabA"),
        ("add", [("left", 2000)], "TabA"),
        ("based", None, "TabB"),
        ("move", [("clear", 9026), ("right", 8000)], "TabA"),
    ):
        out.append(case(f"style/{name}", {"style": sid, "tabs": tabs}, p(lcr, tabs, style=sid), styles_extra=styles))
    default_tabs = L.styles_xml("tnr", 12).replace('<w:pPrDefault><w:pPr>', '<w:pPrDefault><w:pPr><w:tabs><w:tab w:val="left" w:pos="3000"/></w:tabs>', 1)
    out.append(case("style/docdefault", {"pPrDefault tabs": [["left", 3000]]}, p(runs("A", "\t", "B001", "\t", "C001")), styles_xml=default_tabs))
    return out


def fam_justify():
    out = []
    words = " ".join(f"W{k:03d}" for k in range(1, 31))
    out.append(case("justify/tab_first", {"jc": "both", "tabs": [["left", 2880]]}, p(runs("A001", "\t", words), [("left", 2880)], jc="both")))
    out.append(case("justify/tab_mid", {"jc": "both", "tabs": [["left", 4320]]},
                    p(runs("V001 V002 V003", "\t", words), [("left", 4320)], jc="both")))
    out.append(case("justify/center_jc", {"jc": "center", "tabs": [["left", 2880]]}, p(runs("A001", "\t", "B001"), [("left", 2880)], jc="center")))
    out.append(case("justify/right_jc", {"jc": "right", "tabs": [["left", 2880]]}, p(runs("A001", "\t", "B001"), [("left", 2880)], jc="right")))
    out.append(case("justify/wrap_after_tab", {"tabs": [["left", 4320]]}, p(runs("A001", "\t", words), [("left", 4320)])))
    return out


def fam_cell():
    out = []
    c1 = p(runs("A", "\t", "B001"), [("left", 1000)])
    c2 = p(runs("A001", "\t", "C001"), [("right", 5000)])
    tb = L.table4([{"cells": [{"paras": [c1], "shade": L.SHADE4}, {"paras": [c2]}]}], [3000, 6000])
    out.append(case("cell/stops", {"cells": [[3000, [["left", 1000]]], [6000, [["right", 5000]]]]}, tb))
    c1 = p(runs("A", "\t", "B001"), [("right", 4000)])
    tb = L.table4([{"cells": [{"paras": [c1], "shade": L.SHADE4}, {"paras": [p(runs("R01C2 cell"))]}]}], [3000, 6000])
    out.append(case("cell/beyond", {"cells": [[3000, [["right", 4000]]]]}, tb))
    c1 = p(runs("A", "\t", "B001"))
    tb = L.table4([{"cells": [{"paras": [c1], "shade": L.SHADE4}, {"paras": [p(runs("R01C2 cell"))]}]}], [3000, 6000])
    out.append(case("cell/default", {"cells": [[3000, None]]}, tb))
    return out


def fam_font():
    out = []
    out.append(case("font/mal", {"tabs": [["right", 4320]], "font": "mal 12"},
                    p(runs("가나", font="mal") + TAB + runs("다라", font="mal"), [("right", 4320)])))
    out.append(case("font/cal", {"tabs": [["center", 4320]], "font": "cal 11"},
                    p(runs("A001", font="cal", size=11) + tab_run("cal", 11) + runs("X001 word", font="cal", size=11), [("center", 4320)])))
    out.append(case("font/tnr20_tab", {"tabs": None, "tab_run": ["tnr", 20]}, p(L.r8("A") + tab_run("tnr", 20) + L.r8("B001"))))
    return out


def fam_header():
    head = p(runs("L001", "\t", "C001", "\t", "R001"), [("center", 4513), ("right", 9026)])
    return [case("header/lcr", {"where": "default header", "tabs": [["center", 4513], ["right", 9026]]}, "", header=head)]


def all_cases():
    return (fam_align() + fam_default() + fam_hang() + fam_margin() + fam_leader() + fam_bar() + fam_style() + fam_justify()
            + fam_cell() + fam_font() + fam_header())


def write(path, c):
    L.write_docx8(path, c)


def build(directory):
    os.makedirs(directory, exist_ok=True)
    for c in all_cases():
        write(os.path.join(directory, c["id"].replace("/", "_") + ".docx"), c)


def measure(directory, out, only=None):
    import datetime
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # a new instance of our own; other Word windows are not touched
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": word.Version, "build": word.Build, "dpi": L.dpi_info(), "cases": len(cases), "date": str(datetime.date.today()),
            "generator": "tests/word-oracle/tab_cases.py measure", "file": os.path.basename(out),
            "lines": "as layout_model_cases.py measure8 (rawdict without TEXT_CLIP; [[word, x, y, end, colour hex, span flags]])",
            "chars": "page 1 lines as [[char (spaces too), origin x, origin y, advance, font, size]]",
            "drawings": "per page [x0, y0, x1, y1, fill, stroke, width]"}
    records = []
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            try:
                doc = word.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                          Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": str(e)[:300]})
                print(c["id"], "OPEN FAILED", flush=True)
                continue
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0,
                                        Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                                        DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            except Exception as e:
                records.append({"id": c["id"], "family": c["family"], "params": c["params"], "error": "export: " + str(e)[:300]})
                print(c["id"], "EXPORT FAILED", flush=True)
                continue
            finally:
                doc.Close(SaveChanges=0)
            rec = {"id": c["id"], "family": c["family"], "params": c["params"]}
            rec.update(L.read_pdf8(pdf, c))
            rec["chars"] = L.chars9(pdf)
            records.append(rec)
            print(c["id"], rec["pages"], len(rec["lines"]), flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    meta["errors"] = sum(1 for r in records if "error" in r)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for r in records:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        build(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
