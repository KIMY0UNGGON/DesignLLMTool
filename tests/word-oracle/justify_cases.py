# -*- coding: utf-8 -*-
"""Word 16 justified line matrix (docs/office/word-justify-model.md): when Word fits one more word into a justified line by
shrinking it, and what it shrinks (spaces, the East Asian / Latin gaps of w:autoSpaceDE, letters). Each case sweeps the width of a
paragraph's first line so that its natural width (`n` words) is `d` pt too wide, d from -1 to 16 pt, one paragraph per d; the
texts are Latin, Hangul (Malgun Gothic, Batang), Latin in Malgun Gothic and Latin/Hangul words with gaps; w:jc both, left (the
natural positions) and distribute; the compatibility mode, w:characterSpacingControl, the East Asian language, w:autoSpaceDE off
and 20 pt text.

    python -I tests/word-oracle/justify_cases.py build DIR
    python -I tests/word-oracle/justify_cases.py measure DIR OUT.jsonl [ID_PREFIX]

Every case is one DOCX (A4, margins 1 in, compatibility mode 15 unless said): `B001 before` (8 pt after), the test paragraphs (single
spacing, no space, w:ind right setting the width, a TNR 12 mark), `AFTER line`. The PDF is read as tab_cases.py reads it.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import autospace_cases as A  # noqa: E402
import layout_model_cases as L  # noqa: E402
import tab_cases as T  # noqa: E402

TEXT_WIDTH = 9026  # twips: A4 11906 less two 1440 margins
SWEEP = (-1, 0.25, 0.5, 1, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10, 12, 16)
N = 10  # words on the first line at its natural width

KO_WORDS = "가나다 라마바 사아자 차카타 파하가 나다라 마바사 아자차 카타파 하가나 다라마 바사아 자차카 타파하".split()
TEXTS = {
    "la": ("tnr", "mal", "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november".split()),
    "ko": ("tnr", "mal", KO_WORDS),
    "bat": ("bat", "bat", KO_WORDS),
    "lamal": ("mal", "mal", "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november".split()),
    "mix": ("tnr", "mal", ["abc가나"] * 14),
}

_FONTS = {}


def _font(key):
    """(cmap, hmtx, units per em, OS/2 xAvgCharWidth, East Asian) of a FACES key."""
    if key not in _FONTS:
        from fontTools.ttLib import TTFont, TTCollection
        path = {"tnr": "times.ttf", "mal": "malgun.ttf", "bat": "batang.ttc", "cal": "calibri.ttf", "ari": "arial.ttf"}[key]
        full = "C:/Windows/Fonts/" + path
        t = TTCollection(full).fonts[0] if path.endswith(".ttc") else TTFont(full)
        os2 = t["OS/2"]
        east = bool(os2.ulCodePageRange1 & (0b11111 << 17))
        _FONTS[key] = (t.getBestCmap(), t["hmtx"].metrics, t["head"].unitsPerEm, os2.xAvgCharWidth, east)
    return _FONTS[key]


def _is_ea(ch):
    return 0x1100 <= ord(ch) <= 0x11FF or 0x3000 <= ord(ch) <= 0x9FFF or 0xAC00 <= ord(ch) <= 0xD7AF or 0xF900 <= ord(ch) <= 0xFAFF


def natural(text, latin, east, size):
    """The width (pt) Word gives `text` unjustified: advances of the run's fonts (East Asian characters in `east`) and the gap
    between East Asian text and Latin letters or digits (half the average width of the left character's font, 0.25 em for an
    East Asian font; word-autospace-model.md)."""
    width, prev = 0.0, None
    for ch in text:
        face = east if _is_ea(ch) else latin
        cmap, hmtx, upem, avg, ea = _font(face)
        if prev is not None and ch != " " and prev[0] != " " and _is_ea(ch) != _is_ea(prev[0]) and (ch.isalnum() and prev[0].isalnum()):
            pupem, pavg, pea = prev[1], prev[2], prev[3]
            width += size * (0.25 if pea else pavg / pupem / 2)
        width += hmtx[cmap[ord(ch)]][0] / upem * size
        prev = (ch, upem, avg, ea)
    return width


def para(body, right, jc=None, de=None):
    ppr = ((f'<w:autoSpaceDE w:val="{de}"/>' if de is not None else "")
           + '<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>' + f'<w:ind w:right="{right}"/>'
           + (f'<w:jc w:val="{jc}"/>' if jc else "") + L.mark8())
    return f"<w:p><w:pPr>{ppr}</w:pPr>{body}</w:p>"


def sweep(key, jc, size=12, de=None, lang=None, sweep_d=SWEEP, n=N, text=None):
    """One paragraph per d: the text's words, the first `n` of them `d` pt wider than the first line. `text`: (latin, east, words)
    in place of TEXTS[key]."""
    latin, east, words = text or TEXTS[key]
    first = natural(" ".join(words[:n]), latin, east, size)
    out = []
    for d in sweep_d:
        right = TEXT_WIDTH - round((first - d) * 20)
        out.append(para(A.r(" ".join(words), latin=latin, east=east, size=size, lang=lang), right, jc, de))
    return "".join(out), first


def case(cid, params, test, settings="", compat=15, lang='<w:lang w:val="en-US" w:eastAsia="ko-KR"/>'):
    c = L.case8(f"jus/{cid}", "JUS", params, T.B001 + test + T.AFTER, chars=True)
    c["styles_xml"] = A.styles(lang=lang)
    c["settings_after_tab"] = settings
    c["compat"] = compat
    return c


def fam_sweep():
    out = []
    for key in TEXTS:
        for jc in ("both", "left", "distribute"):
            body, first = sweep(key, jc)
            out.append(case(f"sweep/{key}_{jc}", {"text": key, "jc": jc, "first": round(first, 3), "d": SWEEP}, body))
    return out


def fam_cond():
    """`mix` and `la` justified under other settings."""
    out = []
    for key in ("mix", "la", "ko"):
        body, first = sweep(key, "both")
        p = {"text": key, "jc": "both", "first": round(first, 3), "d": SWEEP}
        out.append(case(f"cond/{key}_compat14", dict(p, compat=14), body, compat=14))
        out.append(case(f"cond/{key}_cscpunct", dict(p, csc="compressPunctuation"), body,
                        settings='<w:characterSpacingControl w:val="compressPunctuation"/>'))
        out.append(case(f"cond/{key}_cscnone", dict(p, csc="doNotCompress"), body,
                        settings='<w:characterSpacingControl w:val="doNotCompress"/>'))
        out.append(case(f"cond/{key}_langen", dict(p, lang="en-US"), body, lang='<w:lang w:val="en-US" w:eastAsia="en-US"/>'))
    body, first = sweep("mix", "both", de=0)
    out.append(case("cond/mix_de0", {"text": "mix", "jc": "both", "first": round(first, 3), "d": SWEEP, "autoSpaceDE": 0}, body))
    small = (-1, 0.5, 1, 2, 3, 4, 6, 8, 12)
    body, first = sweep("mix", "both", size=20, sweep_d=small)
    out.append(case("cond/mix_20", {"text": "mix", "jc": "both", "size": 20, "first": round(first, 3), "d": small}, body))
    body, first = sweep("la", "both", size=20, sweep_d=small)
    out.append(case("cond/la_20", {"text": "la", "jc": "both", "size": 20, "first": round(first, 3), "d": small}, body))
    return out


SHORT = ("time area line page word text form rule mark size type font case cell list item note side edge part view zone fill "
         "step").split()
FRACTIONS = (0.80, 0.85, 0.88, 0.91, 0.94, 0.97, 1.0, 1.03, 1.06, 1.10, 1.15)


def space_width(face, size):
    cmap, hmtx, upem, _, _ = _font(face)
    return hmtx[cmap[32]][0] / upem * size


def fam_space():
    """The limit of the spaces: d around a quarter of the line's spaces (FRACTIONS of it), by font, size and number of spaces."""
    out = []
    for name, face, size, n in (("tnr12_n10", "tnr", 12, 10), ("tnr12_n4", "tnr", 12, 4), ("tnr12_n8", "tnr", 12, 8),
                                ("tnr12_n16", "tnr", 12, 16), ("tnr20_n8", "tnr", 20, 8), ("cal12_n10", "cal", 12, 10),
                                ("ari12_n10", "ari", 12, 10), ("mal12_n10", "mal", 12, 10), ("bat12_n10", "bat", 12, 10)):
        cap = 0.25 * space_width(face, size) * (n - 1)
        ds = tuple(round(f * cap, 2) for f in FRACTIONS)
        body, first = sweep(None, "both", size=size, sweep_d=ds, n=n, text=(face, "mal" if face != "bat" else "bat", SHORT))
        out.append(case(f"space/{name}", {"face": face, "size": size, "n": n, "space": round(space_width(face, size), 3),
                                          "quarter": round(cap, 3), "first": round(first, 3), "d": ds}, body))
    return out


