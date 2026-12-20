# -*- coding: utf-8 -*-
"""Word 16 oracle: the space next to East Asian text under `w:balanceSingleByteDoubleByteWidth` (docs/office/word-balance-model.md).

Korean Word writes `w:compat/w:balanceSingleByteDoubleByteWidth` into every new document (word-layout-model.md). With it a space
that touches East Asian text is half the font size wide instead of the Latin font's space. Every case is one DOCX, A4, margins
1 in, compatibility mode 15, no document grid unless the case names one, TNR 12 / Batang runs; each is written twice, with the
setting (`.../on`) and without it (`.../off`).

    python -I tests/word-oracle/balance_cases.py build DIR
    python -I tests/word-oracle/balance_cases.py measure DIR OUT.jsonl
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import docgrid_cases as D  # noqa: E402
import ealine_cases as E  # noqa: E402
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

BALANCE = "<w:balanceSingleByteDoubleByteWidth/>"
KO = "가나다라마바사아자차카타파하"


def p(text, latin="tnr", east="bat", size=12, **kw):
    return D.para(E.r(text, latin=latin, east=east, size=size), **kw)


def runs(*parts, extra=""):
    """One paragraph of several runs: (text, latin, east, size) each."""
    return D.para("".join(E.r(t, latin=la, east=ea, size=sz) for t, la, ea, sz in parts), extra=extra)


def pair(cid, params, body, doc_grid="", compat_extra=BALANCE, mode=15, jc=None):
    """The case with the setting (`/on`, `compat_extra` in `w:compat`) and without it (`/off`)."""
    out = []
    for state, extra in (("on", compat_extra), ("off", "")):
        c = L.case8(f"bal/{cid}/{state}", "BAL", dict(params, balance=state), T.B001 + body + T.AFTER, chars=True)
        c["styles_xml"] = D.styles()
        c["doc_grid"] = doc_grid
        c["compat_extra"] = extra
        if mode != 15:
            c["settings_compat"] = mode
        out.append(c)
    return out


def fam_neighbor():
    """The character before and after the space: Hangul, kana, Han, CJK and fullwidth punctuation, fullwidth letters and digits,
    jamo, the ideographic space; ASCII punctuation and digits, Latin, Greek and Cyrillic letters."""
    marks = ["가", "あ", "ア", "漢", "，", "。", "」", "Ａ", "１", "ㄱ", "ｱ", ",", "1", "a", "α", "д", "(", "-"]
    body = "".join(p(f"{m} abc") + p(f"abc {m}") for m in marks)
    return pair("neighbor", {"marks": "".join(marks), "texts": "m+' abc', 'abc '+m"}, body)


def fam_spaces():
    """Runs of spaces and other space characters between Hangul and Latin text."""
    texts = ["가  abc", "가   abc", "abc  가", "가 abc", "가　abc", "가 abc", "가 abc", "가 abc def ghi 다",
             "가 a b c 다", "가abc 다", "가 abc다", "a 가 b 나 c"]
    return pair("spaces", {"texts": texts}, "".join(p(t) for t in texts))


def fam_run_split():
    """The space in a run of its own, in the Latin or the Hangul run, at another size or in another font than its neighbours."""
    body = (runs(("가", "tnr", "bat", 12), (" ", "tnr", "bat", 12), ("abc", "tnr", "bat", 12))
            + runs(("가 ", "tnr", "bat", 12), ("abc", "tnr", "bat", 12))
            + runs(("가", "tnr", "bat", 12), (" abc", "tnr", "bat", 12))
            + runs(("가", "tnr", "bat", 12), (" ", "tnr", "bat", 20), ("abc", "tnr", "bat", 12))
            + runs(("가", "tnr", "bat", 20), (" ", "tnr", "bat", 12), ("abc", "tnr", "bat", 12))
            + runs(("가", "tnr", "bat", 12), (" ", "cal", "mal", 12), ("abc", "tnr", "bat", 12))
            + runs(("가", "tnr", "bat", 12), (" abc", "cal", "mal", 16)))
    return pair("runsplit", {"runs": "own run, in Latin run, in Hangul run, space 20 pt, Hangul 20 pt, space Calibri/Malgun, Latin run 16 pt"}, body)


def fam_size():
    sizes = (8, 9, 10, 10.5, 11, 12, 14, 16, 20, 28, 36)
    return pair("size", {"sizes": list(sizes)}, "".join(p("가 abc 다", size=s) for s in sizes))


def fam_font():
    combos = (("tnr", "bat"), ("tnr", "mal"), ("cal", "mal"), ("ari", "gul"), ("cam", "dot"), ("tnr", "msg"), ("tnr", "sim"),
              ("tnr", "yahei"), ("cal", "cal"), ("mal", "mal"))
    return pair("font", {"combos": [list(c) for c in combos]}, "".join(p("가 abc 漢 def あ", latin=la, east=ea) for la, ea in combos))


def fam_lang():
    """The run's language (`w:lang`) and hint (`w:hint="eastAsia"`)."""
    def lang(text, val, ea, hint=None):
        rpr = E.rpr("tnr", "bat", 12, hint=hint).replace("</w:rPr>", f'<w:lang w:val="{val}" w:eastAsia="{ea}"/></w:rPr>')
        return D.para(f"<w:r>{rpr}<w:t xml:space=\"preserve\">{text}</w:t></w:r>")
    body = (lang("가 abc", "en-US", "ko-KR") + lang("가 abc", "en-US", "ja-JP") + lang("가 abc", "en-US", "zh-CN")
            + lang("가 abc", "ko-KR", "ko-KR") + lang("abc def", "en-US", "ko-KR", "eastAsia") + lang("가 abc", "en-US", "ko-KR", "eastAsia"))
    return pair("lang", {"langs": "en/ko, en/ja, en/zh, ko/ko, hint eastAsia Latin, hint eastAsia"}, body)


