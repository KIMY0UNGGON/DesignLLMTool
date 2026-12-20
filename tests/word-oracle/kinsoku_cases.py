# -*- coding: utf-8 -*-
"""Word 16 East Asian line breaking matrix (docs/office/word-kinsoku-model.md): which characters may not end or start a line
(`w:kinsoku`), punctuation hanging past the right edge (`w:overflowPunct`), and Latin words broken anywhere in East Asian text
(`w:wordWrap` off).

    python -I tests/word-oracle/kinsoku_cases.py build DIR
    python -I tests/word-oracle/kinsoku_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX as docgrid_cases.py writes it without a document grid (A4, margins 1 in, compatibility mode 15, TNR 12 /
Malgun Gothic document defaults): `B001 before`, the test paragraphs (single spacing, no space, a TNR 12 mark), `AFTER line`.
The test paragraphs are Batang 12 pt Hangul with TNR Latin, a right indent of 126 twips: 37 Hangul (444 pt) fill a 445.0 pt
line, so the 38th character, a TNR full stop (3 pt) or a full-width one (12 pt), runs past the edge.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import docgrid_cases as D  # noqa: E402
import ealine_cases as E  # noqa: E402
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

KO = "가나다라마바사아자차카타파하" * 3
K37, K36, K35 = KO[:37], KO[:36], KO[:35]
NEXT = "나다라마"
CLOSE = [".", ",", "。", "、", "」", ")", "!", "?", "%", ":", ";", "”", "’", ".”", "…", "）", "，", "．"]
OPEN = ["(", "「", "“", "（", "$", "["]


def case(cid, params, test, **extra):
    c = L.case8(f"kin/{cid}", "KIN", params, T.B001 + test + T.AFTER, chars=True)
    c.update(extra)
    lang = params.get("lang")
    eastasia = "" if lang == "none" else f' w:eastAsia="{lang}"'
    c["styles_xml"] = D.styles().replace(' w:eastAsia="ko-KR"', eastasia, 1) if lang else D.styles()
    c["doc_grid"] = ""
    c["params"] = dict(params)
    return c


CLOSE2 = ["!", "%", ")", "]", "}", "¢", "°", "‰", "′", "″", "℃", "〉", "》", "』", "】", "〕", "！", "％", "：", "；", "？", "］",
          "｝", "・", "ー", "ぁ", "ゃ", "‥", "·", "'", '"', "—", "–", "-", "~", "～", "｡", "､", "〜"]
OPEN2 = ["{", "£", "¥", "‘", "〈", "《", "『", "【", "〔", "＄", "［", "｛", "￡", "￥", "₩", "￦", "#", "@", "'", '"']
CLOSE3 = ["｣", "〗", "〙", "〞", "ゝ"]
OPEN3 = ["\\", "｢", "〖", "〘", "〝"]
LANG_CLOSE = [".", "。", "、", "…", "‰", "」", "％", "°", "ー", "ぁ"]
KANA37 = ("あいうえおかきくけこさしすせそたちつてと" * 2)[:37]
HANJA37 = ("漢字文化圈大韓民國首都" * 4)[:37]
HANJA_SPACED = " ".join(["漢字文化", "大韓民國", "首都"] * 8)
WORD = ["가나.", "가나。", "가나」", "가나다", "가나?", "가나,", "가나.”"]


def p(text, extra="", jc=None, right=126, run_lang=None):
    """One Batang/TNR 12 pt paragraph, right indent `right` twips, `extra` before w:spacing (w:kinsoku, w:overflowPunct,
    w:wordWrap), the run's East Asian language `run_lang`."""
    mark = f'<w:ind w:right="{right}"/>' + (f'<w:jc w:val="{jc}"/>' if jc else "") + L.mark8()
    run = E.r(text, latin="tnr", east="bat")
    if run_lang:
        run = run.replace("</w:rPr>", f'<w:lang w:eastAsia="{run_lang}"/></w:rPr>', 1)
    return D.para(run, mark=mark, extra=extra)


def family(name, extra="", jc=None):
    """Closing punctuation as the 38th character, then opening punctuation as the 37th, then a Latin word ending in a full stop
    that runs 0.66 pt past the edge, and a Latin word that crosses the edge."""
    close = "".join(p(K37 + c + NEXT, extra, jc) for c in CLOSE)
    opening = "".join(p(K36 + c + NEXT, extra, jc) for c in OPEN)
    latin = p(K35 + " abcd." + NEXT, extra, jc) + p(K35 + " abcdefgh" + NEXT, extra, jc) + p(K33 + "abcdefghijkl" + NEXT, extra, jc)
    return [case(f"{name}/close", {"closing": "38th", "pPr": extra, "jc": jc}, close),
            case(f"{name}/open", {"opening": "37th", "pPr": extra, "jc": jc}, opening),
            case(f"{name}/latin", {"latin": "at the edge", "pPr": extra, "jc": jc}, latin)]