GAP_TEXTS = {
    "lh": ("tnr", "mal", ["abc가나"] * 14),    # Latin -> Hangul gaps (TNR: half its average width)
    "hl": ("tnr", "mal", ["가나abc"] * 14),    # Hangul -> Latin gaps (Malgun Gothic: a quarter em)
    "hd": ("tnr", "mal", ["가나12"] * 16),     # Hangul -> digit gaps (w:autoSpaceDN)
    "alt": ("tnr", "mal", ["a가b나c"] * 12),   # four gaps a word, both ways
    "nosp": ("tnr", "mal", ["a가b나c다d라e마f바g사h아i자j차k카l타m파n하o"] * 4),  # gaps, no spaces
}
GAP_D = (2, 4, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40, 48)


def fam_gap():
    """The East Asian / Latin gaps: how far they shrink after the spaces, by kind (Latin -> Hangul, Hangul -> Latin, Hangul ->
    digit), without spaces; w:jc both and left (natural)."""
    out = []
    for key, (latin, east, words) in GAP_TEXTS.items():
        n = 2 if key == "nosp" else 8
        for jc in ("both", "left"):
            body, first = sweep(None, jc, sweep_d=GAP_D, n=n, text=(latin, east, words))
            out.append(case(f"gap/{key}_{jc}", {"text": key, "jc": jc, "n": n, "first": round(first, 3), "d": GAP_D}, body))
    return out


