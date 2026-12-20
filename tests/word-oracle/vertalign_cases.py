# -*- coding: utf-8 -*-
"""Word 16 superscript and subscript matrix (docs/office/word-vertalign-model.md): how `w:vertAlign` (superscript, subscript) sizes
and places a run's characters, and what it does to its line. Fonts, sizes, odd sizes, runs alone in their line, with `w:position`,
from a character style, with `w:spacing`, on exact, multiple and at-least lines, next to a larger run, and in an East Asian font
(`size`, `font`, `mix`); 32 fonts at 72 and 12 pt over the OS/2 superscript values (`fit`); 14 fonts over 8-144 pt (`scan`).

    python -I tests/word-oracle/vertalign_cases.py build DIR
    python -I tests/word-oracle/vertalign_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX (A4, margins 1 in, compatibility mode 15, TNR 12 / Malgun Gothic document defaults): `B001 before` (TNR 12,
8 pt after), the test paragraphs (single spacing, no space before or after, a TNR 12 mark), `AFTER line` (TNR 12). The PDF is read
as tab_cases.py reads it: each character's origin x and y, advance, font and size.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ealine_cases as E  # noqa: E402
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402


def run(text, face="tnr", size=12, va=None, pos=None, spacing=None, rstyle=None, east=None):
    """A run: `rstyle`, fonts (`face`, `east` for eastAsia, `face` when None), `spacing` (twips), `pos` (half-points), `size` pt,
    `va` (w:vertAlign)."""
    f, e = E.FACES[face], E.FACES[east or face]
    rpr = ((f'<w:rStyle w:val="{rstyle}"/>' if rstyle else "")
           + f'<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{e}" w:cs="{f}"/>'
           + (f'<w:spacing w:val="{spacing}"/>' if spacing is not None else "")
           + (f'<w:position w:val="{pos}"/>' if pos is not None else "")
           + f'<w:sz w:val="{L.half(size)}"/><w:szCs w:val="{L.half(size)}"/>'
           + (f'<w:vertAlign w:val="{va}"/>' if va else ""))
    return f'<w:r><w:rPr>{rpr}</w:rPr><w:t xml:space="preserve">{L.escape(text)}</w:t></w:r>'


def para(body, line=240, rule="auto"):
    return E.para(body, line, rule)


def five(face="tnr", size=12, text=("Base ", "AbCx 12"), **kw):
    """The five test paragraphs: base text then a superscript run; base text then a subscript run; a superscript run alone; a
    subscript run alone; base, superscript, base, subscript, base in one line. `kw` go to every superscript and subscript run."""
    base, sample = text
    r = lambda t, va=None: run(t, face, size, va, **kw)  # noqa: E731
    return (para(r(base + "sup ") + r("S" + sample, "superscript")) + para(r(base + "sub ") + r("D" + sample, "subscript"))
            + para(r("S" + sample, "superscript")) + para(r("D" + sample, "subscript"))
            + para(r(base) + r("up", "superscript") + r(" mid ") + r("down", "subscript") + r(" end")))


def styles():
    """E.styles with a character style `Sup` (superscript) and `Sub` (subscript)."""
    extra = ('<w:style w:type="character" w:customStyle="1" w:styleId="Sup"><w:name w:val="Sup"/><w:rPr><w:vertAlign '
             'w:val="superscript"/></w:rPr></w:style><w:style w:type="character" w:customStyle="1" w:styleId="Sub"><w:name '
             'w:val="Sub"/><w:rPr><w:vertAlign w:val="subscript"/></w:rPr></w:style>')
    return E.styles().replace("</w:styles>", extra + "</w:styles>")


def case(cid, params, test):
    c = L.case8(f"va/{cid}", "VA", params, T.B001 + test + T.AFTER, chars=True)
    c["styles_xml"] = styles()
    return c


def fam_size():
    """Times New Roman from 8 to 36 pt, odd sizes too."""
    return [case(f"size/tnr{s}", {"face": "tnr", "size": s}, five("tnr", s)) for s in (8, 9, 10, 10.5, 11, 12, 14, 16, 20, 24, 36)]


def fam_font():
    """Latin and East Asian fonts at 12 and 24 pt; Hangul text in the East Asian ones."""
    out = []
    for face in ("cal", "ari", "cam", "bat", "mal", "gul", "nsans", "yug"):
        text = ("가나 ", "가나Ab 12") if face in ("bat", "mal", "gul", "nsans") else ("Base ", "AbCx 12")
        if face == "yug":
            text = ("漢字 ", "漢字Ab 12")
        for s in (12, 24):
            out.append(case(f"font/{face}{s}", {"face": face, "size": s}, five(face, s, text)))
    return out


def fam_mix():
    """TNR 12: with w:position, from a character style (and turned off by a direct `baseline`), with w:spacing, on exact, multiple
    and at-least lines, next to a 24 pt run, a 24 pt superscript in a 12 pt line, Hangul in a superscript TNR run (Malgun Gothic)."""
    sup = lambda t, **kw: run(t, va="superscript", **kw)  # noqa: E731
    sub = lambda t, **kw: run(t, va="subscript", **kw)  # noqa: E731
    out = [
        case("mix/pos", {"position": "+6 / -6 pt"}, five(pos=12) + para(run("Base ") + sub("Dlow", pos=-12) + run(" end"))),
        case("mix/style", {"vertAlign": "character style"},
             para(run("Base sup ") + run("SAbCx 12", rstyle="Sup")) + para(run("Base sub ") + run("DAbCx 12", rstyle="Sub"))
             + para(run("Base off ") + run("BAbCx 12", rstyle="Sup", va="baseline"))),
        case("mix/spacing", {"w:spacing": 40}, five(spacing=40)),
    ]
    for name, line, rule in (("exact12", 240, "exact"), ("exact24", 480, "exact"), ("m2", 480, "auto"), ("atleast24", 480, "atLeast")):
        body = (para(run("Base sup ") + sup("SAbCx 12"), line, rule) + para(run("Base sub ") + sub("DAbCx 12"), line, rule)
                + para(sup("SAbCx 12"), line, rule) + para(sub("DAbCx 12"), line, rule))
        out.append(case(f"mix/{name}", {"line": line, "rule": rule}, body))
    out.append(case("mix/big", {"runs": "TNR 12 + TNR 24 + superscript 12 / 24"},
                    para(run("Base ") + run("Big ", size=24) + sup("SAbCx 12")) + para(run("Base ") + sup("SBig 24", size=24))
                    + para(run("Base ") + run("Big ", size=24) + sub("DAbCx 12")) + para(run("Base ") + sub("DBig 24", size=24))))
    out.append(case("mix/hangul", {"runs": "TNR with Malgun Gothic east"},
                    para(run("Base ") + sup("가나Ab", east="mal")) + para(run("Base ") + sub("가나Ab", east="mal"))))
    return out


# Fonts spread over the OS/2 superscript and subscript sizes and offsets (ySuperscriptYSize, ySuperscriptYOffset...), for `fam_fit`.
FIT_FACES = {
    "tnr": "Times New Roman", "cal": "Calibri", "ari": "Arial", "cam": "Cambria", "bat": "Batang", "mal": "Malgun Gothic",
    "nsans": "Noto Sans KR", "yug": "Yu Gothic", "geo": "Georgia", "ver": "Verdana", "tah": "Tahoma", "seg": "Segoe UI",
    "con": "Consolas", "cou": "Courier New", "cen": "Century", "gar": "Garamond", "pal": "Palatino Linotype", "syl": "Sylfaen",
    "imp": "Impact", "luc": "Lucida Sans", "sim": "SimSun", "msg": "MS Gothic", "bahn": "Bahnschrift", "rock": "Rockwell",
    "goudy": "Goudy Old Style", "calisto": "Calisto MT", "treb": "Trebuchet MS", "comic": "Comic Sans MS", "cons": "Constantia",
    "bkant": "Book Antiqua", "frank": "Franklin Gothic Book", "gul": "Gulim",
}


def fam_fit():
    """Every FIT_FACES font at 72 pt and 12 pt: `Hx` then a superscript `Hx`, `Hx` then a subscript `Hx`."""
    out = []
    for key, face in FIT_FACES.items():
        E.FACES.setdefault(key, face)
        body = "".join(para(run("Hx", key, s) + run("Hx", key, s, va)) for s in (72, 12) for va in ("superscript", "subscript"))
        out.append(case(f"fit/{key}", {"face": face}, body))
    return out


SCAN_FACES = ("tnr", "cal", "ari", "cam", "gar", "cou", "con", "seg", "bat", "geo", "yug", "ver", "mal", "imp")
SCAN_SIZES = (8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 36, 40, 48, 56, 64, 72, 96, 120, 144)


def fam_scan():
    """SCAN_FACES over SCAN_SIZES: one paragraph per size, `H`, superscript `H`, `H`, subscript `H`."""
    out = []
    for key in SCAN_FACES:
        E.FACES.setdefault(key, FIT_FACES[key])
        body = "".join(para(run("H", key, s) + run("H", key, s, "superscript") + run("H", key, s) + run("H", key, s, "subscript"))
                       for s in SCAN_SIZES)
        out.append(case(f"scan/{key}", {"face": FIT_FACES[key]}, body))
    return out


def all_cases():
    return fam_size() + fam_font() + fam_mix() + fam_fit() + fam_scan()


def set_generator(out):
    with open(out, encoding="utf-8") as f:
        lines = f.read().split("\n")
    lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/vertalign_cases.py measure", 1)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))


def main():
    T.all_cases = all_cases
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        T.build(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure":
        T.measure(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
        set_generator(sys.argv[3])
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