K33 = KO[:33]
WRAP0 = '<w:wordWrap w:val="0"/>'
HANG1 = '<w:overflowPunct w:val="1"/>'
KIN0 = '<w:kinsoku w:val="0"/>'


def family2():
    """Second matrix: every candidate for Word's Korean kinsoku lists with Hangul broken at any character (`w:wordWrap` off),
    hanging punctuation and kinsoku turned off there, digits, and punctuation at the end of a spaced Hangul word that runs past
    the line (right indent 66 twips: a 448.0 pt line, 35 Hangul, a space and 2 Hangul take 447)."""
    out = [case("wrap0/close2", {"closing": "38th", "pPr": WRAP0}, "".join(p(K37 + c + NEXT, WRAP0) for c in CLOSE2[:20])),
           case("wrap0/close3", {"closing": "38th", "pPr": WRAP0}, "".join(p(K37 + c + NEXT, WRAP0) for c in CLOSE2[20:] + CLOSE3)),
           case("wrap0/open2", {"opening": "37th", "pPr": WRAP0}, "".join(p(K36 + c + NEXT, WRAP0) for c in OPEN2)),
           case("wrap0/open3", {"opening": "37th", "pPr": WRAP0}, "".join(p(K36 + c + NEXT, WRAP0) for c in OPEN3)),
           case("wrap0/digits", {"digits": "at the edge", "pPr": WRAP0},
                p(K33 + "1234567890" + NEXT, WRAP0) + p(K35 + " 12345" + NEXT, WRAP0) + p(K36 + "12,345" + NEXT, WRAP0))]
    for name, extra in [("wrap0hang", WRAP0 + HANG1), ("wrap0kin0", WRAP0 + KIN0)]:
        out.append(case(f"{name}/close", {"closing": "38th", "pPr": extra}, "".join(p(K37 + c + NEXT, extra) for c in CLOSE)))
        out.append(case(f"{name}/open", {"opening": "37th", "pPr": extra}, "".join(p(K36 + c + NEXT, extra) for c in OPEN)))
    for name, extra in [("default", ""), ("hang1", HANG1), ("hang0", '<w:overflowPunct w:val="0"/>'), ("wrap0", WRAP0),
                        ("wrap0hang", WRAP0 + HANG1)]:
        out.append(case(f"word/{name}", {"word": "at the edge", "pPr": extra, "right": 66},
                        "".join(p(K35 + " " + w + " " + NEXT, extra, right=66) for w in WORD)))
    # The lists by language: the same with Japanese and Simplified Chinese as the East Asian language, and kana in place of Hangul.
    for lang in ["ja-JP", "zh-CN"]:
        for name, extra in [(lang, WRAP0), (lang + "/wrap1", "")]:
            out.append(case(f"lang/{name}/close", {"closing": "38th", "pPr": extra, "lang": lang},
                            "".join(p(K37 + c + NEXT, extra) for c in LANG_CLOSE)))
            out.append(case(f"lang/{name}/kana", {"closing": "38th", "pPr": extra, "lang": lang, "kana": True},
                            "".join(p(KANA37 + c + NEXT, extra) for c in LANG_CLOSE)))
    out.append(case("lang/ko-KR/kana", {"closing": "38th", "pPr": "", "kana": True}, "".join(p(KANA37 + c + NEXT) for c in LANG_CLOSE)))
    for name, extra in [("hanja", ""), ("hanja-wrap0", WRAP0)]:
        out.append(case(f"lang/ko-KR/{name}", {"closing": "38th", "pPr": extra, "hanja": True},
                        "".join(p(HANJA37 + c + NEXT, extra) for c in LANG_CLOSE)))
    out.append(case("lang/ko-KR/hanja-spaced", {"hanja": "spaced", "pPr": ""}, "".join(p(HANJA_SPACED + c, "") for c in ["", "。"])))
    return out