def fam_more():
    """Spaces of two widths in a line (TNR and Malgun Gothic runs), a tab before the words, the compatibility modes 12 and
    none (no w:compat), w:spacing on the run."""
    out = []
    ds = (1, 2, 3, 4, 5, 6, 7, 8)
    words = SHORT[:12]
    first = natural(" ".join(words[:10]), "tnr", "mal", 12) + 5 * (space_width("mal", 12) - space_width("tnr", 12))
    body = ""
    for d in ds:
        runs = "".join(A.r(w + " ", latin=("tnr" if k % 2 == 0 else "mal"), east="mal") for k, w in enumerate(words))
        body += para(runs, TEXT_WIDTH - round((first - d) * 20), "both")
    out.append(case("more/twospaces", {"first": round(first, 3), "d": ds, "runs": "even words TNR, odd words Malgun Gothic"}, body))
    body = ""
    first = 36 + natural(" ".join(SHORT[:8]), "tnr", "mal", 12)
    for d in ds:
        body += para('<w:r><w:tab/></w:r>' + A.r(" ".join(SHORT[:14])),
                     TEXT_WIDTH - round((first - d) * 20), "both")
    out.append(case("more/tab", {"first": round(first, 3), "d": ds, "tab": "default stop 36 pt"}, body))
    body, first = sweep(None, "both", sweep_d=ds, n=10, text=("tnr", "mal", SHORT))
    p = {"first": round(first, 3), "d": ds}
    out.append(case("more/compat12", dict(p, compat=12), body, compat=12))
    c = case("more/nocompat", dict(p, compat=None), body)
    c["no_compat"] = True
    out.append(c)
    return out


CAP_F = (0.030, 0.035, 0.038, 0.040, 0.042, 0.044, 0.046, 0.048, 0.050, 0.055, 0.060)


def fam_cap():
    """How far a line with gaps shrinks in all: d a share (CAP_F) of the first line's natural width, for lines of 3 to 8 words
    with four gaps each (`alt`), 4 and 8 words with one gap each (`lh`), at 12 and 20 pt."""
    out = []
    for key, n, size in (("alt", 3, 12), ("alt", 5, 12), ("alt", 8, 12), ("alt", 5, 20), ("lh", 4, 12), ("lh", 8, 12), ("hl", 6, 12)):
        latin, east, words = GAP_TEXTS[key]
        first = natural(" ".join(words[:n]), latin, east, size)
        ds = tuple(round(f * first, 2) for f in CAP_F)
        body, _ = sweep(None, "both", size=size, sweep_d=ds, n=n, text=(latin, east, words))
        out.append(case(f"cap/{key}_n{n}_{size}", {"text": key, "n": n, "size": size, "first": round(first, 3), "d": ds, "f": CAP_F}, body))
    return out


