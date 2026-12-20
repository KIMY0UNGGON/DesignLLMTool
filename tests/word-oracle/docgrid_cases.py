# -*- coding: utf-8 -*-
"""Word 16 document grid matrix (docs/office/word-docgrid-model.md): how `w:docGrid` (type, linePitch, charSpace) and `w:snapToGrid`
place lines and East Asian characters. Line pitch against fonts, sizes, line rules, paragraph spacing (also in grid lines), mixed
runs, wrapped and empty paragraphs, tables (with and without w:adjustLineHeightInTable), compatibility modes, headers, footnotes and
the top margin; the character grid against charSpace, the default font size and the text.

    python -I tests/word-oracle/docgrid_cases.py build DIR
    python -I tests/word-oracle/docgrid_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX (A4, margins 1 in, compatibility mode 15, TNR 12 / Malgun Gothic document defaults) whose section has the
case's grid: `B001 before` (TNR 12, 8 pt after), the test paragraphs (single spacing, no space before or after, a TNR 12 mark unless
the case says otherwise), `AFTER line` (TNR 12). The PDF is read as tab_cases.py reads it; a line's baseline is the origin y of its
characters, a character's x its origin.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ealine_cases as E  # noqa: E402
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

LATIN = E.LATIN
KO = E.KO
HAN = E.HAN
WRAP_LA = ("Grid text wraps over several lines in this one paragraph so that every line of it shows the pitch that the document "
           "grid gives to the lines of a paragraph which runs on for six lines or so on an A4 page with margins of one inch each.")
WRAP_KO = ("문서 격자는 한 단락이 여러 줄로 넘어갈 때 줄마다 같은 간격을 주는지 보려는 글입니다. 한글 글꼴은 바탕이고 크기는 12 포인트이며, "
           "이 단락은 여러 줄에 걸쳐 이어지도록 충분히 길게 썼습니다. 줄 간격과 글자 위치를 모두 잽니다.")


def grid(kind="lines", pitch=360, char_space=None):
    """`w:docGrid`: `kind` None leaves out w:type."""
    attrs = (f' w:type="{kind}"' if kind else "") + f' w:linePitch="{pitch}"' + (f' w:charSpace="{char_space}"' if char_space is not None else "")
    return f"<w:docGrid{attrs}/>"


def para(body, line=240, rule="auto", mark=None, before=0, after=0, extra="", pstyle=None, lines=None):
    """A paragraph: `pstyle`, `extra` (w:snapToGrid) before w:spacing, `before`/`after` (twips) and `lines` (w:beforeLines,
    w:afterLines), `line`/`rule`, a mark (an rPr, TNR 12 by default)."""
    spacing_lines = "".join(f' w:{k}="{v}"' for k, v in (lines or {}).items())
    ppr = ((f'<w:pStyle w:val="{pstyle}"/>' if pstyle else "") + extra
           + f'<w:spacing w:before="{before}"{spacing_lines} w:after="{after}" w:line="{line}" w:lineRule="{rule}"/>' + (mark or L.mark8()))
    return f"<w:p><w:pPr>{ppr}</w:pPr>{body}</w:p>"


def six(texts, face="tnr", size=12, **kw):
    return "".join(para(E.r(t, latin=face, east=face, size=size), **kw) for t in texts)


def styles(size=12, extra=""):
    """E.styles with the document's default size (`size` pt) and extra styles: `NoSnap` (w:snapToGrid off)."""
    s = E.styles()
    s = s.replace('<w:sz w:val="24"/><w:szCs w:val="24"/>', f'<w:sz w:val="{L.half(size)}"/><w:szCs w:val="{L.half(size)}"/>', 1)
    nosnap = ('<w:style w:type="paragraph" w:customStyle="1" w:styleId="NoSnap"><w:name w:val="NoSnap"/><w:basedOn w:val="Normal"/>'
              '<w:pPr><w:snapToGrid w:val="0"/></w:pPr></w:style>')
    return s.replace("</w:styles>", nosnap + extra + "</w:styles>")