def family3():
    """Third matrix: a document without an East Asian language, and a run's own East Asian language."""
    out = []
    for name, extra, head in [("wrap0", WRAP0, K37), ("hanja", "", HANJA37), ("kana", "", KANA37)]:
        out.append(case(f"lang/none/{name}", {"closing": "38th", "pPr": extra, "lang": "none"},
                        "".join(p(head + c + NEXT, extra) for c in LANG_CLOSE)))
    for name, lang, run_lang, extra, head in [("run-ja/kana", None, "ja-JP", "", KANA37), ("run-ja/wrap0", None, "ja-JP", WRAP0, K37),
                                              ("run-ko/kana", "ja-JP", "ko-KR", "", KANA37)]:
        params = {"closing": "38th", "pPr": extra, "run_lang": run_lang} | ({"lang": lang} if lang else {})
        out.append(case(f"lang/{name}", params, "".join(p(head + c + NEXT, extra, run_lang=run_lang) for c in LANG_CLOSE)))
    return out


def family4():
    """Fourth matrix (word-distribute-model.md U4, kinsoku in stories): in a header, a footnote, a text box (72, 300, 300 x 150 pt)
    and a table cell (4000 twips), a distributed one-line paragraph and a `w:wordWrap="0"` paragraph of Hangul whose next
    character, a full-width closing bracket, runs past the line (37, 37, 23 and 15 Hangul)."""
    dis = p("가나 abc 다", jc="distribute")
    kin = lambda n: p(KO[:n] + "」" + NEXT, WRAP0)  # noqa: E731
    ref = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
    body = p("본문 가나다")
    return [
        case("story/header", {"story": "header"}, body, header=dis + kin(37)),
        case("story/footnote", {"story": "footnote"}, D.para(E.r("본문", latin="tnr", east="bat") + ref), footnote=dis + kin(37)),
        case("story/textbox", {"story": "textbox"}, D.para(E.r("가", latin="tnr", east="bat") + L.text_box8(dis + kin(23), 72, 300, 300, 150)) + body),
        case("story/table", {"story": "table"}, D.table([dis, kin(15)]) + body),
    ]


def family5():
    """Fifth matrix (word-kinsoku-model.md U3): custom kinsoku lists in the settings (`w:noLineBreaksBefore`,
    `w:noLineBreaksAfter`, by language) and `w:strictFirstAndLastChars`, on lines broken at any character (`w:wordWrap="0"`): a
    candidate as the 38th character (no line start) or the 37th (no line end). A custom list that leaves out characters of the
    standard list and adds others; a custom list of another language; Japanese strict level."""
    close = [")", "」", ".", "%", "。", "、", "나"]
    opening = ["(", "「", "$", "、", "나"]
    def tail(before=None, after=None, strict=False):
        out = '<w:strictFirstAndLastChars/>' if strict else ""
        if after:
            out += f'<w:noLineBreaksAfter w:lang="{after[0]}" w:val="{L.escape(after[1])}"/>'
        if before:
            out += f'<w:noLineBreaksBefore w:lang="{before[0]}" w:val="{L.escape(before[1])}"/>'
        return out
    ko_close = "".join(p(K37 + c + NEXT, WRAP0) for c in close)
    ko_open = "".join(p(K36 + c + NEXT, WRAP0) for c in opening)
    ja_close = "".join(p(KANA37 + c + NEXT) for c in close + ["ぁ", "ー"])
    ja_open = "".join(p(KANA37[:36] + c + NEXT) for c in opening)
    custom = (("ko-KR", ")。나"), ("ko-KR", "(、나"))
    return [
        case("custom/ko/close", {"before": "ko-KR )。나"}, ko_close, settings_tail=tail(before=custom[0])),
        case("custom/ko/open", {"after": "ko-KR (、나"}, ko_open, settings_tail=tail(after=custom[1])),
        case("custom/ja-list/close", {"before": "ja-JP )。나"}, ko_close, settings_tail=tail(before=("ja-JP", ")。나"))),
        case("custom/ja/close", {"before": "ja-JP )。나", "lang": "ja-JP"}, ja_close, settings_tail=tail(before=("ja-JP", ")。나"))),
        case("custom/ja/open", {"after": "ja-JP (、나", "lang": "ja-JP"}, ja_open, settings_tail=tail(after=("ja-JP", "(、나"))),
        case("custom/ja/strict", {"strict": True, "lang": "ja-JP"}, ja_close, settings_tail=tail(strict=True)),
        case("custom/ja/standard", {"lang": "ja-JP"}, ja_close),
    ]


