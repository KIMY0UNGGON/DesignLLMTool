# -*- coding: utf-8 -*-
"""Word 16 snap-to-characters grid matrix (docs/office/word-snapchars-model.md): how `w:docGrid w:type="snapToChars"` places
characters in cells. The cell against charSpace, the document default size and the text width; East Asian characters (Hangul in
Batang and Malgun Gothic, Han, kana, full-width punctuation, brackets and Latin, the ideographic space), Latin blocks of one to many
cells, spaces, digits, Latin within Hangul, tabs; run sizes 8 to 24 pt; alignment, indents, w:snapToGrid off on the paragraph and
the run; wrapping paragraphs; compatibility modes 14 and 12; a table cell, a header and a footnote.

    python -I tests/word-oracle/snapchars_cases.py build DIR
    python -I tests/word-oracle/snapchars_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX as docgrid_cases.py writes it (A4, margins 1 in, compatibility mode 15, TNR 12 / Malgun Gothic document
defaults, the case's w:docGrid, line pitch 18 pt): `B001 before`, the test paragraphs (single spacing, no space, a TNR 12 mark),
`AFTER line`. The PDF is read as tab_cases.py reads it.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import docgrid_cases as D  # noqa: E402
import ealine_cases as E  # noqa: E402
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

KO14 = "가나다라마바사아자차카타파하"
OFF = '<w:snapToGrid w:val="0"/>'


def stc(char_space=0, pitch=360):
    return D.grid("snapToChars", pitch, char_space)


def case(cid, params, test, doc_grid=None, **extra):
    c = L.case8(f"sc/{cid}", "SC", params, T.B001 + test + T.AFTER, chars=True)
    c.setdefault("styles_xml", D.styles())
    c["doc_grid"] = stc() if doc_grid is None else doc_grid
    c["params"] = dict(params, grid=c["doc_grid"])
    c.update(extra)
    return c


def p(text, latin="tnr", east="bat", size=12, **kw):
    """One paragraph of one run (D.para)."""
    return D.para(E.r(text, latin=latin, east=east, size=size), **kw)


def tab(latin="tnr", east="bat", size=12):
    return f"<w:r>{E.rpr(latin, east, size)}<w:tab/></w:r>"


def base():
    """The paragraphs of the cell family: Hangul (Batang), a Latin line, Hangul with Latin and digits, and a wrapping Hangul
    paragraph."""
    return (p(KO14) + p("Latin text line ABC") + p("가나 ABC 다라 123") + p(D.WRAP_KO, latin="bat"))


def fam_cell():
    """The cell: charSpace -2048 to 8192, the document default size 10.5 and 16 pt, the text width (right margin 0.69 to 1.5 in),
    line pitch 12 pt, and linesAndChars charSpace 0 as the control."""
    out = []
    for cs in (0, 1024, 2048, -2048, 4096, 8192):
        out.append(case(f"cell/cs{cs}".replace("-", "m"), {"charSpace": cs}, base(), stc(cs)))
    for size in (10.5, 16):
        out.append(case(f"cell/def{size}".replace(".", "_"), {"charSpace": 0, "default size": size}, base(), styles_xml=D.styles(size)))
    for right in (1000, 1800, 2160):
        out.append(case(f"cell/right{right}", {"charSpace": 0, "pgMar right": right}, base(),
                        doc_replace=[('w:right="1440"', f'w:right="{right}"')]))
    out.append(case("cell/pitch240", {"charSpace": 0, "linePitch": 240}, base(), stc(0, 240)))
    out.append(case("cell/lac0", {"type": "linesAndChars", "charSpace": 0}, base(), D.grid("linesAndChars", 360, 0)))
    return out


def fam_ea():
    """East Asian characters at charSpace 0: Hangul in Malgun Gothic and Batang, Han, kana (MS Gothic), full-width punctuation and
    brackets, full-width Latin and digits, the ideographic space, Hangul jamo and compatibility jamo."""
    lines = [p(KO14, east="mal"), p("一二三四五六七八", east="bat"), p("あいうえおかきく", latin="msg", east="msg"),
             p("가，나。다、라！", east="bat"), p("「가나」『다라』（마바）", east="bat"), p("ＡＢＣ１２３ａｂｃ", east="bat"),
             p("가　나　다", east="bat"), p("ㄱㄴㄷㅏㅑㅓ", east="bat")]
    return [case("ea/chars", {"text": "east asian"}, "".join(lines))]


def fam_latin():
    """Latin blocks (TNR 12) at charSpace 0, alone on a line: widths from under one cell to several, and in Batang."""
    words = ["i", "ii", "iii", "iiii", "W", "WW", "WWW", "Hello", "Hello world", "abc def ghi jkl", "12345", "a,b.c"]
    out = [case("latin/tnr", {"face": "tnr"}, "".join(p(w) for w in words))]
    out.append(case("latin/bat", {"face": "bat"}, "".join(p(w, latin="bat") for w in words)))
    out.append(case("latin/tnr20", {"face": "tnr", "size": 20}, "".join(p(w, size=20) for w in words[:8])))
    return out


def fam_mix():
    """Latin, digits and spaces within Hangul (Batang, TNR Latin) at charSpace 0."""
    texts = ["가a나", "가ab나", "가abc나", "가 a 나", "가 abc 나", "가 Hello 나 World 다", "가 나", "가  나", "가   나",
             " 가나", "가나 ", "가1나", "가12나", "가 123 나", "abc가나", "가나abc", "a가b나c다"]
    out = [case("mix/bat", {"east": "bat"}, "".join(p(t) for t in texts))]
    out.append(case("mix/mal", {"east": "mal"}, "".join(p(t, east="mal") for t in texts[:9])))
    return out


def fam_tab():
    """A tab between Hangul (default stops), and between Latin and Hangul, at charSpace 0."""
    r = lambda t: E.r(t, latin="tnr", east="bat")  # noqa: E731
    lines = [r("가나") + tab() + r("다라"), r("abc") + tab() + r("가나"), r("가") + tab() + r("x") + tab() + r("나")]
    return [case("tab/default", {"tabs": "default"}, "".join(D.para(x) for x in lines))]


def fam_size():
    """Runs of 8, 10, 14, 20 and 24 pt at charSpace 0 (Hangul Batang, Latin TNR), and a 10 pt run between 12 pt Hangul."""
    out = []
    for size in (8, 10, 14, 20, 24):
        out.append(case(f"size/{size}", {"size": size}, p(KO14[:8], size=size) + p("Latin ABC", size=size) + p("가 ab 나", size=size)))
    mixed = E.r("가나", latin="tnr", east="bat") + E.r("다라", latin="tnr", east="bat", size=10) + E.r("마바", latin="tnr", east="bat")
    out.append(case("size/mixed", {"size": "12, 10, 12"}, D.para(mixed)))
    return out


def fam_para():
    """Alignment (center, right, both on a wrapping paragraph, distribute), indents (left 720, first line 480, hanging), the
    paragraph's and a run's w:snapToGrid off, at charSpace 0."""
    def jc(v):
        return f'<w:jc w:val="{v}"/>'
    run_off = (f'<w:r><w:rPr>{E.rfonts("tnr", "bat")}<w:snapToGrid w:val="0"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr>'
               '<w:t xml:space="preserve">마바사</w:t></w:r>')
    mark = L.mark8()
    out = [
        case("para/align", {"jc": "center, right, both, distribute"},
             p("가나 abc 다", mark=jc("center") + mark) + p("가나 abc 다", mark=jc("right") + mark)
             + p(D.WRAP_KO, mark=jc("both") + mark) + p("가나 abc 다", mark=jc("distribute") + mark)),
        case("para/indent", {"ind": "left 720, firstLine 480, hanging 360"},
             p("가나다 abc", mark='<w:ind w:left="720"/>' + mark) + p(D.WRAP_KO, mark='<w:ind w:firstLine="480"/>' + mark)
             + p(D.WRAP_KO, mark='<w:ind w:left="720" w:hanging="360"/>' + mark)),
        case("para/off", {"snapToGrid": "paragraph 0, run 0"},
             p(KO14, extra=OFF) + p("가나 ABC 다라 123", extra=OFF) + D.para(E.r("가나다", latin="tnr", east="bat") + run_off + E.r("아자차", latin="tnr", east="bat"))),
    ]
    return out


def fam_wrap():
    """Wrapping paragraphs at charSpace 0 and 2048: Latin (TNR), Hangul (Batang), Hangul with Latin words."""
    mixed = ("문서 격자 Grid 글자 맞춤 snapToChars 시험은 Latin words 사이에 한글 글자를 섞어 여러 줄로 넘어가게 하고 "
             "줄 끝에서 어디서 끊는지 봅니다 ABC DEF 123 456 가나다라 마바사 아자차카 타파하.")
    out = []
    for cs in (0, 2048):
        out.append(case(f"wrap/cs{cs}", {"charSpace": cs}, p(D.WRAP_LA) + p(D.WRAP_KO) + p(mixed), stc(cs)))
    return out


def fam_compat():
    """Compatibility modes 14 and 12 with the cell family's paragraphs."""
    return [case(f"compat/{mode}", {"compat": mode}, base(), settings_compat=mode) for mode in (14, 12)]