def fam_total():
    """The total shrink of a line with many gaps (`alt`), d in pt: more words at 12 pt, 10 pt lines of 6 to 10 words; the Hangul ->
    digit gaps (`hd`) and Hangul -> Latin gaps (`hl`) finer."""
    out = []
    for key, n, size, ds in (("alt", 6, 12, range(12, 27)), ("alt", 7, 12, range(12, 27)), ("alt", 6, 10, range(10, 25)),
                             ("alt", 8, 10, range(10, 25)), ("alt", 10, 10, range(10, 25)),
                             ("hd", 8, 12, tuple(x / 2 for x in range(24, 38))), ("hl", 8, 12, tuple(x / 2 for x in range(28, 42)))):
        latin, east, words = GAP_TEXTS[key]
        ds = tuple(ds)
        first = natural(" ".join(words[:n]), latin, east, size)
        body, _ = sweep(None, "both", size=size, sweep_d=ds, n=n, text=(latin, east, words))
        out.append(case(f"total/{key}_n{n}_{size}", {"text": key, "n": n, "size": size, "first": round(first, 3), "d": ds}, body))
    return out


PULL_WORDS = {"short": "가a", "w32": "가xyz", "w55": "가abcdefg", "w95": "가abcdefghijklmno", "la55": "abcdefghi", "ko48": "가나다라"}


def fam_pull():
    """The word pulled onto a justified line: eight `alt` words (shrink enough for any) then one word of 20 to 95 pt, d in pt up to
    half the word."""
    out = []
    alt = GAP_TEXTS["alt"][2][0]
    for name, last in PULL_WORDS.items():
        words = [alt] * 8 + [last] + [alt] * 3
        first = natural(" ".join(words[:9]), "tnr", "mal", 12)
        w = natural(last, "tnr", "mal", 12)
        ds = tuple(round(w * f, 2) for f in (0.30, 0.33, 0.35, 0.37, 0.38, 0.39, 0.40, 0.41, 0.42, 0.44, 0.47, 0.50))
        body, _ = sweep(None, "both", sweep_d=ds, n=9, text=("tnr", "mal", words))
        out.append(case(f"pull/{name}", {"last": last, "word": round(w, 3), "n": 9, "first": round(first, 3), "d": ds}, body))
    return out


WL_RATIOS = tuple(round(0.26 + 0.01 * k, 2) for k in range(20))


def fam_wl():
    """The pulled-word limit in Latin only: `p` two-letter words, then the word `last`, then three more; d a share (WL_RATIOS)
    of the last word and the space before it."""
    out = []
    for last in ("ab", "abcd", "abcdefgh"):
        for pcount in (12, 20, 28):
            words = ["xx"] * pcount + [last] + ["xx"] * 3
            w = natural(last, "tnr", "mal", 12) + space_width("tnr", 12)
            first = natural(" ".join(words[:pcount + 1]), "tnr", "mal", 12)
            ds = tuple(round(w * f, 2) for f in WL_RATIOS)
            body, _ = sweep(None, "both", sweep_d=ds, n=pcount + 1, text=("tnr", "mal", words))
            out.append(case(f"wl/{last}_p{pcount}", {"last": last, "ws": round(w, 3), "p": pcount, "n": pcount + 1,
                                                     "first": round(first, 3), "d": ds, "f": WL_RATIOS}, body))
    return out