# Candidates for Word's Japanese and Chinese kinsoku lists (word-kinsoku-model.md U2): every character of the product's lists and
# more punctuation, small kana and iteration marks.
FULL_START = '!%),.:;?]}¢°·»ˇˉ‐–―‖’”‥…‰′″›‼⁇⁈⁉℃∶、。〃々〉》」』】〕〗〜〞〟〻ぁぃぅぇぉっゃゅょゎゕゖ゛゜ゝゞ゠ァィゥェォッャュョヮヵヶ・ーヽヾㇰㇱㇲㇳㇴㇵㇶㇷㇸㇹㇺㇻㇼㇽㇾㇿ︶︺︾﹀﹄﹚﹜﹞！＂％＇），．：；？］｀｜｝～｡｣､･ｧｨｩｪｫｬｭｮｯｰﾞﾟ￠'
FULL_END = '#$([\\{£¥§«·‘“‹№〈《「『【〔〖〝﹙﹛﹝＃＄（．＠［｛｢￡￥￦'


def family6():
    """Sixth matrix (word-kinsoku-model.md U2): Word's whole Japanese (standard and strict) and Chinese (Simplified, Traditional)
    lists. Each candidate after 37 kana (Japanese) or Han (Chinese) as the 38th character (no line start), or after 36 as the 37th
    (no line end), followed by kana or Han; 20 candidates a case."""
    out = []
    han = ("漢字文化圈中國首都北京上海" * 4)[:37]
    for key, lang, base, follow, tail in (("ja", "ja-JP", KANA37, "あいうえ", ""), ("jas", "ja-JP", KANA37, "あいうえ", "<w:strictFirstAndLastChars/>"),
                                          ("zh", "zh-CN", han, "漢字文化", ""), ("tw", "zh-TW", han, "漢字文化", "")):
        for k in range(0, len(FULL_START), 20):
            chunk = FULL_START[k:k + 20]
            out.append(case(f"full/{key}/start{k // 20}", {"lang": lang, "strict": bool(tail), "no_start": chunk},
                            "".join(p(base + c + follow) for c in chunk), settings_tail=tail))
        for k in range(0, len(FULL_END), 20):
            chunk = FULL_END[k:k + 20]
            out.append(case(f"full/{key}/end{k // 20}", {"lang": lang, "strict": bool(tail), "no_end": chunk},
                            "".join(p(base[:36] + c + follow) for c in chunk), settings_tail=tail))
    # Second pass for Chinese: vertical and small forms, dashes and bullets that the lists above do not hold.
    extra_start = "︰︱︲︳︴︵︷︸︹︻︼︽︿﹁﹂﹃﹐﹑﹒﹔﹕﹖﹗–—•‧〜〰〙〛〟"
    extra_end = "︵︷︹︻︽︿﹁﹃﹏〘〚〖〝｢‚„"
    for key, lang in (("zh", "zh-CN"), ("tw", "zh-TW")):
        for k in range(0, len(extra_start), 20):
            chunk = extra_start[k:k + 20]
            out.append(case(f"full/{key}/xstart{k // 20}", {"lang": lang, "strict": False, "no_start": chunk},
                            "".join(p(han + c + "漢字文化") for c in chunk)))
        out.append(case(f"full/{key}/xend0", {"lang": lang, "strict": False, "no_end": extra_end},
                        "".join(p(han[:36] + c + "漢字文化") for c in extra_end)))
    return out


def family7():
    """Seventh matrix (word-kinsoku-model.md U5): characters that extend the grapheme before them (half-width voiced and
    semi-voiced marks U+FF9E, U+FF9F, combining kana marks U+3099, U+309A, combining acute U+0301, variation selector U+FE00) as the
    38th character after 37 Hangul, kana or Han, then the next characters."""
    out = []
    marks = "\uff9e\uff9f\u3099\u309a\u0301\ufe00"
    han = ("漢字文化圈中國首都北京上海" * 4)[:37]
    for key, lang, base, follow in (("ko", "ko-KR", K37, NEXT), ("ja", "ja-JP", KANA37, "あいうえ"), ("zh", "zh-CN", han, "漢字文化"),
                                    ("tw", "zh-TW", han, "漢字文化")):
        out.append(case(f"ext/{key}", {"lang": lang, "marks": marks}, "".join(p(base + c + follow) for c in marks)))
    return out


def all_cases():
    return (family("default") + family("nohang", '<w:overflowPunct w:val="0"/>') + family("nokinsoku", KIN0)
            + family("nowrap", WRAP0) + family("both", jc="both") + family2() + family3() + family4() + family5() + family6() + family7())


def set_generator(out):
    with open(out, encoding="utf-8") as f:
        lines = f.read().split("\n")
    lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/kinsoku_cases.py measure", 1)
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
