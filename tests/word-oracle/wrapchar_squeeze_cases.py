# -*- coding: utf-8 -*-
"""Word 16 justified-line squeeze when East Asian text breaks between characters (`w:wordWrap w:val="0"`, the Korean Word Normal
style; docs/office/word-justify-model.md §3.10, bug record 297). Hypotheses are fixed here before measuring; `run` builds the
cases, exports them with Word and prints hypothesis | hits/N.

    python -I tests/word-oracle/wrapchar_squeeze_cases.py run DIR [-v]   build, export with Word (DIR/*.pdf), score
    python -I tests/word-oracle/wrapchar_squeeze_cases.py score DIR [-v] score the PDFs already in DIR
    python -I tests/word-oracle/wrapchar_squeeze_cases.py predict        the predicted boundary of every case

Found in the corpus line comparison (docs/office/word-corpus-roundtrip.md, `wordmade_ko_long`): in a justified Korean paragraph
of the Normal style (`w:wordWrap="0"`, `w:balanceSingleByteDoubleByteWidth`) the product squeezes the line's spaces to take one
more Hangul character (`자료를`), Word breaks before it (`자료` / `를`) and stretches the spaces.

Each paragraph is Hangul words `가나다` (Malgun Gothic 12, both fonts), compatibility mode 15, `w:jc="both"`; the right indent
makes the first line `d` pt narrower than the natural width of the text through the target unit X, d from 0 to 10 pt in 0.25 pt
steps. One variable per experiment against `mid`:
  mid    wordWrap 0, X = `라`, the last character of the 9th word `가나다라` (a break between two Hangul characters, no space)
  after  wordWrap 0, X = `라`, the first character of the 9th word `라가나` (the break opportunity is the space before it)
  latin  wordWrap 0, X = the 9th word `abcd` (Latin words keep together; the break is the space before it)
  word   wordWrap 1 (default), X = the 9th word `가나다` (the measured case of word-justify-model.md §3.3.1, the control)
  bal    `mid` with w:balanceSingleByteDoubleByteWidth (spaces next to Hangul are 6 pt, word-balance-model.md)

Hypotheses (W = X and the space before it when there is one; C = 25% of the line's spaces, E = 50% of the spaces of the line
without X; rule of word-justify-model.md §3.3.1: d <= C and d / C <= (W - d) / E):
  H0  (product): the rule holds for every break unit, characters of a wordWrap 0 line included
  H1  a wordWrap 0 paragraph never squeezes: X comes only when d <= 0 (mid, after, latin, bal); `word` follows the rule
  H2  Word squeezes only to take a unit after a space: `after`, `latin`, `word` follow the rule; `mid`, `bal` only d <= 0
  H3  Word squeezes only to take a Latin word or a whole word: `latin`, `word` follow the rule; `mid`, `after`, `bal` d <= 0
Round 1 result: `mid` 4.00–4.25, `after` 5.75–6.00, `word` 8.25–8.50 follow the rule (H0); `bal` takes X only at d = 0. H1–H3
are refuted; the variable is the balance setting, not w:wordWrap. Second round, fixed after the first, balance on in all:
  bal_word   wordWrap 1, X = the 9th word `가나다` (all spaces touch Hangul: balanced)
  bal_latin  Latin words `xx` × 8, X = `abcd` (no space touches Hangul: none balanced)
  bal_mixed  `가나 xx xx` × 3, X = `abcd` after `xx` (4 spaces between Latin words, 5 next to Hangul)
  H4   a space the balance setting widened does not shrink: C = 25% of the other spaces; E = 50% of all the spaces
  H4b  with the balance setting no line squeezes
  H4e  as H4, and E is 50% of the other spaces only
(The first run of round 2 measured the text's width without its spaces, which put East Asian-Latin gaps between the words of
`latin` and `bal_mixed`: their d was 3 and about 15 pt too large. Corrected before the scores below.)
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import autospace_cases as A  # noqa: E402
import justify_break_cases as JB  # noqa: E402
import justify_cases as J  # noqa: E402
import layout_model_cases as L  # noqa: E402

DS = JB.frange(0.0, 10.0, 0.25)
M = 8
SIZE = 12


def experiments():
    """(id, words, k, unit, wordwrap0, balance): the first line should hold the first k non-space characters; `unit` is
    "mid", "after" or "word" (what precedes X)."""
    base = ["가나다"] * M
    tail = ["가나다"] * 3
    return [
        ("mid", base + ["가나다라"] + tail, 3 * M + 4, "mid", True, False),
        ("after", base + ["라가나"] + tail, 3 * M + 1, "after", True, False),
        ("latin", base + ["abcd"] + tail, 3 * M + 4, "after", True, False),
        ("word", base + ["가나다"] + tail, 3 * M + 3, "after", False, False),
        ("bal", base + ["가나다라"] + tail, 3 * M + 4, "mid", True, True),
        ("bal_word", base + ["가나다"] + tail, 3 * M + 3, "after", False, True),
        ("bal_latin", ["xx"] * M + ["abcd"] + ["xx"] * 3, 2 * M + 4, "after", False, True),
        ("bal_mixed", ["가나", "xx", "xx"] * 3 + ["abcd"] + ["xx"] * 3, 6 * 3 + 4, "after", False, True),
    ]


def spaces_of(text, balance):
    """(width, widened) of each space of `text`: widened (half the size) when the balance setting is on and a Hangul
    character is next to it (word-balance-model.md §3.1), else Malgun Gothic's own."""
    out = []
    for i, ch in enumerate(text):
        if ch == " ":
            wide = balance and ((i > 0 and J._is_ea(text[i - 1])) or (i + 1 < len(text) and J._is_ea(text[i + 1])))
            out.append((SIZE / 2 if wide else J.natural(" ", "mal", "mal", SIZE), wide))
    return out