def fam_story():
    """A table cell, a header and a footnote with Hangul and mixed lines, at charSpace 0."""
    ko, mix = p(KO14[:8]), p("가나 ABC 다라 123")
    ref = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
    return [
        case("story/table", {"table": 1}, D.table([ko, mix]) + ko),
        case("story/header", {"header": 1}, ko + mix, header=ko + mix),
        case("story/footnote", {"footnote": 1}, D.para(E.r("가나", latin="tnr", east="bat") + ref) + ko, footnote=ko + mix),
    ]


def fam_second():
    """Second measurement (what the first left open): center, right and distribute alignment on snapToChars against the line grid
    and no grid, Latin-only lines too; the cell's size from the Normal style (16 pt) against the document defaults; a superscript
    run within a line and at its end; a right tab stop and a center tab stop; text in Malgun Gothic 11 pt under a 12 pt cell."""
    def jc(v):
        return f'<w:jc w:val="{v}"/>' + L.mark8()
    lines = "".join(p(t, mark=jc(v)) for v in ("center", "right", "distribute") for t in ("가나 abc 다", "Latin line"))
    normal16 = D.styles().replace('<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/>',
                                  '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/>'
                                  '<w:rPr><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr>', 1)
    sup = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:t xml:space="preserve">12</w:t></w:r>'
    ko = lambda t: E.r(t, latin="tnr", east="bat")  # noqa: E731
    right_tab = '<w:tabs><w:tab w:val="right" w:pos="4000"/></w:tabs>'
    center_tab = '<w:tabs><w:tab w:val="center" w:pos="4000"/></w:tabs>'
    return [
        case("second/align_stc", {"jc": "center, right, distribute"}, lines),
        case("second/align_lines", {"jc": "center, right, distribute", "type": "lines"}, lines, D.grid("lines", 360)),
        case("second/align_none", {"jc": "center, right, distribute", "type": None}, lines, ""),
        case("second/normal16", {"Normal size": 16}, base(), styles_xml=normal16),
        case("second/sup", {"superscript": "mid, end"}, D.para(ko("가나") + sup + ko("다라")) + D.para(ko("가나") + sup)),
        case("second/tabs", {"tabs": "right 4000, center 4000"},
             D.para(ko("가나") + tab() + ko("다라"), extra=right_tab) + D.para(ko("가나") + tab() + ko("다라"), extra=center_tab)),
        case("second/mal11", {"east": "mal", "size": 11}, p(KO14, east="mal", size=11) + p("가나 ABC 다라 123", east="mal", size=11)),
    ]


