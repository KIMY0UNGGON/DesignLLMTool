# -*- coding: utf-8 -*-
"""Word 16 kerning and ligature matrix (docs/office/word-kern-model.md): pair kerning by w:kern (its threshold, inheritance, run
boundaries, letter spacing, fonts with a kern table and with GPOS only, Hangul) and ligatures by w14:ligatures.

    python -I tests/word-oracle/kern_cases.py build DIR
    python -I tests/word-oracle/kern_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX (A4, margins 1 in, TNR 12, compatibility mode 15): `B001 before` (8 pt after), the test paragraph(s), `AFTER
line`. The PDF is read as tab_cases.py reads it: words with x (`lines`) and every character of page 1 with its origin and advance
(`chars`); the gap between two origins is the advance Word used, kerning included.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

FACES = {"tnr": "Times New Roman", "cal": "Calibri", "ari": "Arial", "cam": "Cambria", "mal": "Malgun Gothic", "geo": "Georgia"}
W14 = 'xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"'
# Pairs most Latin fonts kern (kern table or GPOS), digits, the space before A, T, V, W, Y, and letters without pairs.
PAIRS = "AV AW AY Av Aw Ay LT LV LY P. PA T, T. Ta Te To Ty V, V. VA Va Ve Vo W. WA Wa We Y. YA Ya Yo"
SPACES = "1 A 1 T 1 V 1 W 1 Y 11 77 r. y. f, ff"
PLAIN = "mnmn ilil HOHO xyz"
LIGS = "fi fl ff ffi ffl office afflict Th st ct"
KO = "가나다 한국어 AV To 가A 다V"


def rpr(face, size, kern=None, spacing=None, lig=None, b=False):
    """A w:rPr in schema order: fonts, w:b, w:spacing (twips), w:kern (half-points), w:sz, w:szCs, w14:ligatures."""
    f = FACES[face]
    return (f'<w:rPr><w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{f}" w:cs="{f}"/>' + ("<w:b/>" if b else "")
            + (f'<w:spacing w:val="{spacing}"/>' if spacing is not None else "") + (f'<w:kern w:val="{kern}"/>' if kern is not None else "")
            + f'<w:sz w:val="{L.half(size)}"/><w:szCs w:val="{L.half(size)}"/>'
            + (f'<w14:ligatures {W14} w14:val="{lig}"/>' if lig else "") + "</w:rPr>")


def r(text, face="tnr", size=12, **kw):
    return f'<w:r>{rpr(face, size, **kw)}<w:t xml:space="preserve">{L.escape(text)}</w:t></w:r>'


def para(body):
    return T.p(body)


def styles(kern=None, face="tnr", size=12, extra=""):
    """styles.xml with `kern` (half-points) in w:rPrDefault (None: no w:kern)."""
    f = FACES[face]
    k = f'<w:kern w:val="{kern}"/>' if kern is not None else ""
    return (L.XML_HEAD + f'<w:styles {L.W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{f}" w:hAnsi="{f}" '
            f'w:eastAsia="{f}" w:cs="{f}"/>{k}<w:sz w:val="{L.half(size)}"/><w:szCs w:val="{L.half(size)}"/><w:lang w:val="en-US" '
            'w:eastAsia="ko-KR"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" '
            'w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal">'
            '<w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal '
            'Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" '
            'w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
            + extra + "</w:styles>")


def case(cid, params, test, **extra):
    c = L.case8(f"kern/{cid}", "KERN", params, T.B001 + test + T.AFTER, chars=True)
    c.update(extra)
    return c


def texts(face, size, **kw):
    """The three Latin test lines in `face` at `size`, one paragraph each."""
    return "".join(para(r(t, face, size, **kw)) for t in (PAIRS, SPACES, PLAIN))


def fam_kern():
    """w:kern on the runs: none, 1 pt (2), and the threshold (w:kern is the smallest size kerned, in half-points)."""
    out = []
    for face in ("tnr", "cal", "ari", "cam", "geo"):
        out.append(case(f"none/{face}12", {"face": face, "size": 12, "kern": None}, texts(face, 12)))
        out.append(case(f"k2/{face}12", {"face": face, "size": 12, "kern": 2}, texts(face, 12, kern=2)))
    for face in ("tnr", "cal"):
        out.append(case(f"k2/{face}36", {"face": face, "size": 36, "kern": 2}, para(r(PAIRS[:23], face, 36, kern=2))))
        out.append(case(f"none/{face}36", {"face": face, "size": 36, "kern": None}, para(r(PAIRS[:23], face, 36))))
    # Threshold: w:kern 24 at 12 pt (equal), 25 at 12 pt (above the size), 24 at 11.5 pt and 11 pt, 22 at 11 pt.
    for kern, size in ((24, 12), (25, 12), (24, 11.5), (24, 11), (22, 11)):
        out.append(case(f"thr/k{kern}_s{size}", {"face": "tnr", "size": size, "kern": kern}, para(r(PAIRS, "tnr", size, kern=kern))))
    return out


def fam_inherit():
    """w:kern from w:rPrDefault, from a character style, and w:kern 0 over a kerned default."""
    out = []
    out.append(case("inh/default2", {"kern_default": 2}, para(r(PAIRS)), styles_xml=styles(kern=2)))
    out.append(case("inh/default2_off0", {"kern_default": 2, "kern": 0}, para(r(PAIRS, kern=0)), styles_xml=styles(kern=2)))
    cs = ('<w:style w:type="character" w:customStyle="1" w:styleId="K"><w:name w:val="K"/><w:rPr><w:kern w:val="2"/></w:rPr>'
          '</w:style>')
    body = f'<w:r><w:rPr><w:rStyle w:val="K"/>{rpr("tnr", 12)[7:-8]}</w:rPr><w:t xml:space="preserve">{L.escape(PAIRS)}</w:t></w:r>'
    out.append(case("inh/charstyle", {"rstyle": "K"}, para(body), styles_xml=styles(extra=cs)))
    return out


def fam_runs():
    """Pairs split over two runs: the same properties, another font, another size, bold, and only one run kerned."""
    out = []
    pairs = ["AV", "To", "Ty", "WA", "Yo", "LT"]
    for name, a, b in (("same", {}, {}), ("cal_b", {}, {"face": "cal"}), ("size_b", {}, {"size": 14}), ("bold_b", {}, {"b": True})):
        body = "".join(r(x[0], kern=2, **a) + r(x[1] + " ", kern=2, **b) for x in pairs)
        out.append(case(f"runs/{name}", {"split": name}, para(body)))
    body = "".join(r(x[0], kern=2) + r(x[1] + " ") for x in pairs)
    out.append(case("runs/first_only", {"split": "first_only"}, para(body)))
    body = "".join(r(x[0]) + r(x[1] + " ", kern=2) for x in pairs)
    out.append(case("runs/second_only", {"split": "second_only"}, para(body)))
    return out


def fam_spacing():
    """w:kern with w:spacing (letter spacing, twips) 20 and −10; justified kerned line."""
    out = []
    for sp in (20, -10):
        out.append(case(f"sp/{sp}", {"spacing": sp, "kern": 2}, para(r(PAIRS, spacing=sp, kern=2))))
        out.append(case(f"sp/{sp}_none", {"spacing": sp}, para(r(PAIRS, spacing=sp))))
    long = (PAIRS + " ") * 3
    out.append(case("jc/both_k2", {"jc": "both", "kern": 2}, T.p(r(long, kern=2), jc="both")))
    return out


def fam_ko():
    """Malgun Gothic text with Hangul and Latin pairs, kerned and not, at 12 pt; and the Korean default (kern 2, Malgun 11)."""
    out = []
    for kern in (None, 2):
        out.append(case(f"ko/mal12_{kern}", {"face": "mal", "kern": kern}, para(r(KO, "mal", 12, kern=kern))
                        + para(r(PAIRS, "mal", 12, kern=kern))))
    return out


def fam_lig():
    """w14:ligatures none, standard, standardContextual, historical, all and absent; with and without w:kern."""
    out = []
    for face in ("cal", "cam", "tnr", "geo"):
        for lig in (None, "none", "standard", "standardContextual", "historical", "all"):
            out.append(case(f"lig/{face}_{lig}", {"face": face, "lig": lig}, para(r(LIGS, face, 12, lig=lig))))
        out.append(case(f"lig/{face}_standard_k2", {"face": face, "lig": "standard", "kern": 2},
                        para(r(LIGS, face, 12, lig="standard", kern=2))))
    return out


def all_cases():
    return fam_kern() + fam_inherit() + fam_runs() + fam_spacing() + fam_ko() + fam_lig()


def main():
    T.all_cases = all_cases  # tab_cases.build and measure run over these cases
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        T.build(sys.argv[2])
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "measure":
        T.measure(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) == 5 else None)
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