def case(cid, params, test, doc_grid=None, **extra):
    c = L.case8(f"dg/{cid}", "DG", params, T.B001 + test + T.AFTER, chars=True)
    c.setdefault("styles_xml", styles())
    c["doc_grid"] = grid() if doc_grid is None else doc_grid
    c["params"] = dict(params, grid=c["doc_grid"])
    c.update(extra)
    return c


def fam_pitch():
    """w:type lines at pitches 10 to 30 pt: TNR 12 Latin (13.8 pt single line), Batang 12 Hangul (15.6), Malgun Gothic 12 Hangul."""
    out = []
    for pitch in (200, 240, 276, 300, 312, 360, 400, 480, 600):
        out.append(case(f"pitch/tnr_{pitch}", {"face": "tnr", "pitch": pitch}, six(LATIN), grid("lines", pitch)))
    for face in ("bat", "mal"):
        for pitch in (240, 312, 360, 400):
            out.append(case(f"pitch/{face}_{pitch}", {"face": face, "pitch": pitch}, six(KO, face), grid("lines", pitch)))
    return out


def fam_size():
    """Pitch 18 pt: TNR 8 to 30 pt, Calibri 11, Batang and Malgun Gothic 10 to 20 pt (Hangul)."""
    out = []
    for size in (8, 10, 10.5, 11, 14, 16, 18, 20, 24, 30):
        out.append(case(f"size/tnr{size}", {"face": "tnr", "size": size}, six(LATIN, size=size)))
    out.append(case("size/cal11", {"face": "cal", "size": 11}, six(LATIN, "cal", 11)))
    for face in ("bat", "mal"):
        for size in (10, 14, 20):
            out.append(case(f"size/{face}{size}", {"face": face, "size": size}, six(KO, face, size)))
    out.append(case("size/mal11", {"face": "mal", "size": 11}, six(KO, "mal", 11)))
    return out


def fam_type():
    """The grid types at pitch 18 pt: no w:type, default, lines, linesAndChars, snapToChars (charSpace 0); TNR Latin and Batang
    Hangul."""
    out = []
    for name, kind in (("none", None), ("default", "default"), ("lines", "lines"), ("lac", "linesAndChars"), ("stc", "snapToChars")):
        cs = 0 if kind in ("linesAndChars", "snapToChars") else None
        out.append(case(f"type/{name}_tnr", {"type": kind, "face": "tnr"}, six(LATIN), grid(kind, 360, cs)))
        out.append(case(f"type/{name}_bat", {"type": kind, "face": "bat"}, six(KO, "bat"), grid(kind, 360, cs)))
    return out


def fam_rule():
    """Line rules on pitch 18 pt: multiples 0.8 to 3, exactly 12 and 24 pt, at least 12, 24 and 30 pt (TNR Latin); the main ones
    with Batang Hangul."""
    rules = {"m08": (192, "auto"), "m115": (276, "auto"), "m15": (360, "auto"), "m2": (480, "auto"), "m3": (720, "auto"),
             "exact12": (240, "exact"), "exact24": (480, "exact"), "atleast12": (240, "atLeast"), "atleast24": (480, "atLeast"),
             "atleast30": (600, "atLeast")}
    out = []
    for name, (line, rule) in rules.items():
        out.append(case(f"rule/tnr_{name}", {"face": "tnr", "line": line, "rule": rule}, six(LATIN, line=line, rule=rule)))
    for name in ("m115", "m15", "m2", "exact24", "atleast24"):
        line, rule = rules[name]
        out.append(case(f"rule/bat_{name}", {"face": "bat", "line": line, "rule": rule}, six(KO, "bat", line=line, rule=rule)))
    return out


