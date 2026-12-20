# -*- coding: utf-8 -*-
"""Word 16 distributed alignment matrix (docs/office/word-distribute-model.md): how a w:jc="distribute" paragraph spreads its
lines, the last line and a one-line paragraph above all. Texts: Latin (TNR), Hangul (Malgun Gothic, Batang), Hangul without
spaces, Latin and Hangul with East Asian / Latin gaps, digits, punctuation, trailing spaces; one to many characters; a line break,
tabs, indents, 10 and 20 pt and mixed sizes; compatibility modes 15, 14 and 12, w:autoSpaceDE off; w:jc both as the control.

    python -I tests/word-oracle/distribute_cases.py build DIR
    python -I tests/word-oracle/distribute_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX (A4, margins 1 in): `B001 before` (8 pt after), the test paragraphs (single spacing, no space, a TNR 12
mark), `AFTER line`. The PDF is read as tab_cases.py reads it.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import autospace_cases as A  # noqa: E402
import justify_cases as J  # noqa: E402
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

LA = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo sierra tango"
KO = " ".join(J.KO_WORDS)
KO_NOSP = "가나다라마바사아자차카타파하" * 4

# One-line paragraphs: key -> (latin font, east font, text)
SHORT = {
    "la1": ("tnr", "mal", "a"),
    "la2": ("tnr", "mal", "ab"),
    "la4": ("tnr", "mal", "kilo"),
    "la3w": ("tnr", "mal", "kilo lima mike"),
    "la_trail": ("tnr", "mal", "kilo lima   "),
    "la_lead": ("tnr", "mal", "  kilo lima"),
    "punct": ("tnr", "mal", "a, b. c!"),
    "dig": ("tnr", "mal", "12345"),
    "ko1": ("tnr", "mal", "가"),
    "ko2": ("tnr", "mal", "가나"),
    "ko3w": ("tnr", "mal", "가나다 라마바 사아자"),
    "ko_nosp": ("tnr", "mal", "가나다라마바사"),
    "bat3w": ("bat", "bat", "가나다 라마바 사아자"),
    "mix": ("tnr", "mal", "abc가나 abc가나"),
    "hl": ("tnr", "mal", "가나abc 가나abc"),
    "hd": ("tnr", "mal", "가나12 가나12"),
}
# Paragraphs of several lines
LONG = {
    "la": ("tnr", "mal", LA),
    "ko": ("tnr", "mal", KO),
    "ko_nosp": ("tnr", "mal", KO_NOSP),
    "mix": ("tnr", "mal", " ".join(["abc가나"] * 24)),
}


def para(body, jc="distribute", ind="", de=None):
    ppr = ((f'<w:autoSpaceDE w:val="{de}"/>' if de is not None else "")
           + '<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>' + ind
           + (f'<w:jc w:val="{jc}"/>' if jc else "") + L.mark8())
    return f"<w:p><w:pPr>{ppr}</w:pPr>{body}</w:p>"


def runs(*parts, latin="tnr", east="mal", size=12):
    """Runs of `parts`: "\\t" a tab, "\\n" a line break, other text a run in `latin` / `east` at `size` pt; a (text, size) pair
    sets its own size."""
    out = []
    for p in parts:
        if p == "\t":
            out.append(f"<w:r>{A.rpr(latin=latin, east=east, size=size)}<w:tab/></w:r>")
        elif p == "\n":
            out.append(f"<w:r>{A.rpr(latin=latin, east=east, size=size)}<w:br/></w:r>")
        elif isinstance(p, tuple):
            out.append(A.r(p[0], latin=latin, east=east, size=p[1]))
        else:
            out.append(A.r(p, latin=latin, east=east, size=size))
    return "".join(out)


def case(cid, params, test, compat=15):
    c = J.case(cid, params, test, compat=compat)
    c["id"] = f"dis/{cid}"
    c["family"] = "DIS"
    return c


def fam_short():
    """One paragraph per text of SHORT: distribute, then both, then center (the natural width and its centre)."""
    out = []
    for key, (latin, east, text) in SHORT.items():
        body = "".join(para(runs(text, latin=latin, east=east), jc) for jc in ("distribute", "both", "center"))
        out.append(case(f"short/{key}", {"text": text, "latin": latin, "east": east, "jc": ["distribute", "both", "center"]}, body))
    return out


def fam_long():
    """A paragraph of several lines, distribute and both."""
    out = []
    for key, (latin, east, text) in LONG.items():
        body = "".join(para(runs(text, latin=latin, east=east), jc) for jc in ("distribute", "both"))
        out.append(case(f"long/{key}", {"text": key, "jc": ["distribute", "both"]}, body))
    return out


def fam_more():
    out = []
    # A line break: the line before it and the line after it
    body = para(runs("alpha bravo", "\n", "charlie delta echo")) + para(runs("가나다 라마", "\n", "바사아 자차카")) + para(runs("alpha bravo", "\n"))
    out.append(case("more/break", {"paras": ["la br la", "ko br ko", "la br end"]}, body))
    # Tabs: text after a tab, a tab first, two tabs
    body = para(runs("ab", "\t", "cd ef gh")) + para(runs("\t", "kilo lima")) + para(runs("ab", "\t", "cd", "\t", "ef"))
    out.append(case("more/tab", {"paras": ["ab tab cd ef gh", "tab kilo lima", "ab tab cd tab ef"]}, body))
    # Indents: left and right 1 in, first line 0.5 in, hanging 0.5 in (two lines)
    body = (para(runs("kilo lima mike"), ind='<w:ind w:left="1440" w:right="1440"/>')
            + para(runs("kilo lima mike"), ind='<w:ind w:firstLine="720"/>')
            + para(runs(LA), ind='<w:ind w:left="720" w:hanging="720"/>'))
    out.append(case("more/ind", {"paras": ["left right 1440", "firstLine 720", "hanging 720 two lines"]}, body))
    # Sizes
    body = (para(runs("kilo lima", size=20)) + para(runs("kilo lima", size=10)) + para(runs("가나다 라마", size=20))
            + para(runs(("ab", 12), ("CD", 24), ("ef", 12))))
    out.append(case("more/size", {"paras": ["la 20", "la 10", "ko 20", "ab12 CD24 ef12"]}, body))
    # w:autoSpaceDE off
    body = para(runs("abc가나 abc가나"), de=0) + para(runs(" ".join(["abc가나"] * 24)), de=0)
    out.append(case("more/de0", {"paras": ["mix", "mix long"], "autoSpaceDE": 0}, body))
    # Compatibility modes
    for compat in (14, 12):
        body = "".join(para(runs(t)) for t in ("kilo lima mike", "가나다 라마바 사아자", "abc가나 abc가나", LA))
        out.append(case(f"more/compat{compat}", {"paras": ["la3w", "ko3w", "mix", "la long"], "compat": compat}, body, compat=compat))
    return out


def fam_extra():
    """24th round (word-distribute-model.md U2, U3): Latin lines of long words whose space share cannot fill them, distribute then
    both; one-character lines with spaces before or after them, a line of spaces only, a Hangul and a Latin character."""
    words = ["Antidisestablishment", "Counterrevolutionary", "Incomprehensibilities", "Uncharacteristically",
             "Electroencephalograph", "Interdisciplinary", "Misunderstanding", "Overcompensation", "Representationalism",
             "Telecommunications", "Unconstitutionally", "Disproportionately"]
    gap = " ".join(words)
    body = para(runs(gap)) + para(runs(gap), "both")
    out = [case("extra/la_gap", {"paras": ["long words distribute", "long words both"]}, body)]
    texts = ["가", "  가", "가  ", "  a", "a", "   "]
    body = "".join(para(runs(t)) for t in texts)
    out.append(case("extra/one", {"paras": texts}, body))
    return out


def all_cases():
    return fam_short() + fam_long() + fam_more() + fam_extra()


def set_generator(out):
    with open(out, encoding="utf-8") as f:
        lines = f.read().split("\n")
    lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/distribute_cases.py measure", 1)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))


def main():
    T.all_cases = all_cases
    T.write = J.write
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        T.build(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure":
        T.measure(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
        set_generator(sys.argv[3])
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