def prefix(words, k):
    """The text through the k-th non-space character."""
    text, n = "", 0
    for ch in " ".join(words):
        text += ch
        n += ch != " "
        if n == k:
            return text
    return text


def first_width(words, k, balance):
    text = prefix(words, k)
    # Word by word: no East Asian-Latin gap across a space.
    return sum(J.natural(w, "mal", "mal", SIZE) for w in text.split(" ")) + sum(w for w, _ in spaces_of(text, balance))


def quantities(words, k, unit, balance):
    text = prefix(words, k)
    sps = spaces_of(text, balance)
    x = text.rsplit(" ", 1)[1] if unit == "after" else text[-1]
    W = J.natural(x, "mal", "mal", SIZE) + (sps[-1][0] if unit == "after" else 0.0)
    ex = sps[:-1] if unit == "after" else sps
    return dict(S_in=sum(w for w, _ in sps), S_ex=sum(w for w, _ in ex), W=W,
                S_in_n=sum(w for w, b in sps if not b), S_ex_n=sum(w for w, b in ex if not b))


def rule(q, d, C=None, E=None):
    C = 0.25 * q["S_in"] if C is None else C
    E = 0.5 * q["S_ex"] if E is None else E
    return d <= 0 or (d <= C and d * E <= (q["W"] - d) * C)


ROUND1 = ("mid", "after", "latin", "word", "bal")


def h0(cid, q, d):
    return rule(q, d)


def h1(cid, q, d):
    return None if cid not in ROUND1 else rule(q, d) if cid == "word" else d <= 0


def h2(cid, q, d):
    return None if cid not in ROUND1 else rule(q, d) if cid in ("after", "latin", "word") else d <= 0


def h3(cid, q, d):
    return None if cid not in ROUND1 else rule(q, d) if cid in ("latin", "word") else d <= 0


def h4(cid, q, d):
    return rule(q, d, C=0.25 * q["S_in_n"])


def h4b(cid, q, d):
    return d <= 0 if cid.startswith("bal") else rule(q, d)


def h4e(cid, q, d):
    return rule(q, d, C=0.25 * q["S_in_n"], E=0.5 * q["S_ex_n"])


HYPS = {"H0 (product)": h0, "H1 wordWrap 0 never squeezes": h1, "H2 only after a space": h2, "H3 only whole words": h3,
        "H4 widened spaces do not shrink": h4, "H4b balance: no squeeze": h4b, "H4e as H4, E other spaces": h4e}