def fam_snap():
    """w:snapToGrid off on the paragraph (TNR Latin, Batang Hangul) and in its style, and on with a style that turns it off."""
    off = '<w:snapToGrid w:val="0"/>'
    return [
        case("snap/off_tnr", {"snapToGrid": 0, "face": "tnr"}, six(LATIN, extra=off)),
        case("snap/off_bat", {"snapToGrid": 0, "face": "bat"}, six(KO, "bat", extra=off)),
        case("snap/style_off", {"snapToGrid": "style 0", "face": "tnr"}, six(LATIN, pstyle="NoSnap")),
        case("snap/style_off_direct_on", {"snapToGrid": "style 0, direct 1", "face": "tnr"},
             six(LATIN, pstyle="NoSnap", extra='<w:snapToGrid w:val="1"/>')),
    ]


def fam_space():
    """Space before and after on pitch 18 pt (TNR Latin): 6, 9 and 12 pt, and in grid lines (w:beforeLines, w:afterLines)."""
    out = []
    for name, kw in (("before120", {"before": 120}), ("before240", {"before": 240}), ("after120", {"after": 120}),
                     ("after180", {"after": 180}), ("before180_after180", {"before": 180, "after": 180}),
                     ("beforelines100", {"lines": {"beforeLines": 100}}), ("afterlines50", {"lines": {"afterLines": 50}}),
                     ("beforelines50_before240", {"before": 240, "lines": {"beforeLines": 50}})):
        out.append(case(f"space/{name}", {"face": "tnr", **{k: str(v) for k, v in kw.items()}}, six(LATIN, **kw)))
    return out


def fam_mix():
    """One line in several runs on pitch 18 pt: TNR 12 with a TNR 24 or 30 run, a Batang Hangul run, a superscript run and a run
    raised 6 pt (w:position)."""
    out = []
    for name, tail in (("tnr24", E.r(" big", size=24)), ("tnr30", E.r(" big", size=30)), ("bat", E.r(" 가나", east="bat"))):
        body = "".join(para(E.r(f"Mixed line {k}") + tail) for k in range(1, 7))
        out.append(case(f"mix/{name}", {"tail": name}, body))
    sup = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:t xml:space="preserve"> sup</w:t></w:r>'
    out.append(case("mix/sup", {"tail": "superscript"}, "".join(para(E.r(f"Mixed line {k}") + sup) for k in range(1, 7))))
    raised = '<w:r><w:rPr><w:position w:val="12"/></w:rPr><w:t xml:space="preserve"> up</w:t></w:r>'
    out.append(case("mix/raised", {"tail": "w:position 12"}, "".join(para(E.r(f"Mixed line {k}") + raised) for k in range(1, 7))))
    return out


def fam_wrap():
    """One paragraph wrapping over several lines on pitch 18 pt: TNR Latin, Batang Hangul; and on pitch 12 pt."""
    return [
        case("wrap/tnr", {"face": "tnr"}, para(E.r(WRAP_LA))),
        case("wrap/bat", {"face": "bat"}, para(E.r(WRAP_KO, latin="bat", east="bat"))),
        case("wrap/tnr_240", {"face": "tnr", "pitch": 240}, para(E.r(WRAP_LA)), grid("lines", 240)),
    ]


def fam_empty():
    """Six empty paragraphs on pitch 18 pt with a TNR 12, Batang 12 or TNR 30 mark."""
    out = []
    for name, mark in (("tnr", None), ("bat", E.rpr("bat", "bat")), ("tnr30", E.rpr("tnr", "mal", 30))):
        out.append(case(f"empty/{name}", {"mark": name}, "".join(para("", mark=mark) for _ in range(6))))
    return out


def table(paragraphs):
    rows = "".join(f'<w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr>{p}</w:tc></w:tr>' for p in paragraphs)
    return ('<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid><w:gridCol '
            f'w:w="4000"/></w:tblGrid>{rows}</w:tbl>')


def fam_table():
    """A one-column table of six rows of one line each on pitch 18 pt: TNR Latin and Batang Hangul, and TNR with
    w:adjustLineHeightInTable."""
    la = [para(E.r(t)) for t in LATIN]
    ko = [para(E.r(t, latin="bat", east="bat")) for t in KO]
    return [
        case("table/tnr", {"face": "tnr"}, table(la)),
        case("table/bat", {"face": "bat"}, table(ko)),
        case("table/tnr_adjust", {"face": "tnr", "adjustLineHeightInTable": 1}, table(la), adjust_table=True),
        case("table/bat_adjust", {"face": "bat", "adjustLineHeightInTable": 1}, table(ko), adjust_table=True),
    ]


