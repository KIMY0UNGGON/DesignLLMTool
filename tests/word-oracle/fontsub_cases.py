# -*- coding: utf-8 -*-
"""Word 16 font name resolution and substitution matrix (docs/office/word-font-model.md): which names of an installed font Word
finds (legacy family, Korean names, typographic family, full and PostScript names, named instances, registry substitutes), what it
draws for a font it does not find (no font table entry; w:altName, w:panose1, w:family, w:pitch and w:charset of the font table;
a theme; the document defaults; w:lang), and which font draws characters the run's font lacks (per script and East Asian language).

    python -I tests/word-oracle/fontsub_cases.py build DIR
    python -I tests/word-oracle/fontsub_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX (A4, margins 1 in, compatibility mode 15): `B001 before`, the test paragraphs (12 pt, single spacing, no
space before or after), `AFTER line`. Unless a case says otherwise the test font is named in all four w:rFonts slots, and the test
paragraphs are one Latin line and one Hangul line. The PDF is read as tab_cases.py reads it: each character's font (the PDF's
PostScript name) and advance tell which font Word drew it in.
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

MISSING = "Zq Missing Face"
LATIN = "Hamburgefonstiv 0123 Name"
KO = "가나다라 한글 글꼴 0123"
HAN = "一二三 漢字 文字 0123"
KANA = "あいう かなカナ 0123"
THAI = "ภาษาไทย 0123"
DEVA = "हिन्दी भाषा 0123"
ARAB = "اللغة العربية 0123"
GREEK = "Ελληνικά Ωμέγα 0123"
SYMBOL = "★ ☎ ✓ → ∑ 0123"


def esc(text):
    return L.escape(text)


def rfonts(ascii, east=None, cs=None, hint=None):
    east = ascii if east is None else east
    cs = ascii if cs is None else cs
    h = f' w:hint="{hint}"' if hint else ""
    return f'<w:rFonts w:ascii="{esc(ascii)}" w:hAnsi="{esc(ascii)}" w:eastAsia="{esc(east)}" w:cs="{esc(cs)}"{h}/>'


def r(text, ascii, east=None, cs=None, lang=None):
    lang = f"<w:lang {lang}/>" if lang else ""
    return (f'<w:r><w:rPr>{rfonts(ascii, east, cs)}<w:sz w:val="24"/><w:szCs w:val="24"/>{lang}</w:rPr>'
            f'<w:t xml:space="preserve">{esc(text)}</w:t></w:r>')


def para(body):
    return f'<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{L.mark8()}</w:pPr>{body}</w:p>'


def lines(texts, ascii, east=None, cs=None, lang=None):
    return "".join(para(r(t, ascii, east, cs, lang)) for t in texts)


def styles(ascii="Times New Roman", east="Malgun Gothic", lang='w:val="en-US" w:eastAsia="ko-KR"'):
    return (L.XML_HEAD + f'<w:styles {L.W_NS}><w:docDefaults><w:rPrDefault><w:rPr>{rfonts(ascii, east, ascii)}<w:sz w:val="24"/>'
            f'<w:szCs w:val="24"/><w:lang {lang}/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" '
            'w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" '
            'w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name '
            'w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" '
            'w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
            "</w:styles>")


def font_entry(name, alt=None, panose=None, charset=None, family=None, pitch=None):
    """A w:font of word/fontTable.xml."""
    body = ""
    if alt is not None:
        body += f'<w:altName w:val="{esc(alt)}"/>'
    if panose is not None:
        body += f'<w:panose1 w:val="{panose}"/>'
    if charset is not None:
        body += f'<w:charset w:val="{charset}"/>'
    if family is not None:
        body += f'<w:family w:val="{family}"/>'
    if pitch is not None:
        body += f'<w:pitch w:val="{pitch}"/>'
    return f'<w:font w:name="{esc(name)}">{body}</w:font>'


def case(cid, params, test, **extra):
    c = L.case8(f"fsub/{cid}", "FSUB", params, T.B001 + test + T.AFTER, chars=True)
    c.setdefault("styles_xml", styles())
    c.update(extra)
    return c


# Names of installed fonts, as a document may give them. The font file and its name table rows are in word-font-model.md §3.
NAMES = {
    # Malgun Gothic: name ID 1 "Malgun Gothic" / "맑은 고딕"; Semilight: ID 1 "Malgun Gothic Semilight", ID 16 "Malgun Gothic".
    "mal_en": "Malgun Gothic", "mal_ko": "맑은 고딕", "mal_lower": "malgun gothic", "mal_ps": "MalgunGothic",
    "mal_bold_full": "Malgun Gothic Bold", "malsl_en": "Malgun Gothic Semilight", "malsl_ko": "맑은 고딕 Semilight",
    # Hancom fonts with Mac name records (enumerated by their Korean names under a Korean user interface).
    "hcrb_en": "HCR Batang", "hcrb_ko": "함초롬바탕", "hcrb_ps": "HCRBatang", "hgot_en": "Hancom Gothic", "hgot_ko": "한컴 고딕",
    "hgot_full": "Hancom Gothic Regular", "malang_en": "Hancom MalangMalang Regular", "malang_ko": "한컴 말랑말랑 Regular",
    "malang_typo_en": "Hancom MalangMalang", "malang_typo_ko": "한컴 말랑말랑",
    # Fonts with Windows names only (enumerated by their English names).
    "ami_en": "Ami R", "ami_ko": "휴먼아미체", "hyg_en": "HYGothic-Medium", "hyg_ko": "HY중고딕",
    # Windows Korean fonts.
    "bat_en": "Batang", "bat_ko": "바탕", "gul_en": "Gulim", "gul_ko": "굴림", "dot_ko": "돋움", "gun_ko": "궁서",
    # Typographic families and styles: ID 1 differs from ID 16.
    "segsb": "Segoe UI Semibold", "segui": "Segoe UI", "ariblk": "Arial Black", "arinar": "Arial Narrow", "yugl": "Yu Gothic Light",
    "yuguisb": "Yu Gothic UI Semibold",
    # Variable fonts and their named instances.
    "bahn": "Bahnschrift", "bahn_light": "Bahnschrift Light", "bahn_sbc": "Bahnschrift SemiBold Condensed",
    "nsans": "Noto Sans KR", "nsans_light": "Noto Sans KR Light", "nsans_medium": "Noto Sans KR Medium",
    # Latin names: case, PostScript name, the FontSubstitutes registry (Times -> Times New Roman, Helvetica -> Arial).
    "tnr": "Times New Roman", "tnr_lower": "times new roman", "tnr_ps": "TimesNewRomanPSMT", "times": "Times", "helv": "Helvetica",
    "tnr_space": "Times New Roman ",
    # Chinese and Japanese names.
    "sim_en": "SimSun", "sim_zh": "宋体", "yahei_en": "Microsoft YaHei", "yahei_zh": "微软雅黑", "msg_en": "MS Gothic",
    "msg_ja": "ＭＳ ゴシック", "msmincho": "MS Mincho", "yumin": "Yu Mincho",
}


def fam_name():
    """Each name in all four slots: a Latin line and a Hangul line."""
    return [case(f"name/{key}", {"name": name}, lines([LATIN, KO], name)) for key, name in NAMES.items()]


def fam_miss():
    """A font no system has (no font table entry) in one slot or all: which font Word draws instead, with and without a theme, with
    other document defaults and East Asian languages."""
    out = [
        case("miss/ascii", {"ascii": MISSING, "eastAsia": "Malgun Gothic"}, lines([LATIN, KO], MISSING, "Malgun Gothic")),
        case("miss/east", {"ascii": "Times New Roman", "eastAsia": MISSING}, lines([LATIN, KO], "Times New Roman", MISSING)),
        case("miss/all", {"all": MISSING}, lines([LATIN, KO, HAN], MISSING)),
        case("miss/all_theme", {"all": MISSING, "theme": "Calibri Light/Calibri"}, lines([LATIN, KO], MISSING), theme=L.theme8()),
        case("miss/all_def_arial", {"all": MISSING, "defaults": "Arial/Batang"}, lines([LATIN, KO], MISSING),
             styles_xml=styles("Arial", "Batang")),
        case("miss/all_def_miss", {"all": MISSING, "defaults": "missing"}, lines([LATIN, KO], MISSING),
             styles_xml=styles(MISSING, MISSING)),
        case("miss/east_ja", {"eastAsia": MISSING, "lang": "ja-JP"}, lines([KANA, HAN, KO], "Times New Roman", MISSING),
             styles_xml=styles(lang='w:val="en-US" w:eastAsia="ja-JP"')),
        case("miss/east_zh", {"eastAsia": MISSING, "lang": "zh-CN"}, lines([HAN, KO], "Times New Roman", MISSING),
             styles_xml=styles(lang='w:val="en-US" w:eastAsia="zh-CN"')),
        case("miss/east_nolang", {"eastAsia": MISSING, "lang": "en-US only"}, lines([KO, HAN], "Times New Roman", MISSING),
             styles_xml=styles(lang='w:val="en-US"')),
        case("miss/ascii_bold", {"ascii": MISSING, "bold": True}, "".join(
            para(f'<w:r><w:rPr>{rfonts(MISSING, "Malgun Gothic")}<w:b/><w:sz w:val="24"/></w:rPr><w:t>{esc(t)}</w:t></w:r>')
            for t in (LATIN, KO))),
    ]
    return out


# Font table entries for the missing font: (key, params of font_entry).
FTAB = [
    ("alt_arial", {"alt": "Arial"}), ("alt_batang_ko", {"alt": "바탕"}), ("alt_malgun", {"alt": "Malgun Gothic"}),
    ("alt_missing", {"alt": "Zq Other Missing"}),
    ("panose_serif", {"panose": "02020603050405020304"}), ("panose_sans", {"panose": "020B0604020202020204"}),
    ("panose_mono", {"panose": "02070309020205020404"}), ("panose_malgun", {"panose": "020B0503020000020004"}),
    ("panose_batang", {"panose": "02030600000101010101"}), ("panose_script", {"panose": "03010101010101010101"}),
    ("family_roman", {"family": "roman"}), ("family_swiss", {"family": "swiss"}), ("family_modern", {"family": "modern"}),
    ("family_script", {"family": "script"}), ("family_decorative", {"family": "decorative"}), ("family_auto", {"family": "auto"}),
    ("modern_fixed", {"family": "modern", "pitch": "fixed"}), ("swiss_variable", {"family": "swiss", "pitch": "variable"}),
    ("charset81_swiss", {"charset": "81", "family": "swiss", "pitch": "variable"}),
    ("charset81_roman", {"charset": "81", "family": "roman", "pitch": "variable"}),
    ("charset00_swiss", {"charset": "00", "family": "swiss", "pitch": "variable"}),
    ("charset80_roman", {"charset": "80", "family": "roman", "pitch": "variable"}),
    ("charset86_swiss", {"charset": "86", "family": "swiss", "pitch": "variable"}),
    ("full_sans_ko", {"panose": "020B0503020000020004", "charset": "81", "family": "swiss", "pitch": "variable"}),
    ("full_serif_latin", {"panose": "02020603050405020304", "charset": "00", "family": "roman", "pitch": "variable"}),
    ("alt_and_panose", {"alt": "Arial", "panose": "02020603050405020304", "family": "roman"}),
]


def fam_ftab():
    """The missing font in all slots with one font table entry: a Latin line and a Hangul line."""
    out = []
    for key, entry in FTAB:
        c = case(f"ftab/{key}", {"fontTable": entry}, lines([LATIN, KO], MISSING))
        c["font_table"] = [font_entry(MISSING, **entry)]
        out.append(c)
    # An installed font whose font table entry names another alternative: Word keeps the installed font.
    c = case("ftab/installed_alt", {"name": "Arial", "fontTable": {"alt": "Times New Roman"}}, lines([LATIN, KO], "Arial"))
    c["font_table"] = [font_entry("Arial", alt="Times New Roman", panose="02020603050405020304", family="roman")]
    out.append(c)
    # The Korean name of an installed Hancom font given as w:altName of its English name.
    c = case("ftab/hcrb_alt_ko", {"name": "HCR Batang", "fontTable": {"alt": "함초롬바탕"}}, lines([LATIN, KO], "HCR Batang"))
    c["font_table"] = [font_entry("HCR Batang", alt="함초롬바탕", charset="81", family="roman", pitch="variable")]
    out.append(c)
    return out


# Installed fonts lacking the characters: (key, ascii, eastAsia, cs, texts, styles lang or None).
GLYPH = [
    ("sim_ko", "Times New Roman", "SimSun", None, [KO], None),
    ("yahei_ko", "Times New Roman", "Microsoft YaHei", None, [KO], None),
    ("msg_ko", "Times New Roman", "MS Gothic", None, [KO], None),
    ("yug_ko", "Times New Roman", "Yu Gothic", None, [KO], None),
    ("ming_han", "Times New Roman", "MingLiU-ExtB", None, [HAN, KO], None),
    ("tnr_ko", "Times New Roman", "Times New Roman", None, [KO, HAN, KANA], None),
    ("ari_ko", "Arial", "Arial", None, [KO, HAN], None),
    ("cal_ko", "Calibri", "Calibri", None, [KO, HAN], None),
    ("tnr_ko_ja", "Times New Roman", "Times New Roman", None, [KO, HAN, KANA], 'w:val="en-US" w:eastAsia="ja-JP"'),
    ("tnr_ko_zh", "Times New Roman", "Times New Roman", None, [KO, HAN], 'w:val="en-US" w:eastAsia="zh-CN"'),
    ("bat_kana", "Times New Roman", "Batang", None, [KANA], None),
    ("mal_kana", "Times New Roman", "Malgun Gothic", None, [KANA, HAN], None),
    ("tnr_thai", "Times New Roman", "Malgun Gothic", "Times New Roman", [THAI], None),
    ("tnr_deva", "Times New Roman", "Malgun Gothic", "Times New Roman", [DEVA], None),
    ("tnr_arab", "Times New Roman", "Malgun Gothic", "Times New Roman", [ARAB], None),
    ("bat_greek", "Batang", "Batang", None, [GREEK], None),
    ("hyg_greek", "HYGothic-Medium", "HYGothic-Medium", None, [GREEK], None),
    ("tnr_symbol", "Times New Roman", "Malgun Gothic", None, [SYMBOL], None),
    ("nsans_han", "Times New Roman", "Noto Sans KR", None, [HAN], None),
]


def fam_glyph():
    out = []
    for key, ascii, east, cs, texts, lang in GLYPH:
        c = case(f"glyph/{key}", {"ascii": ascii, "eastAsia": east, "cs": cs or ascii, "lang": lang or "en-US/ko-KR"},
                 lines(texts, ascii, east, cs))
        if lang:
            c["styles_xml"] = styles(lang=lang)
        out.append(c)
    return out


MALGUN_SIG = '<w:sig w:usb0="900002AF" w:usb1="29D77CFB" w:usb2="00000010" w:usb3="00000000" w:csb0="00080001" w:csb1="00000000"/>'


def fam_korean():
    """When Word takes a missing font for a Korean one (Batang for Latin text too): a Hangul name, Korean w:altName, charset 81,
    w:sig, and the English names of installed Hancom fonts with a Korean font table entry."""
    out = [case("korean/name_ko", {"name": "Zq 없는글꼴"}, lines([LATIN, KO], "Zq 없는글꼴"))]
    entries = [
        ("alt_ko_missing", MISSING, {"alt": "없는글꼴"}),
        ("alt_batang_cs81", MISSING, {"alt": "바탕", "charset": "81"}),
        ("alt_other_cs81_roman", MISSING, {"alt": "Zq Other", "charset": "81", "family": "roman", "pitch": "variable"}),
        ("hcrb_cs81", "HCR Batang", {"charset": "81"}),
        ("hcrb_alt_ko_only", "HCR Batang", {"alt": "함초롬바탕"}),
        ("hgot_cs81_swiss", "Hancom Gothic", {"charset": "81", "family": "swiss", "pitch": "variable"}),
    ]
    for key, name, entry in entries:
        c = case(f"korean/{key}", {"name": name, "fontTable": entry}, lines([LATIN, KO], name))
        c["font_table"] = [font_entry(name, **entry)]
        out.append(c)
    for key, extra in (("sig_cs81", ""), ("sig_full", '<w:panose1 w:val="020B0503020000020004"/>')):
        c = case(f"korean/{key}", {"name": MISSING, "fontTable": "charset 81 swiss variable + Malgun w:sig" + (" + panose" if extra else "")},
                 lines([LATIN, KO], MISSING))
        c["font_table"] = [f'<w:font w:name="{MISSING}">{extra}<w:charset w:val="81"/><w:family w:val="swiss"/><w:pitch w:val="variable"/>'
                           f"{MALGUN_SIG}</w:font>"]
        out.append(c)
    return out


def fam_han():
    """Han and kana (and Hangul) in Latin eastAsia fonts other than Times New Roman, Arial and Calibri."""
    out = []
    for key, face in (("cam", "Cambria"), ("geo", "Georgia"), ("cour", "Courier New"), ("seg", "Segoe UI"), ("verd", "Verdana"),
                      ("cons", "Consolas"), ("times", "Times"), ("miss", MISSING)):
        out.append(case(f"han/{key}", {"eastAsia": face}, lines([HAN, KANA, KO], "Times New Roman", face)))
    return out


def all_cases():
    return fam_name() + fam_miss() + fam_ftab() + fam_glyph() + fam_korean() + fam_han()


FONT_TABLE_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable"
FONT_TABLE_CT = "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml"


def write(path, c):
    L.write_docx8(path, c)
    table = c.get("font_table")
    if not table:
        return
    tmp = path + ".tmp"
    with zipfile.ZipFile(path) as src, zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as dst:
        for item in src.infolist():
            data = src.read(item.filename)
            if item.filename == "word/_rels/document.xml.rels":
                data = data.replace(b"</Relationships>", f'<Relationship Id="rIdFt" Type="{FONT_TABLE_REL}" Target="fontTable.xml"/>'
                                    "</Relationships>".encode())
            if item.filename == "[Content_Types].xml":
                data = data.replace(b"</Types>", f'<Override PartName="/word/fontTable.xml" ContentType="{FONT_TABLE_CT}"/></Types>'.encode())
            dst.writestr(item, data)
        dst.writestr("word/fontTable.xml", L.XML_HEAD + f'<w:fonts {L.W_NS}>' + "".join(table) + "</w:fonts>")
    os.replace(tmp, path)


def set_generator(out):
    with open(out, encoding="utf-8") as f:
        lines_ = f.read().split("\n")
    lines_[0] = lines_[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/fontsub_cases.py measure", 1)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines_))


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