def fam_extra24():
    """24th round (word-justify-model.md U4, U6). `more/twospaces2`: `more/twospaces` with the first line's width summed per run
    font (Malgun Gothic words at their own widths), so its lines are 1–8 pt too wide and squeezed. `extra/gaponly`: lines with East
    Asian-Latin spaces and no space, `w:wordWrap` 0, the long Latin word after them on the next line, the first line short of the
    right edge by 0–60 pt."""
    out = []
    ds = (1, 2, 3, 4, 5, 6, 7, 8)
    words = SHORT[:12]
    first = sum(natural(w, "tnr" if k % 2 == 0 else "mal", "mal", 12) for k, w in enumerate(words[:10]))
    first += sum(space_width("tnr" if k % 2 == 0 else "mal", 12) for k in range(9))
    body = ""
    for d in ds:
        runs = "".join(A.r(w + " ", latin=("tnr" if k % 2 == 0 else "mal"), east="mal") for k, w in enumerate(words))
        body += para(runs, TEXT_WIDTH - round((first - d) * 20), "both")
    out.append(case("more/twospaces2", {"first": round(first, 3), "d": ds, "runs": "even words TNR, odd words Malgun Gothic"}, body))
    long_word = "Pneumonoultramicroscopicsilicovolcanoconiosis"
    unit = "가ab"
    body = ""
    n = 14
    line = natural(unit * n, "tnr", "mal", 12)
    shorts = (0, 4, 8, 12, 16, 20, 30, 40, 60)
    for short in shorts:
        right = TEXT_WIDTH - round((line + short) * 20)
        ppr = ('<w:wordWrap w:val="0"/><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>'
               f'<w:ind w:right="{right}"/><w:jc w:val="both"/>' + L.mark8())
        body += f"<w:p><w:pPr>{ppr}</w:pPr>{A.r(unit * n + long_word + '가')}</w:p>"
    out.append(case("extra/gaponly", {"line": round(line, 3), "short": shorts, "text": f"{unit} x {n} + {long_word}"}, body))
    # The same lines right-aligned and centred: does the East Asian-Latin space at the end of a line count in its width?
    for jc in ("right", "center"):
        body = ""
        for short in (0, 20):
            right = TEXT_WIDTH - round((line + short) * 20)
            ppr = ('<w:wordWrap w:val="0"/><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>'
                   f'<w:ind w:right="{right}"/><w:jc w:val="{jc}"/>' + L.mark8())
            body += f"<w:p><w:pPr>{ppr}</w:pPr>{A.r(unit * n + long_word + '가')}</w:p>"
        out.append(case(f"extra/gaponly_{jc}", {"line": round(line, 3), "short": [0, 20], "jc": jc}, body))
    # Does a line's last East Asian character fit when only its East Asian-Latin space after it runs past the edge? Left-aligned,
    # the room is the width of `가ab` x 13 + `가` plus `short` pt (the space after that `가` is 3.02).
    fit = natural(unit * 13 + "가", "tnr", "mal", 12)
    deltas = (-1, -0.5, 0.25, 0.5, 1, 1.5, 2, 2.5, 3, 3.5, 4)
    for jc in ("left", "both"):
        body = ""
        for short in deltas:
            right = TEXT_WIDTH - round((fit + short) * 20)
            ppr = ('<w:wordWrap w:val="0"/><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>'
                   f'<w:ind w:right="{right}"/><w:jc w:val="{jc}"/>' + L.mark8())
            body += f"<w:p><w:pPr>{ppr}</w:pPr>{A.r(unit * n + long_word + '가')}</w:p>"
        out.append(case(f"extra/fit_{jc}", {"line": round(fit, 3), "short": deltas, "jc": jc}, body))
    return out


def fam_u1():
    """24th round (word-justify-model.md U1): the `alt` word (`a가b나c`) as the n-th word of 12 pt lines of 3 to 12 words, eight d a case, d from 0.31
    to 0.45 of the word and the space before it, in 0.25 pt steps: how far past 0.34 (w + s) + 0.1 the line takes a word with gaps."""
    out = []
    latin, east, words = GAP_TEXTS["alt"]
    ws = natural("a가b나c", latin, east, 12) + space_width(latin, 12)
    ds = tuple(round(x * 0.25, 2) for x in range(int(0.31 * ws * 4), int(0.45 * ws * 4) + 1))
    for n in (3, 4, 5, 6, 8, 9, 10, 11, 12):
        first = natural(" ".join(words[:n]), latin, east, 12)
        for k in range(0, len(ds), 8):  # eight paragraphs a case, all on page 1
            chunk = ds[k:k + 8]
            body, _ = sweep(None, "both", size=12, sweep_d=chunk, n=n, text=(latin, east, words))
            out.append(case(f"u1/alt_n{n}_{k // 8}", {"text": "alt", "n": n, "size": 12, "first": round(first, 3), "d": chunk,
                                                       "ws": round(ws, 3)}, body))
    return out