def fam_compat():
    """Compatibility modes 14, 12 and 11 on pitch 18 pt: TNR Latin and Batang Hangul."""
    out = []
    for mode in (14, 12, 11):
        out.append(case(f"compat/{mode}_tnr", {"compat": mode, "face": "tnr"}, six(LATIN), settings_compat=mode))
        out.append(case(f"compat/{mode}_bat", {"compat": mode, "face": "bat"}, six(KO, "bat"), settings_compat=mode))
    return out


def fam_story():
    """A header of three TNR 12 lines and a footnote of three, on pitch 18 pt; and a top margin of 75 pt (not a multiple of the
    pitch)."""
    three = "".join(para(E.r(f"Story line {k}")) for k in range(1, 4))
    ref = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
    return [
        case("story/header", {"story": "header"}, six(LATIN), header=three),
        case("story/footnote", {"story": "footnote"}, para(E.r("Noted line") + ref) + six(LATIN[1:]), footnote=three),
        case("story/top1500", {"pgMar top": 1500}, six(LATIN), doc_replace=[('w:top="1440"', 'w:top="1500"')]),
    ]


def fam_chars():
    """The character grid at pitch 18 pt: linesAndChars with charSpace 0, 2048, -2048 and 4096, snapToChars with 0; the document
    default size 10.5 pt; Malgun Gothic text; a paragraph with w:snapToGrid off. Hangul, Latin, mixed and Han lines and a wrapping
    Hangul paragraph."""
    def body(face="bat", extra=""):
        lines = [E.r("가나다라마바사 한글 글자", latin=face, east=face), E.r("Latin text line ABC"),
                 E.r("가나 ABC 다라 123", latin="tnr", east=face), E.r("一二三四 漢字", latin=face, east=face)]
        return "".join(para(x, extra=extra) for x in lines) + para(E.r(WRAP_KO, latin=face, east=face), extra=extra)
    out = []
    for name, kind, cs in (("lac0", "linesAndChars", 0), ("lac2048", "linesAndChars", 2048), ("lacm2048", "linesAndChars", -2048),
                           ("lac4096", "linesAndChars", 4096), ("stc0", "snapToChars", 0)):
        out.append(case(f"chars/{name}", {"type": kind, "charSpace": cs}, body(), grid(kind, 360, cs)))
    out.append(case("chars/lac0_def105", {"type": "linesAndChars", "charSpace": 0, "default size": 10.5}, body(),
                    grid("linesAndChars", 360, 0), styles_xml=styles(10.5)))
    out.append(case("chars/lac0_mal", {"type": "linesAndChars", "charSpace": 0, "face": "mal"}, body("mal"), grid("linesAndChars", 360, 0)))
    out.append(case("chars/lac0_snapoff", {"type": "linesAndChars", "charSpace": 0, "snapToGrid": 0}, body(extra='<w:snapToGrid w:val="0"/>'),
                    grid("linesAndChars", 360, 0)))
    out.append(case("chars/nogrid", {"type": None}, body(), ""))
    return out


