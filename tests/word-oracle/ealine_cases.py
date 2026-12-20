# -*- coding: utf-8 -*-
"""Word 16 East Asian font line height matrix (docs/office/word-ealine-model.md): the single line height and baseline of East Asian
fonts (Batang, Gulim, 함초롬바탕, Noto Sans KR, Yu Gothic, SimSun...) next to Latin fonts; which fonts take it (code page bits,
glyphs), the text that brings it (Latin text in an East Asian face, Hangul in an eastAsia face), sizes, line rules, empty paragraphs,
compatibility modes, the document grid and w:lang.

    python -I tests/word-oracle/ealine_cases.py build DIR
    python -I tests/word-oracle/ealine_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX (A4, margins 1 in, compatibility mode 15): `B001 before` (TNR 12, 8 pt after), six one-line test paragraphs
(single spacing, no space before or after, a TNR 12 mark unless the case says otherwise), `AFTER line` (TNR 12). The PDF is read as
tab_cases.py reads it; each line's baseline is the origin y of its characters. The pitch of the test lines is the line height; the
first test baseline less the top of its line (B001's baseline + TNR's depth 443/2048 em + 8 pt) is the height above the baseline,
and the AFTER baseline less the last test baseline less TNR's height above the baseline (13.80 - 2.596 pt) is the depth under it.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

# East Asian fonts (code page bits; glyphs for 가 一 あ), then Latin fonts as controls. Word with a Korean user interface knows the
# Hancom fonts only by their Korean names (함초롬바탕...); under their English names (HCR Batang...) it substitutes other fonts.
FACES = {
    "bat": "Batang", "batche": "BatangChe", "gul": "Gulim", "dot": "Dotum", "gun": "Gungsuh", "ngul": "New Gulim",
    "hyg": "HYGothic-Medium", "pyun": "Pyunji R", "ami": "Ami R", "hcrb": "HCR Batang", "hcrd": "HCR Dotum",
    "hgot": "Hancom Gothic", "malang": "Hancom MalangMalang Regular", "hcrbk": "함초롬바탕", "hcrdk": "함초롬돋움", "hgotk": "한컴 고딕", "mal": "Malgun Gothic", "malsl": "Malgun Gothic Semilight",
    "nsans": "Noto Sans KR", "nserif": "Noto Serif KR", "yug": "Yu Gothic", "yugui": "Yu Gothic UI", "msg": "MS Gothic",
    "yahei": "Microsoft YaHei", "jheng": "Microsoft JhengHei", "sim": "SimSun", "nsim": "NSimSun", "ming": "MingLiU-ExtB",
    "phet": "Phetsarath OT",
    "tnr": "Times New Roman", "cal": "Calibri", "ari": "Arial", "cam": "Cambria",
}
LATIN = ["Line one text", "Line two text", "Line three", "Line four", "Line five", "Line six"]
KO = ["가나다 한글 1", "라마바 한글 2", "사아자 한글 3", "차카타 한글 4", "파하 한글 5", "가나 한글 6"]
HAN = ["一二三 漢字 1", "四五六 漢字 2", "七八九 漢字 3", "十百千 漢字 4", "上中下 漢字 5", "日月 漢字 6"]
KANA = ["あいう かな 1", "えおか かな 2", "きくけ かな 3", "こさし かな 4", "すせそ かな 5", "たち かな 6"]
CJK_TEXT = {"yug": HAN, "yugui": HAN, "msg": KANA, "yahei": HAN, "jheng": HAN, "sim": HAN, "nsim": HAN}


def rfonts(latin, east, hint=None):
    a, e = FACES[latin], FACES[east]
    return f'<w:rFonts w:ascii="{a}" w:hAnsi="{a}" w:eastAsia="{e}" w:cs="{a}"' + (f' w:hint="{hint}"' if hint else "") + "/>"


def rpr(latin="tnr", east="mal", size=12, hint=None):
    return f'<w:rPr>{rfonts(latin, east, hint)}<w:sz w:val="{L.half(size)}"/><w:szCs w:val="{L.half(size)}"/></w:rPr>'


def r(text, **kw):
    return f'<w:r>{rpr(**kw)}<w:t xml:space="preserve">{L.escape(text)}</w:t></w:r>'


def para(body, line=240, rule="auto", mark=None):
    """A paragraph: no space before or after, `line`/`rule`, a mark (`mark` an rPr, TNR 12 by default)."""
    ppr = f'<w:spacing w:before="0" w:after="0" w:line="{line}" w:lineRule="{rule}"/>' + (mark or L.mark8())
    return f"<w:p><w:pPr>{ppr}</w:pPr>{body}</w:p>"


def styles(lang='<w:lang w:val="en-US" w:eastAsia="ko-KR"/>'):
    return (L.XML_HEAD + f'<w:styles {L.W_NS}><w:docDefaults><w:rPrDefault><w:rPr>{rfonts("tnr", "mal")}<w:sz w:val="24"/>'
            f'<w:szCs w:val="24"/>{lang}</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" '
            'w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" '
            'w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name '
            'w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" '
            'w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
            "</w:styles>")


def case(cid, params, test, **extra):
    c = L.case8(f"eal/{cid}", "EAL", params, T.B001 + test + T.AFTER, chars=True)
    c.setdefault("styles_xml", styles())
    c.update(extra)
    return c


def six(texts, line=240, rule="auto", mark=None, **kw):
    return "".join(para(r(t, **kw), line, rule, mark) for t in texts)


def ea_text(face):
    return CJK_TEXT.get(face, KO)


def fam_font():
    """Each font at 12 pt for every face of the run (ascii = eastAsia): Latin text, and East Asian text (Hangul; Han or kana for the
    Chinese and Japanese fonts)."""
    out = []
    for face in FACES:
        out.append(case(f"font/{face}_la", {"face": face, "text": "latin"}, six(LATIN, latin=face, east=face)))
        if face not in ("tnr", "cal", "ari", "cam"):
            out.append(case(f"font/{face}_ea", {"face": face, "text": "ea"}, six(ea_text(face), latin=face, east=face)))
    return out


def fam_size():
    """Batang, 함초롬바탕, Noto Sans KR, Yu Gothic and Malgun Gothic at 9, 10, 10.5, 11, 14 and 20 pt (Hangul or Han text)."""
    out = []
    for face in ("bat", "hcrbk", "nsans", "yug", "mal"):
        for size in (9, 10, 10.5, 11, 14, 20):
            out.append(case(f"size/{face}{size}", {"face": face, "size": size}, six(ea_text(face), latin=face, east=face, size=size)))
    return out


def fam_mix():
    """TNR ascii with an East Asian eastAsia face: Latin text only (the eastAsia face unused), Hangul text, Latin text with
    w:hint eastAsia; Calibri ascii with Batang Hangul; Batang ascii with TNR... (Latin text in an East Asian ascii face is font/*_la)."""
    out = []
    for east in ("bat", "hcrbk", "nsans", "mal"):
        out.append(case(f"mix/tnr_{east}_la", {"latin": "tnr", "east": east, "text": "latin"}, six(LATIN, east=east)))
        out.append(case(f"mix/tnr_{east}_ko", {"latin": "tnr", "east": east, "text": "ko"}, six(KO, east=east)))
        out.append(case(f"mix/tnr_{east}_hint", {"latin": "tnr", "east": east, "text": "latin", "hint": "eastAsia"},
                        six(LATIN, east=east, hint="eastAsia")))
    out.append(case("mix/cal_bat_ko", {"latin": "cal", "east": "bat", "text": "ko"}, six(KO, latin="cal", east="bat")))
    # One Hangul character in a Latin line, and a Batang run of Latin text inside a TNR line.
    body = "".join(para(r(f"Latin line {k} ") + r("가", east="bat")) for k in range(1, 7))
    out.append(case("mix/tnr_one_bat_ko", {"latin": "tnr", "east": "bat", "text": "Latin + one 가"}, body))
    body = "".join(para(r(f"Latin line {k} ") + r("Batang", latin="bat", east="bat")) for k in range(1, 7))
    out.append(case("mix/tnr_bat_run", {"latin": "tnr", "run": "bat", "text": "Latin + Batang Latin run"}, body))
    return out


def fam_rule():
    """Batang, 함초롬바탕 and Noto Sans KR (Hangul) with 1.15, 1.5 and double spacing, exactly 18 pt, at least 12 and at least 20 pt."""
    out = []
    rules = {"m115": (276, "auto"), "m15": (360, "auto"), "m2": (480, "auto"), "exact18": (360, "exact"), "atleast12": (240, "atLeast"),
             "atleast20": (400, "atLeast")}
    for face in ("bat", "hcrbk", "nsans"):
        for name, (line, rule) in rules.items():
            out.append(case(f"rule/{face}_{name}", {"face": face, "line": line, "rule": rule},
                            six(KO, line, rule, latin=face, east=face)))
    return out


def fam_empty():
    """Empty paragraphs whose mark is Batang, 함초롬바탕, Noto Sans KR or Malgun Gothic 12 pt (ascii = eastAsia), and a TNR mark
    whose eastAsia face is Batang."""
    out = []
    for face in ("bat", "hcrbk", "nsans", "mal"):
        mark = rpr(face, face)
        out.append(case(f"empty/{face}", {"mark": face}, "".join(para("", mark=mark) for _ in range(6))))
    mark = rpr("tnr", "bat")
    out.append(case("empty/tnr_bat", {"mark": "tnr/bat"}, "".join(para("", mark=mark) for _ in range(6))))
    return out


def fam_doc():
    """Batang (Hangul) under compatibility modes 14 and 11, the document grid of Word's Korean template (w:linePitch 360 without
    and with w:type lines), and a document whose default w:lang has no East Asian language."""
    out = []
    for mode in (14, 11):
        c = case(f"doc/compat{mode}", {"compat": mode, "face": "bat"}, six(KO, latin="bat", east="bat"))
        c["settings_compat"] = mode
        out.append(c)
    for name, grid in (("grid", '<w:docGrid w:linePitch="360"/>'), ("grid_lines", '<w:docGrid w:type="lines" w:linePitch="360"/>')):
        c = case(f"doc/{name}", {"docGrid": grid, "face": "bat"}, six(KO, latin="bat", east="bat"))
        c["doc_grid"] = grid
        out.append(c)
    out.append(case("doc/lang_en", {"lang_default": "en-US only", "face": "bat"}, six(KO, latin="bat", east="bat"),
                    styles_xml=styles(lang='<w:lang w:val="en-US"/>')))
    return out


# Latin fonts whose Windows height (usWinAscent + usWinDescent) is larger than hhea ascender + descender + lineGap, a few with
# USE_TYPO_METRICS (Cascadia Mono, Sitka Text, Gabriola), and controls whose hhea height is the larger (TNR, Georgia) or equal
# (Calibri), for `fam_win`.
WIN_FACES = {
    "bkant": "Book Antiqua", "corbel": "Corbel", "foot": "Footlight MT Light", "bask": "Baskerville Old Face", "stencil": "Stencil",
    "wide": "Wide Latin", "casc": "Cascadia Mono", "sitka": "Sitka Text", "gab": "Gabriola", "eleph": "Elephant", "ink": "Ink Free",
    "mistral": "Mistral", "onyx": "Onyx", "tnr": "Times New Roman", "geo": "Georgia", "cal": "Calibri",
}


def fam_win():
    """Each WIN_FACES font at 12 and 48 pt, Latin text (ascii = eastAsia)."""
    out = []
    for face, name in WIN_FACES.items():
        FACES.setdefault(face, name)
        for size in (12, 48):
            out.append(case(f"win/{face}{size}", {"face": name, "size": size}, six(LATIN, latin=face, east=face, size=size)))
    return out


def all_cases():
    return fam_font() + fam_size() + fam_mix() + fam_rule() + fam_empty() + fam_doc() + fam_win()


def write(path, c):
    L.write_docx8(path, c)
    mode, grid = c.get("settings_compat"), c.get("doc_grid")
    if not (mode or grid):
        return
    import zipfile
    tmp = path + ".tmp"
    with zipfile.ZipFile(path) as src, zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as dst:
        for item in src.infolist():
            data = src.read(item.filename)
            if mode and item.filename == "word/settings.xml":
                data = data.replace(b'w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"',
                                    f'w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{mode}"'.encode())
            if grid and item.filename == "word/document.xml":
                data = data.replace(b"</w:sectPr>", grid.encode() + b"</w:sectPr>")
            dst.writestr(item, data)
    os.replace(tmp, path)


def set_generator(out):
    """Names this script in the meta line of `out` (tab_cases.measure writes its own name)."""
    with open(out, encoding="utf-8") as f:
        lines = f.read().split("\n")
    lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/ealine_cases.py measure", 1)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))


def main():
    T.all_cases = all_cases  # tab_cases.build and measure run over these cases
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
