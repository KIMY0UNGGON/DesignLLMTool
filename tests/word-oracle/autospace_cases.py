# -*- coding: utf-8 -*-
"""Word 16 East Asian / Latin spacing matrix (docs/office/word-autospace-model.md): the space Word adds between Hangul (and other
East Asian text) and Latin letters (w:autoSpaceDE) or digits (w:autoSpaceDN); its amount by font and size, the characters on each
side, punctuation, run boundaries, the switches and their inheritance, w:lang, character spacing, justified and wrapped lines.

    python -I tests/word-oracle/autospace_cases.py build DIR
    python -I tests/word-oracle/autospace_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX (A4, margins 1 in, compatibility mode 15): `B001 before` (8 pt after), the test paragraph(s), `AFTER line`.
The PDF is read as tab_cases.py reads it: words with x (`lines`) and every character of page 1 with its origin and advance (`chars`);
the gap between two origins is the advance Word used, the added space included.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

FACES = {"tnr": "Times New Roman", "mal": "Malgun Gothic", "bat": "Batang", "cal": "Calibri", "ari": "Arial", "cam": "Cambria",
         "cou": "Courier New", "geo": "Georgia", "gul": "Gulim", "msm": "MS Mincho", "sim": "SimSun"}
# One transition per word; spaces keep the words apart.
DE = "가A A가 가a a가 한글Word Word한글 가é é가 가Ω Ω가 가Ж Ж가 가A가"
DN = "가1 1가 가12 12가 가1가 1가1 가A1 1A가"
PUNCT = "가( )가 가. 가, 가! 가% %가 가$ $가 가- -가 가/ /가 가& 가@ 가# 가: 가\" \"가"
CJK = "漢A A漢 あA Aあ 漢1 가漢 가Ａ Ａ가 ㄱA Aㄱ"
LINES = (DE, DN, PUNCT, CJK)


def rfonts(latin, east):
    a, e = FACES[latin], FACES[east]
    return f'<w:rFonts w:ascii="{a}" w:hAnsi="{a}" w:eastAsia="{e}" w:cs="{a}"/>'


def rpr(latin="tnr", east="mal", size=12, spacing=None, kern=None, b=False, lang=None):
    """A w:rPr in schema order: fonts, w:b, w:spacing (twips), w:kern (half-points), w:sz, w:szCs, w:lang (eastAsia)."""
    return ("<w:rPr>" + rfonts(latin, east) + ("<w:b/>" if b else "")
            + (f'<w:spacing w:val="{spacing}"/>' if spacing is not None else "") + (f'<w:kern w:val="{kern}"/>' if kern is not None else "")
            + f'<w:sz w:val="{L.half(size)}"/><w:szCs w:val="{L.half(size)}"/>'
            + (f'<w:lang w:eastAsia="{lang}"/>' if lang else "") + "</w:rPr>")


def r(text, **kw):
    return f'<w:r>{rpr(**kw)}<w:t xml:space="preserve">{L.escape(text)}</w:t></w:r>'


def para(body, de=None, dn=None, jc=None, style=None):
    """A paragraph: w:pStyle, w:autoSpaceDE / w:autoSpaceDN (None: absent), single spacing without space, w:jc, a TNR 12 mark."""
    ppr = ((f'<w:pStyle w:val="{style}"/>' if style else "")
           + (f'<w:autoSpaceDE w:val="{de}"/>' if de is not None else "") + (f'<w:autoSpaceDN w:val="{dn}"/>' if dn is not None else "")
           + '<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>' + (f'<w:jc w:val="{jc}"/>' if jc else "") + L.mark8())
    return f"<w:p><w:pPr>{ppr}</w:pPr>{body}</w:p>"


def styles(ppr_default="", extra="", lang='<w:lang w:val="en-US" w:eastAsia="ko-KR"/>'):
    """styles.xml: TNR / Malgun 12 defaults, `lang`, `ppr_default` in w:pPrDefault (before w:spacing), `extra` styles."""
    return (L.XML_HEAD + f'<w:styles {L.W_NS}><w:docDefaults><w:rPrDefault><w:rPr>{rfonts("tnr", "mal")}<w:sz w:val="24"/>'
            f'<w:szCs w:val="24"/>{lang}</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>{ppr_default}<w:spacing w:before="0" w:after="0" '
            'w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" '
            'w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name '
            'w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" '
            'w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
            + extra + "</w:styles>")


def case(cid, params, test, **extra):
    c = L.case8(f"asp/{cid}", "ASP", params, T.B001 + test + T.AFTER, chars=True)
    c.setdefault("styles_xml", styles())
    c.update(extra)
    return c


def lines(de=None, dn=None, texts=LINES, **kw):
    return "".join(para(r(t, **kw), de, dn) for t in texts)


def fam_amount():
    """The four lines (absent switches: Word's default) in Malgun Gothic alone, in TNR with Malgun for East Asian text, in Batang,
    at 10, 12 and 20 pt."""
    out = []
    for size in (10, 12, 20):
        out.append(case(f"amt/mal{size}", {"latin": "mal", "east": "mal", "size": size}, lines(latin="mal", east="mal", size=size)))
        out.append(case(f"amt/mix{size}", {"latin": "tnr", "east": "mal", "size": size}, lines(size=size)))
    out.append(case("amt/bat12", {"latin": "bat", "east": "bat", "size": 12}, lines(latin="bat", east="bat")))
    out.append(case("amt/cal_bat12", {"latin": "cal", "east": "bat", "size": 12}, lines(latin="cal", east="bat")))
    return out


def fam_switch():
    """w:autoSpaceDE and w:autoSpaceDN 0 and 1 on the paragraph, in w:pPrDefault and in a paragraph style (with a direct override)."""
    out = []
    for de, dn in ((0, None), (None, 0), (0, 0), (1, 1)):
        out.append(case(f"sw/de{de}_dn{dn}", {"de": de, "dn": dn}, lines(de, dn, texts=(DE, DN))))
    out.append(case("sw/default_de0_dn0", {"pPrDefault": "de0 dn0"}, lines(texts=(DE, DN)),
                    styles_xml=styles('<w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/>')))
    st = ('<w:style w:type="paragraph" w:customStyle="1" w:styleId="NoSp"><w:name w:val="NoSp"/><w:basedOn w:val="Normal"/><w:pPr>'
          '<w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/></w:pPr></w:style>')
    body = "".join(f'<w:p><w:pPr><w:pStyle w:val="NoSp"/><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{L.mark8()}'
                   f"</w:pPr>{r(t)}</w:p>" for t in (DE, DN))
    out.append(case("sw/pstyle0", {"pStyle": "de0 dn0"}, body, styles_xml=styles(extra=st)))
    body = "".join(para(r(t), 1, 1, style="NoSp") for t in (DE, DN))
    out.append(case("sw/pstyle0_direct1", {"pStyle": "de0 dn0", "de": 1, "dn": 1}, body, styles_xml=styles(extra=st)))
    return out


def fam_runs():
    """Transitions over a run boundary: the same properties, another size on either side, bold Latin, Latin in Malgun."""
    out = []
    pairs = [("가", "A"), ("A", "가"), ("가", "1"), ("1", "가"), ("한", "Wo"), ("Wo", "한")]
    for name, a, b in (("same", {}, {}), ("size_a20", {"size": 20}, {}), ("size_b20", {}, {"size": 20}), ("bold_b", {}, {"b": True}),
                       ("mal_b", {}, {"latin": "mal"})):
        body = "".join(r(x, **a) + r(y + " ", **b) for x, y in pairs)
        out.append(case(f"runs/{name}", {"split": name}, para(body)))
    return out


def fam_lang():
    """w:lang eastAsia ja-JP and zh-CN on the run; a document whose default has no w:eastAsia language."""
    out = []
    for lang in ("ja-JP", "zh-CN"):
        out.append(case(f"lang/{lang}", {"lang": lang}, lines(texts=(DE, DN, CJK), lang=lang)))
    out.append(case("lang/default_en", {"lang_default": "en-US only"}, lines(texts=(DE, DN, CJK)),
                    styles_xml=styles(lang='<w:lang w:val="en-US"/>')))
    return out


def fam_spacing():
    """With w:spacing 20 twips, and with w:kern 2."""
    return [case("sp/20", {"spacing": 20}, lines(texts=(DE, DN), spacing=20)),
            case("sp/k2", {"kern": 2}, lines(texts=(DE, DN), kern=2))]


def fam_line():
    """Justified, centred and right-aligned lines with transitions; a line of transitions without spaces that wraps."""
    out = []
    long = "한글과 English가 섞인 문장 Word에서 간격을 재는 시험 2026년 12월 18일 측정 abc가나 다라ef 마바1 2사아 " * 2
    for jc in ("both", "center", "right"):
        out.append(case(f"jc/{jc}", {"jc": jc}, para(r(long), jc=jc)))
    out.append(case("wrap/nospace", {"text": "가A x 40"}, para(r("가A" * 40))))
    out.append(case("wrap/nospace_jc", {"text": "가A x 40", "jc": "both"}, para(r("가A" * 40), jc="both")))
    out.append(case("wrap/word", {"text": "가나다 Latin..."}, para(r(("가나다라마바사아자차" + "Latinword" ) * 6))))
    return out


def fam_compat():
    """Compatibility mode 14 (Word 2010) and 11 (Word 2003) with the four lines."""
    out = []
    for mode in (14, 11):
        c = case(f"compat/{mode}", {"compat": mode}, lines())
        c["settings_compat"] = mode
        out.append(c)
    return out


def fam_font():
    """The font on the left of a transition: Latin text in Arial, Cambria, Courier New, Georgia (average widths 0.44 to 0.62 em) and in
    the East Asian fonts Gulim, MS Mincho (GDI average 0.44 em) and SimSun with Malgun East Asian text; East Asian text in Gulim, MS
    Mincho and SimSun with TNR Latin text."""
    out = []
    for face in ("ari", "cam", "cou", "geo", "gul", "msm", "sim"):
        out.append(case(f"font/L_{face}", {"latin": face, "east": "mal"}, lines(texts=(DE, DN), latin=face)))
    for face in ("gul", "msm", "sim"):
        out.append(case(f"font/E_{face}", {"latin": "tnr", "east": face}, lines(texts=(DE, DN), east=face)))
    return out


def fam_edge():
    """Where a right-aligned or centred line ends: one line ending in Hangul, in Latin, Hangul alone (Malgun, Batang), Latin alone."""
    out = []
    for name, text, kw in (("ko_mix", "한글과 English 가나다", {}), ("la_mix", "한글과 English abc", {}), ("ko_mal", "가나다라 마바사",
                           {"latin": "mal"}), ("ko_bat", "가나다라 마바사", {"latin": "bat", "east": "bat"}), ("la_tnr", "abc def ghi", {}),
                           ("ko_A", "가나다라 마바사A", {})):
        out.append(case(f"edge/right_{name}", {"jc": "right", "text": text}, para(r(text, **kw), jc="right")))
    out.append(case("edge/center_ko_mix", {"jc": "center"}, para(r("한글과 English 가나다"), jc="center")))
    return out


SHORT = "가A A가 가a 가1 1가"
REF = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'


def fam_mark():
    """Second measurement (§7): a raised or lowered run between Hangul and Latin: superscript, subscript, w:position 6 pt
    (half-points 12), digits and Latin; a run superscript throughout; a footnote reference between Hangul, and between Latin and Hangul."""
    def between(before_sz="", in_rpr=""):
        tagged = lambda t: r(t).replace("<w:sz ", before_sz + "<w:sz ", 1).replace("</w:rPr>", in_rpr + "</w:rPr>", 1)  # noqa: E731
        return para("".join(r(a) + tagged(m) + r(b + " ") for a, m, b in (("가", "12", "가"), ("가", "AB", "가"), ("A", "가", "A"))))
    sup, low = '<w:vertAlign w:val="superscript"/>', '<w:vertAlign w:val="subscript"/>'
    return [
        case("mark/sup", {"middle": "superscript"}, between(in_rpr=sup)),
        case("mark/sub", {"middle": "subscript"}, between(in_rpr=low)),
        case("mark/pos", {"middle": "position 12"}, between(before_sz='<w:position w:val="12"/>')),
        case("mark/sup_all", {"run": "superscript"}, para(r(SHORT).replace("</w:rPr>", sup + "</w:rPr>", 1))),
        case("mark/ref_ko", {"footnote": "between Hangul"}, para(r("가나") + REF + r("다라")), footnote=para(r("각주"))),
        case("mark/ref_la", {"footnote": "between Latin and Hangul"}, para(r("ab") + REF + r("가나")), footnote=para(r("각주"))),
    ]


def fam_story():
    """The switches in other stories: a paragraph without them, one with w:autoSpaceDE 0, one with w:autoSpaceDN 0, in a header, a
    footnote, a text box (72, 300, 300 x 150 pt) and a table cell (4000 twips)."""
    body = para(r(SHORT)) + para(r(SHORT), de=0) + para(r(SHORT), dn=0)
    cell = '<w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr>{}</w:tc>'
    table = ('<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/>'
             f'</w:tblGrid><w:tr>{cell.format(body)}</w:tr></w:tbl>')
    return [
        case("story/header", {"story": "header"}, para(r("본문")), header=body),
        case("story/footnote", {"story": "footnote"}, para(r("본문") + REF), footnote=body),
        case("story/textbox", {"story": "textbox"}, para(r("가") + L.text_box8(body, 72, 300, 300, 150))),
        case("story/table", {"story": "table"}, table + para(r("본문"))),
    ]


# story-props U4: the order of footnotes at the page bottom when custom mark and numbered notes mix. Each entry: the references in
# body order, (kind, id) with kind "n" numbered or "c" custom mark `*`. Note `k`'s text is `각주k`; the footnote part holds the notes in
# id order.
ORDERS = (("order_ncn", (("n", 1), ("c", 2), ("n", 3))), ("order_cnn", (("c", 1), ("n", 2), ("n", 3))),
          ("order_nnc", (("n", 1), ("n", 2), ("c", 3))), ("order_c3nn", (("c", 3), ("n", 1), ("n", 2))),
          ("order_cc", (("c", 1), ("c", 2))), ("order_n2c1", (("n", 2), ("c", 1))), ("order_nn21", (("n", 2), ("n", 1))),
          ("order_c2c1", (("c", 2), ("c", 1))), ("order_cncn", (("c", 1), ("n", 2), ("c", 3), ("n", 4))),
          ("order_ccn", (("c", 1), ("c", 2), ("n", 3))))


def order_case(name, refs):
    sup = '<w:vertAlign w:val="superscript"/>'
    body = r("가")
    for kind, k in refs:
        if kind == "n":
            body += f'<w:r><w:rPr>{sup}</w:rPr><w:footnoteReference w:id="{k}"/></w:r>'
        else:
            body += f'<w:r><w:footnoteReference w:customMarkFollows="1" w:id="{k}"/></w:r>' + r("*").replace("</w:rPr>", sup + "</w:rPr>", 1)
        body += r("나")
    kinds = dict((k, kind) for kind, k in refs)
    numref = f'<w:r><w:rPr>{sup}</w:rPr><w:footnoteRef/></w:r>'
    notes = []
    for k in sorted(kinds):
        notes.append(para((numref if kinds[k] == "n" else r("*")) + r(f"각주{k}")))
    pieces = [notes[0]]
    for i, k in enumerate(sorted(kinds)[1:], 1):
        pieces.append(f'</w:footnote><w:footnote w:id="{k}">' + notes[i])
    return case(f"mark/{name}", {"footnote": "order", "refs": [f"{kind}{k}" for kind, k in refs]}, para(body), footnote="".join(pieces))


def fam_between():
    """Third measurement (word-story-props-model.md U2, U3): Hangul and Latin with something between them: an empty bookmark, a
    hidden run, a simple and a complex field (PAGE gives 1; QUOTE its text); a footnote reference with a custom mark
    (w:customMarkFollows) of Latin or Hangul text, plain or superscript; a reference styled by FootnoteReference alone."""
    hid = lambda t: r(t).replace("</w:rPr>", "<w:vanish/></w:rPr>", 1)  # noqa: E731
    bm = lambda k: f'<w:bookmarkStart w:id="{k}" w:name="b{k}"/><w:bookmarkEnd w:id="{k}"/>'  # noqa: E731
    simple = lambda instr, result: f'<w:fldSimple w:instr="{L.escape(instr, {chr(34): "&quot;"})}">{r(result)}</w:fldSimple>'  # noqa: E731
    fld = lambda kind: f'<w:r>{rpr()}<w:fldChar w:fldCharType="{kind}"/></w:r>'  # noqa: E731
    complex_ = lambda instr, result: (fld("begin") + f'<w:r>{rpr()}<w:instrText xml:space="preserve">{L.escape(instr)}</w:instrText></w:r>'
                                      + fld("separate") + r(result) + fld("end"))
    tri = lambda items: para("".join(r(a) + m + r(b + " ") for a, m, b in items))  # noqa: E731
    sup = '<w:vertAlign w:val="superscript"/>'
    custom = lambda mark, rpr_in="": ('<w:r><w:footnoteReference w:customMarkFollows="1" w:id="1"/></w:r>'  # noqa: E731
                                      + r(mark).replace("</w:rPr>", rpr_in + "</w:rPr>", 1))
    ref_style = '<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
    note = para(r("각주"))
    numbered = lambda k: f'<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="{k}"/></w:r>'  # noqa: E731
    numref = '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>'
    custom_id = lambda mark, k: (f'<w:r><w:footnoteReference w:customMarkFollows="1" w:id="{k}"/></w:r>'  # noqa: E731
                                 + r(mark).replace("</w:rPr>", sup + "</w:rPr>", 1))
    style = ('<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:rPr>'
             '<w:vertAlign w:val="superscript"/></w:rPr></w:style>')
    return [
        case("between/bookmark", {"middle": "empty bookmark"}, tri([("가", bm(0), "A"), ("A", bm(1), "가"), ("가", bm(2), "1")])),
        case("between/hidden", {"middle": "hidden run"}, tri([("가", hid("가"), "A"), ("A", hid("가"), "A"), ("가", hid("AB"), "가")])),
        case("between/fld_simple", {"middle": "w:fldSimple"},
             tri([("가", simple(" PAGE ", "1"), "가"), ("가", simple(' QUOTE "AB" ', "AB"), "가"), ("A", simple(' QUOTE "가" ', "가"), "A")])),
        case("between/fld", {"middle": "w:fldChar"},
             tri([("가", complex_(" PAGE ", "1"), "가"), ("가", complex_(' QUOTE "AB" ', "AB"), "가"), ("A", complex_(' QUOTE "가" ', "가"), "A")])),
        case("mark/custom_la", {"footnote": "custom mark a"}, para(r("가나") + custom("a") + r("다라")), footnote=note),
        case("mark/custom_sup", {"footnote": "custom mark a, superscript"}, para(r("가나") + custom("a", sup) + r("다라")), footnote=note),
        case("mark/custom_ko", {"footnote": "custom mark 가"}, para(r("ab") + custom("가") + r("cd")), footnote=note),
        case("mark/ref_style", {"footnote": "FootnoteReference style"}, para(r("가나") + ref_style + r("AB")), footnote=note,
             styles_xml=styles(extra=style)),
        # Numbering: a custom mark note (id 1) then a numbered one (id 2), whose reference and note body show its number. The second
        # note is written into the footnote part after the first.
        case("mark/custom_num", {"footnote": "custom mark *, then a numbered note"},
             para(r("가") + custom("*", sup) + r("나") + '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="2"/></w:r>'
                  + r("다")),
             footnote=para(r("*하나")) + '</w:footnote><w:footnote w:id="2">'
             + para('<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>' + r("둘"))),
        # The same two notes, the numbered one (id 1) referenced first; and the custom one with id 2 referenced first.
        case("mark/custom_num2", {"footnote": "a numbered note, then custom mark *"},
             para(r("가") + numbered(1) + r("나") + custom_id("*", 2) + r("다")),
             footnote=para(numref + r("하나")) + '</w:footnote><w:footnote w:id="2">' + para(r("*둘"))),
        case("mark/custom_num3", {"footnote": "custom mark * (id 2), then a numbered note (id 1)"},
             para(r("가") + custom_id("*", 2) + r("나") + numbered(1) + r("다")),
             footnote=para(numref + r("하나")) + '</w:footnote><w:footnote w:id="2">' + para(r("*둘"))),
    ] + [order_case(name, refs) for name, refs in ORDERS]


def all_cases():
    return (fam_amount() + fam_switch() + fam_runs() + fam_lang() + fam_spacing() + fam_line() + fam_compat() + fam_font()
            + fam_edge() + fam_mark() + fam_story() + fam_between())


def write(path, c):
    L.write_docx8(path, c)
    mode = c.get("settings_compat")
    if mode:
        import zipfile
        tmp = path + ".tmp"
        with zipfile.ZipFile(path) as src, zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as dst:
            for item in src.infolist():
                data = src.read(item.filename)
                if item.filename == "word/settings.xml":
                    data = data.replace(b'w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"',
                                        f'w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{mode}"'.encode())
                dst.writestr(item, data)
        os.replace(tmp, path)


def set_generator(out):
    """Names this script in the meta line of `out` (tab_cases.measure writes its own name)."""
    with open(out, encoding="utf-8") as f:
        lines = f.read().split("\n")
    lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/autospace_cases.py measure", 1)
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