def para(body, right, wrap0):
    ppr = (('<w:wordWrap w:val="0"/>' if wrap0 else "") + '<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>'
           + f'<w:ind w:right="{right}"/><w:jc w:val="both"/>' + L.mark8())
    return f"<w:p><w:pPr>{ppr}</w:pPr>{body}</w:p>"


def cases():
    out = []
    for cid, words, k, unit, wrap0, balance in experiments():
        first = first_width(words, k, balance)
        for n in range(0, len(DS), 14):
            chunk = DS[n:n + 14]
            body = "".join(para(A.r(" ".join(words), latin="mal", east="mal", size=SIZE), J.TEXT_WIDTH - round((first - d) * 20), wrap0)
                           for d in chunk)
            c = J.case(f"wcs/{cid}_{n // 14}", {"exp": cid, "words": words, "k": k, "first": round(first, 3), "d": chunk}, body)
            c["balance"] = balance
            out.append(c)
    return out


def settings(c):
    """justify_cases.settings with w:balanceSingleByteDoubleByteWidth in w:compat when the case asks for it."""
    bal = "<w:balanceSingleByteDoubleByteWidth/>" if c.get("balance") else ""
    return (L.XML_HEAD + f'<w:settings {L.W_NS}><w:defaultTabStop w:val="720"/><w:compat>{bal}<w:compatSetting '
            f'w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{c.get("compat", 15)}"/></w:compat>'
            '</w:settings>')


def boundary(h, cid, q):
    if h(cid, q, 0.0) is None:
        return float("nan")
    lo, hi = -1.0, 60.0
    for _ in range(60):
        mid = (lo + hi) / 2
        lo, hi = (mid, hi) if h(cid, q, mid) else (lo, mid)
    return max(0.0, lo)


def score(directory, verbose=False):
    exps = {e[0]: e for e in experiments()}
    hits = {h: [0, 0] for h in HYPS}
    per = {}
    for c in cases():
        pdf = os.path.join(directory, c["id"].replace("/", "_") + ".pdf")
        cid, words, k, unit, wrap0, balance = exps[c["params"]["exp"]]
        rec = L.read_pdf8(pdf, c)
        counts = JB.first_counts(rec["lines"], words)
        q = quantities(words, k, unit, balance)
        first = c["params"]["first"]
        for d, cnt in zip(c["params"]["d"], counts):
            d_eff = first - round((first - d) * 20) / 20
            took = cnt >= k
            per.setdefault(cid, []).append((d_eff, took))
            for name, h in HYPS.items():
                guess = h(cid, q, d_eff)
                if guess is not None:
                    hits[name][0] += guess == took
                    hits[name][1] += 1
    print(f"{'hypothesis':30} hits/N")
    for name, (a, b) in hits.items():
        print(f"{name:30} {a}/{b}")
    if verbose:
        for cid, words, k, unit, wrap0, balance in experiments():
            v = per.get(cid, [])
            q = quantities(words, k, unit, balance)
            acc = [d for d, t in v if t]
            rej = [d for d, t in v if not t]
            print(f"{cid:6} Word took <= {max(acc) if acc else None}, left >= {min(rej) if rej else None} | "
                  + " ".join(f"{name.split()[0]} {boundary(h, cid, q):.2f}" for name, h in HYPS.items()))


def predict():
    for cid, words, k, unit, wrap0, balance in experiments():
        q = quantities(words, k, unit, balance)
        print(f"{cid:6} W {q['W']:.2f} S_in {q['S_in']:.2f} | " + " ".join(f"{name.split()[0]} {boundary(h, cid, q):.2f}" for name, h in HYPS.items()))


if __name__ == "__main__":
    JB.cases = cases
    J.settings = settings
    if len(sys.argv) >= 3 and sys.argv[1] == "run":
        JB.export(sys.argv[2])
        score(sys.argv[2], "-v" in sys.argv)
    elif len(sys.argv) >= 3 and sys.argv[1] == "score":
        score(sys.argv[2], "-v" in sys.argv)
    elif len(sys.argv) == 2 and sys.argv[1] == "predict":
        predict()
    else:
        print(__doc__)