LONG = "Supercalifragilisticexpialidocious"


def fam_third():
    """Third measurement (word-snapchars-model.md U2, U4-U6): Latin words of many cells and wider than the line, a Latin phrase that
    a line break cuts after Hangul; text after a footnote reference and after inline pictures; right indents; two and three
    columns; a text box."""
    ko = lambda t: E.r(t, latin="tnr", east="bat")  # noqa: E731
    mark = L.mark8()
    ref = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
    phrase = "가나다라마바사아자차카타파하가나다라마바사아자차카 abcdefghij klmnopqrst uvwxyz abcdefghij klmnopqrst 하"
    ind = lambda v: f"<w:ind {v}/>" + mark  # noqa: E731
    mix = p("가나 ABC 다라 123")
    return [
        case("third/long", {"latin": "long words"},
             p(LONG) + p(f"가나 {LONG} 다") + p("x" * 100) + p(phrase)),
        case("third/ref", {"footnote": 1, "after": "Hangul, Latin"},
             D.para(ko("가나") + ref + ko("다라 abc 마")) + p(KO14[:8]), footnote=p(KO14[:8])),
        case("third/picture", {"picture": "20x10, 5x10, 30x10 between Hangul and Latin"},
             D.para(ko("가나") + L.picture(20, 10) + ko("다라")) + D.para(ko("가") + L.picture(5, 10, n=2) + ko("나다"))
             + D.para(ko("ab") + L.picture(30, 10, n=3) + ko("cd 가")), picture=True),
        case("third/right", {"ind": "right 720, right 1000, left 100 right 300"},
             p(D.WRAP_KO, mark=ind('w:right="720"')) + p(D.WRAP_LA, mark=ind('w:right="720"')) + p(D.WRAP_KO, mark=ind('w:right="1000"'))
             + p(D.WRAP_KO, mark=ind('w:left="100" w:right="300"'))),
        case("third/cols2", {"cols": "2, space 720"}, base(), '<w:cols w:num="2" w:space="720"/>' + stc()),
        case("third/cols3", {"cols": "3, space 360"}, base(), '<w:cols w:num="3" w:space="360"/>' + stc()),
        case("third/textbox", {"textbox": "72,300 300x150 pt, default insets"},
             D.para(ko("가") + L.text_box8(p(KO14) + mix + p(D.WRAP_KO[:60]), 72, 300, 300, 150)) + mix),
    ]