U1_WORDS = {"short": "가a", "hl": "가나abc", "lh": "abc가나", "la": "abcdefgh"}


def fam_u1w():
    """24th round (word-justify-model.md U1): other words after m `a가b나c` words (m 3, 5, 8), d from 0.30 to 0.46 of the word and the
    space before it in 1% steps, eight d a case: what sets the extra a word with gaps is taken at."""
    out = []
    latin, east, _ = GAP_TEXTS["alt"]
    for key, word in U1_WORDS.items():
        ws = natural(word, latin, east, 12) + space_width(latin, 12)
        ds = tuple(round(ws * k / 100, 2) for k in range(30, 46))
        for m in (3, 5, 8):
            words = ["a가b나c"] * m + [word] + ["a가b나c"] * 3
            first = natural(" ".join(words[:m + 1]), latin, east, 12)
            for k in range(0, len(ds), 8):
                chunk = ds[k:k + 8]
                body, _ = sweep(None, "both", size=12, sweep_d=chunk, n=m + 1, text=(latin, east, words))
                out.append(case(f"u1w/{key}_m{m}_{k // 8}", {"word": word, "m": m, "first": round(first, 3), "d": chunk, "ws": round(ws, 3)}, body))
    return out



def fam_u3():
    """24th round (word-justify-model.md U3): the limit of the spaces alone, by face and size: `abcdefgh` words (the word limit far
    off), as many as fit 0.8 of the text width, d from 0.20 to 0.32 of the line's spaces in 0.0075 steps, eight d a case."""
    out = []
    for face, sizes in (("tnr", (10, 12, 14, 16, 20, 24)), ("mal", (10, 12, 14, 16, 20, 24)), ("cal", (12, 20)), ("ari", (12, 20)), ("bat", (12, 20))):
        for size in sizes:
            east = "mal" if face != "bat" else "bat"
            words = ["abcdefgh"] * 30
            n = max(k for k in range(2, 30) if natural(" ".join(words[:k]), face, east, size) <= 0.8 * TEXT_WIDTH / 20)
            spaces = space_width(face, size) * (n - 1)
            ds = tuple(round(spaces * (0.20 + 0.0075 * k), 2) for k in range(17))
            words = words[:n + 3]  # two lines a paragraph, all on page 1
            first = natural(" ".join(words[:n]), face, east, size)
            for k in range(0, len(ds), 8):
                chunk = ds[k:k + 8]
                body, _ = sweep(None, "both", size=size, sweep_d=chunk, n=n, text=(face, east, words))
                out.append(case(f"u3/{face}{size}_{k // 8}", {"face": face, "size": size, "n": n, "space": round(space_width(face, size), 3),
                                                              "spaces": round(spaces, 3), "first": round(first, 3), "d": chunk}, body))
    return out


def all_cases():
    return fam_sweep() + fam_cond() + fam_space() + fam_gap() + fam_more() + fam_cap() + fam_total() + fam_pull() + fam_wl() + fam_extra24() + fam_u1() + fam_u1w() + fam_u3()


def settings(c):
    """settings.xml: w:defaultTabStop, the case's settings after it (schema order), the compatibility mode (none: `no_compat`)."""
    if c.get("no_compat"):
        return L.XML_HEAD + f'<w:settings {L.W_NS}><w:defaultTabStop w:val="720"/>{c.get("settings_after_tab", "")}</w:settings>'
    return (L.XML_HEAD + f'<w:settings {L.W_NS}><w:defaultTabStop w:val="720"/>{c.get("settings_after_tab", "")}<w:compat><w:compatSetting '
            f'w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{c.get("compat", 15)}"/></w:compat>'
            '</w:settings>')


def write(path, c):
    saved = L.settings8
    L.settings8 = lambda extra="", notes=False: settings(c)
    try:
        L.write_docx8(path, c)
    finally:
        L.settings8 = saved


def set_generator(out):
    with open(out, encoding="utf-8") as f:
        lines = f.read().split("\n")
    lines[0] = lines[0].replace("tests/word-oracle/tab_cases.py measure", "tests/word-oracle/justify_cases.py measure", 1)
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