def fam_cross():
    """Second measurement (what the first left open): the character grid (linesAndChars, charSpace 2048) with the paragraph's or a
    run's w:snapToGrid off, with w:spacing 1 pt, in a table cell and in a header; multiples on a line taller than the pitch (TNR 20 at
    1.5 and 0.8 lines); w:beforeLines and w:afterLines without a grid; the grid on a TNR 30 line at least 24 pt."""
    lac = grid("linesAndChars", 360, 2048)
    ko = E.r("가나다라마바사 한글 글자", latin="bat", east="bat")
    la = E.r("Latin text line ABC")
    off = '<w:snapToGrid w:val="0"/>'
    run_off = ('<w:r><w:rPr><w:rFonts w:ascii="Batang" w:hAnsi="Batang" w:eastAsia="Batang" w:cs="Batang"/><w:snapToGrid w:val="0"/>'
               '<w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr><w:t xml:space="preserve">가나다라마바사 한글 글자</w:t></w:r>')
    spaced = ('<w:r><w:rPr><w:rFonts w:ascii="Batang" w:hAnsi="Batang" w:eastAsia="Batang" w:cs="Batang"/><w:spacing w:val="20"/>'
              '<w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr><w:t xml:space="preserve">가나다라마바사 한글 글자</w:t></w:r>')
    plain = para(ko) + para(la)
    return [
        case("cross/lac_para_off", {"charSpace": 2048, "snapToGrid": "paragraph 0"}, para(ko, extra=off) + para(la, extra=off) + plain, lac),
        case("cross/lac_run_off", {"charSpace": 2048, "snapToGrid": "run 0"}, para(run_off) + plain, lac),
        case("cross/lac_spacing20", {"charSpace": 2048, "w:spacing": 20}, para(spaced) + plain, lac),
        case("cross/lac_table", {"charSpace": 2048, "table": 1}, table([para(ko), para(la)]) + plain, lac),
        case("cross/lac_header", {"charSpace": 2048, "header": 1}, plain, lac, header=para(ko) + para(la)),
        case("cross/tnr20_m15", {"face": "tnr", "size": 20, "line": 360}, six(LATIN, size=20, line=360)),
        case("cross/tnr20_m08", {"face": "tnr", "size": 20, "line": 192}, six(LATIN, size=20, line=192)),
        case("cross/tnr30_atleast24", {"face": "tnr", "size": 30, "line": 480, "rule": "atLeast"}, six(LATIN, size=30, line=480, rule="atLeast")),
        case("cross/nogrid_beforelines100", {"beforeLines": 100, "grid": "none"}, six(LATIN, lines={"beforeLines": 100}), ""),
        case("cross/nogrid_afterlines50", {"afterLines": 50, "grid": "none"}, six(LATIN, lines={"afterLines": 50}), ""),
        case("cross/pitch_none_beforelines100", {"beforeLines": 100, "grid": "linePitch 360 without type"}, six(LATIN, lines={"beforeLines": 100}), grid(None, 360)),
    ]


def all_cases():
    return (fam_pitch() + fam_size() + fam_type() + fam_rule() + fam_snap() + fam_space() + fam_mix() + fam_wrap() + fam_empty()
            + fam_table() + fam_compat() + fam_story() + fam_chars() + fam_cross())


def write(path, c):
    L.write_docx8(path, c)
    import zipfile
    tmp = path + ".tmp"
    with zipfile.ZipFile(path) as src, zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as dst:
        for item in src.infolist():
            data = src.read(item.filename)
            if item.filename == "word/settings.xml":
                if c.get("settings_compat"):
                    data = data.replace(b'w:uri="http://schemas.microsoft.com/office/word" w:val="15"',
                                        f'w:uri="http://schemas.microsoft.com/office/word" w:val="{c["settings_compat"]}"'.encode())
                if c.get("adjust_table"):
                    data = data.replace(b"<w:compat>", b"<w:compat><w:adjustLineHeightInTable/>")
                if c.get("settings_tail"):
                    data = data.replace(b"<w:compat>", c["settings_tail"].encode() + b"<w:compat>", 1)
            if item.filename == "word/document.xml":
                if c.get("doc_grid"):
                    data = data.replace(b"</w:sectPr>", c["doc_grid"].encode() + b"</w:sectPr>")
                for old, new in c.get("doc_replace", []):
                    data = data.replace(old.encode(), new.encode())
            dst.writestr(item, data)
    os.replace(tmp, path)


def set_generator(out):
    with open(out, encoding="utf-8") as f:
        lines = f.read().split("\n")
    lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/docgrid_cases.py measure", 1)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))


def main():
    T.all_cases = all_cases
    T.write = write
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        T.build(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure":
        T.measure(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
        set_generator(sys.argv[3])
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