def fam_cut():
    """Latin text that a line break cuts after Hangul: k Batang Hangul (k = 18 to 33), a space or none, then a Latin phrase of
    several lines; a phrase that starts the paragraph after a space; at charSpace 0 and 2048."""
    latin = "abcdefghij klmnopqrst uvwxyz abcdefghij klmnopqrst uvwxyz abcdefghij klmnopqrst uvwxyz 하"
    ko = (KO14 * 3)
    out = []
    for cs in (0, 2048):
        body = "".join(p(ko[:k] + sep + latin) for k, sep in ((18, " "), (21, " "), (24, " "), (27, " "), (30, " "), (33, " "), (22, ""), (26, "")))
        out.append(case(f"cut/cs{cs}", {"charSpace": cs, "hangul": "18-33"}, body, stc(cs)))
    return out


def fam_ctx():
    """24th round (word-snapchars-model.md U7): whether what comes before a paragraph decides if Word centres the line before a
    Latin phrase's last line. The `tail` paragraphs with 20 and 25 tail letters (`a20`, `a25`), after `k` one-line paragraphs of
    Hangul (k = 0 to 8), and after `k` empty paragraphs. At charSpace 0."""
    latin = " ".join(["abcdefghij klmnopqrst uvwxyz"] * 9)
    ko = KO14 * 3
    n = int(451.3 // 12)
    out = []
    for m in (20, 25):
        target = p(ko[:n] + " " + latin[:80] + latin[80:80 + m].rstrip() + " 하")
        for k in range(9):
            out.append(case(f"ctx/a{m}/ko{k}", {"charSpace": 0, "cells": n, "before": k}, p("가나다") * k + target, stc(0)))
        for k in (1, 2, 3, 5):
            out.append(case(f"ctx/a{m}/empty{k}", {"charSpace": 0, "cells": n, "before": k}, p("") * k + target, stc(0)))
    # One Hangul paragraph of `k` characters before (k = 20 to 400): the target's place in the text moves, no Latin text before it.
    target = p(ko[:n] + " " + latin[:80] + latin[80:100].rstrip() + " 하")
    for k in range(20, 401, 20):
        out.append(case(f"ctx/a20/long{k}", {"charSpace": 0, "cells": n, "before": k}, p((KO14 * 30)[:k]) + target, stc(0)))
    return out


def fam_tail():
    """24th round (word-snapchars-model.md U7): how much of a Latin phrase ending in Hangul on the next line makes Word centre the
    line before. A full line of Batang Hangul and a space, an 80-character Latin line, then a tail of `m` lowercase letters (1 to 60) or of
    capital Ws (in words of five) with a space and 하. At charSpace 0 and 2048."""
    latin = " ".join(["abcdefghij klmnopqrst uvwxyz"] * 9)
    ko = KO14 * 3
    out = []
    for cs in (0, 2048):
        n = int(451.3 // (12 + cs / 4096))
        paras = [(f"a{m}", latin[80:80 + m].rstrip()) for m in range(1, 61) if latin[80 + m - 1] != " "]
        paras += [(f"w{m}", " ".join(["WWWW"] * 9)[:m].rstrip()) for m in (4, 9, 14, 19, 24, 29, 34, 39)]
        paras = [(name, p(ko[:n] + " " + latin[:80] + tail + " 하")) for name, tail in paras]
        for start in range(0, len(paras), 5):
            part = paras[start:start + 5]
            out.append(case(f"tail/cs{cs}/{part[0][0]}", {"charSpace": cs, "cells": n, "paragraphs": [name for name, _ in part]},
                            "".join(body for _, body in part), stc(cs)))
    return out


def fam_lead():
    """24th round (word-snapchars-model.md U7): where the middle lines of a Latin phrase that runs over several lines start. `k`
    Batang Hangul (k = 0 to the whole line), a space, then a Latin phrase of three to four lines, which ends the paragraph or is
    followed by a space and Hangul; the line of `k` Hangul that fill
    it with two spaces, no space and a 20 pt space before the phrase. At charSpace 0 and 2048 (37 and 36 cells)."""
    latin = " ".join(["abcdefghij klmnopqrst uvwxyz"] * 9)
    ko = KO14 * 3
    out = []
    for cs in (0, 2048):
        n = int(451.3 // (12 + cs / 4096))
        paras = [(f"k{k}", p(ko[:k] + " " + latin) if k else p(latin)) for k in (0, 1, 3, 6, 10, 15, 20, 25, 30, 33, 34, 35, n - 1, n)]
        # The phrase followed by Hangul (`cut` ends so).
        paras += [(f"h{k}", p(ko[:k] + " " + latin + " 하") if k else p(latin + " 하")) for k in (0, 1, 6, 15, 25, 33, n - 1, n)]
        paras += [("two", p(ko[:n] + "  " + latin)), ("none", p(ko[:n] + latin)),
                  ("big", D.para(E.r(ko[:n], latin="tnr", east="bat") + E.r(" ", latin="tnr", east="bat", size=20) + E.r(latin, latin="tnr", east="bat")))]
        # Four paragraphs to a case: the measurement reads page 1.
        for start in range(0, len(paras), 4):
            part = paras[start:start + 4]
            out.append(case(f"lead/cs{cs}/{part[0][0]}", {"charSpace": cs, "cells": n, "paragraphs": [name for name, _ in part]},
                            "".join(body for _, body in part), stc(cs)))
    return out


def all_cases():
    return fam_ctx() + fam_tail() + fam_lead() + (fam_cell() + fam_ea() + fam_latin() + fam_mix() + fam_tab() + fam_size() + fam_para() + fam_wrap() + fam_compat() + fam_story()
            + fam_second() + fam_third() + fam_cut())


def set_generator(out):
    with open(out, encoding="utf-8") as f:
        lines = f.read().split("\n")
    lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/snapchars_cases.py measure", 1)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))


def main():
    T.all_cases = all_cases
    T.write = D.write
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        T.build(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure":
        T.measure(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
        set_generator(sys.argv[3])
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