def fam_autospace():
    off = '<w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/>'
    body = p("가 abc 다") + p("가abc다") + p("가 abc 다", extra=off) + p("가abc다", extra=off) + p("가 123 다") + p("가 123 다", extra=off)
    return pair("autospace", {"autoSpace": "on, on, off, off, digits on, digits off"}, body)


def fam_justify():
    """Justified and distributed lines whose spaces touch Hangul (the line breaks move with the wider space)."""
    words = " ".join(["가나 abc"] * 30)
    both = D.para(E.r(words), extra='<w:jc w:val="both"/>')
    dist = D.para(E.r(words), extra='<w:jc w:val="distribute"/>')
    left = D.para(E.r(words))
    return pair("justify", {"text": "'가나 abc' x 30", "jc": "left, both, distribute"}, left + both + dist)


def fam_grid():
    body = p("가 abc 다") + p("가나 abc def 다라") + p(KO * 3 + " abcdefghij klmnopqrst uvwxyz")
    return (pair("grid/lines", {"grid": "lines 360"}, body, D.grid("lines", 360, 0))
            + pair("grid/chars0", {"grid": "snapToChars 360 charSpace 0"}, body, D.grid("snapToChars", 360, 0))
            + pair("grid/chars2048", {"grid": "snapToChars 360 charSpace 2048"}, body, D.grid("snapToChars", 360, 2048)))


def fam_compat():
    body = p("가 abc 다") + p("가나 abc def 다라")
    return (pair("compat/14", {"compat": 14}, body, mode=14) + pair("compat/12", {"compat": 12}, body, mode=12)
            + pair("val0", {"value": 'w:val="0"'}, body, compat_extra='<w:balanceSingleByteDoubleByteWidth w:val="0"/>'))


def all_cases():
    return (fam_neighbor() + fam_spaces() + fam_run_split() + fam_size() + fam_font() + fam_lang() + fam_autospace() + fam_justify()
            + fam_grid() + fam_compat())


def write(path, c):
    D.write(path, c)
    if not c.get("compat_extra"):
        return
    tmp = path + ".tmp"
    with zipfile.ZipFile(path) as src, zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as dst:
        for item in src.infolist():
            data = src.read(item.filename)
            if item.filename == "word/settings.xml":
                assert b"<w:compat>" in data
                data = data.replace(b"<w:compat>", b"<w:compat>" + c["compat_extra"].encode(), 1)
            dst.writestr(item, data)
    os.replace(tmp, path)


def set_generator(out):
    with open(out, encoding="utf-8") as f:
        lines = f.read().split("\n")
    lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/balance_cases.py measure", 1)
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
