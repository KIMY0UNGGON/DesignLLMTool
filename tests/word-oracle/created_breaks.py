# -*- coding: utf-8 -*-
"""Line breaks that differ between the product and Word in the created documents (docs/office/word-created-docs.md).

    python -I tests/word-oracle/created_breaks.py DIR [TRACE] [--only 04,07]

DIR is a directory after `created_docs.py DIR` (the product's `<name>.json` with `page_items`, Word's `<name>.pdf`). TRACE is
the product's stderr with `DLT_TRACE=1`, optional: `TRACE brk` lines (paragraph, line, overflow, line text) and `TRACE sqz`
lines (`over`, `room`, `word`, `stretch`, `ok` of `flow` `squeezed_word`) from a temporary `eprintln!` in `break_line`; record 285
used one and took it out again.

For each paragraph whose line breaks differ it prints one row: where, the text the two disagree on (the unit one line holds and
the other does not), its character classes, Word's natural overflow of the longer line (the sum of the glyph advances in Word's
PDF, the spaces at their natural width and the East Asian-Latin spaces of word-autospace-model.md, less the column width) and the
product's own numbers for that break, and a cause guessed from them. A summary by cause comes last.

    python -I tests/word-oracle/created_breaks.py corpus CORPUS_DIR PRODUCT_DIR PDF_DIR [--only SUB1,SUB2]

The same comparison for the real-world corpus (docs/office/word-corpus-roundtrip.md): PRODUCT_DIR holds `<stem>.json` from
corpus_roundtrip.rs (`page_items`, `paragraphs`), PDF_DIR Word's `<stem>.pdf` from `corpus_roundtrip.py word --pdf`. Long
documents are aligned on unique 12-character anchors first. A line start counts as differing only where both sides have the
text; per file one line (pages, line starts differing, lines on another page), then the differing paragraphs grouped by
cause (`corpus_cause`). Details go to PRODUCT_DIR/lines.json.
"""
import collections
import difflib
import json
import os
import re
import sys
import zipfile
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from created_docs import norm  # noqa: E402

W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
TW = 20.0
# Korean "no line start" characters (word-kinsoku-model.md §4.3).
CLOSING = set("!%),.:;?]}¢°’”′″℃〉》」』】〕！％），．：；？］｝")


def classes(text):
    out = set()
    for c in text:
        o = ord(c)
        if 0xAC00 <= o <= 0xD7A3 or 0x3130 <= o <= 0x318F:
            out.add("hangul")
        elif c.isdigit():
            out.add("digit")
        elif c.isalpha():
            out.add("latin")
        elif c == " ":
            out.add("space")
        elif not c.isspace():
            out.add("punct")
    return "+".join(sorted(out))


def ea(c):
    o = ord(c)
    return 0xAC00 <= o <= 0xD7A3 or 0x3130 <= o <= 0x318F or 0x4E00 <= o <= 0x9FFF or 0x3040 <= o <= 0x30FF


def latin(c):
    return c.isalpha() and not ea(c) and ord(c) < 0x3000


def section(path):
    """Page width, height, margins (pt) and column count and spacing of the last section."""
    with zipfile.ZipFile(path) as z:
        root = ET.fromstring(z.read("word/document.xml"))
    sects = list(root.iter(W + "sectPr"))
    if not sects:  # Strict namespace or no section: Letter with 1 inch margins
        return {"w": 612.0, "h": 792.0, "top": 72.0, "bottom": 72.0, "left": 72.0, "right": 72.0, "cols": 1, "space": 36.0}
    s = sects[-1]
    sz, mar, cols = s.find(W + "pgSz"), s.find(W + "pgMar"), s.find(W + "cols")
    g = lambda e, k: float(e.get(W + k, 0)) / TW if e is not None else 0.0
    n = int(cols.get(W + "num", 1)) if cols is not None else 1
    space = g(cols, "space") if cols is not None and cols.get(W + "space") else 36.0
    out = {"w": g(sz, "w") or 612.0, "h": g(sz, "h") or 792.0, "top": abs(g(mar, "top")), "bottom": abs(g(mar, "bottom")), "left": g(mar, "left"), "right": g(mar, "right"), "cols": n, "space": space}
    # Several sections: the smallest top and bottom margins and the largest page (a looser body test).
    for e in sects[:-1]:
        m, z = e.find(W + "pgMar"), e.find(W + "pgSz")
        if m is not None:
            out["top"] = min(out["top"], abs(g(m, "top")))
            out["bottom"] = min(out["bottom"], abs(g(m, "bottom")))
        if z is not None:
            out["h"] = max(out["h"], g(z, "h"))
    return out


def column_of(x, sec):
    if sec["cols"] < 2:
        return 0
    width = (sec["w"] - sec["left"] - sec["right"] - sec["space"] * (sec["cols"] - 1)) / sec["cols"]
    return max(0, min(sec["cols"] - 1, int((x - sec["left"] + sec["space"] / 2) // (width + sec["space"]))))


def body(y, sec):
    return sec["top"] - 2 <= y <= sec["h"] - sec["bottom"] + 2


def product_lines(rec, sec):
    lines = []
    for p, items in enumerate(rec["page_items"]):
        groups = []
        for x, y, w, node, text in sorted((i[:5] for i in items), key=lambda i: (column_of(i[0], sec), i[1], i[0])):
            if not body(y, sec) or not text.strip():
                continue
            col = column_of(x, sec)
            if groups and groups[-1]["col"] == col and abs(groups[-1]["y"] - y) <= 1.0:
                groups[-1]["parts"].append((x, text, w, node))
            else:
                groups.append({"page": p + 1, "col": col, "y": y, "parts": [(x, text, w, node)]})
        for g in groups:
            g["parts"].sort()
            g["chars"] = []
            for it in sorted((i for i in items if body(i[1], sec) and i[4].strip() and column_of(i[0], sec) == g["col"] and abs(i[1] - g["y"]) <= 1.0), key=lambda i: i[0]):
                g["chars"].extend(item_chars(it))
            g["text"] = " ".join(t for _, t, _, _ in g["parts"])
            g["node"] = g["parts"][0][3]
            g["x0"], g["x1"] = g["parts"][0][0], max(x + w for x, _, w, _ in g["parts"])
            lines.append(g)
    return lines


def item_chars(item):
    """(x, char, advance, font, size) for each character of a product text item: from its caret stops when it has them, else
    the item's width shared evenly."""
    x, _, w, _, text = item[:5]
    carets = item[5] if len(item) > 5 else []
    font, size = (item[6], item[7]) if len(item) > 7 else ("", 0.0)
    if len(carets) == len(text) + 1:
        return [(x + carets[k], c, carets[k + 1] - carets[k], font, size) for k, c in enumerate(text)]
    step = w / max(1, len(text))
    return [(x + k * step, c, step, font, size) for k, c in enumerate(text)]


def word_lines(pdf, sec):
    import pymupdf
    lines = []
    with pymupdf.open(pdf) as d:
        for p, page in enumerate(d):
            chars = []
            for block in page.get_text("rawdict")["blocks"]:
                for line in block.get("lines", []):
                    for s in line["spans"]:
                        # Word's PDF holds the size rounded to 1/600 in (10 pt -> 9.96, 11 pt -> 11.04) and its widths at that size;
                        # Word places the glyphs at the half-point size of the run (corpus PDFs: Arial 9.96 advances 9.99 em, Calibri
                        # 11.04 11.00 em; word-font-model.md §4.8).
                        nominal = round(s["size"] * 2) / 2
                        scale = nominal / s["size"] if s["size"] > 0 and abs(nominal - s["size"]) < 0.08 else 1.0
                        for ch in s["chars"]:
                            x, y = ch["origin"]
                            if body(y, sec):
                                chars.append((column_of(x, sec), y, x, ch["c"], (ch["bbox"][2] - ch["bbox"][0]) * scale, s["font"], nominal if scale != 1.0 else s["size"]))
            chars.sort(key=lambda c: (c[0], c[1], c[2]))
            groups = []
            for c in chars:
                if groups and groups[-1]["col"] == c[0] and abs(groups[-1]["y"] - c[1]) <= 1.0:
                    groups[-1]["chars"].append(c)
                else:
                    groups.append({"page": p + 1, "col": c[0], "y": c[1], "chars": [c]})
            for g in groups:
                g["chars"].sort(key=lambda c: c[2])
                g["text"] = "".join(c[3] for c in g["chars"])
                if g["text"].strip():
                    lines.append(g)
    return lines


def stream(lines):
    """The normalized text of all lines and the offset where each line starts."""
    starts, out = [], []
    n = 0
    for line in lines:
        t = norm(line["text"])
        starts.append(n)
        out.append(t)
        n += len(t)
    return "".join(out), starts


def natural(chars, sec):
    """Word's natural width of a line: glyph advances, spaces at the font's space width, East Asian-Latin spaces (0.25 em after
    East Asian text, Calibri 0.260 em after Latin), trailing spaces left out; and its fonts."""
    chars = list(chars)
    while chars and chars[-1][3] == " ":
        chars.pop()
    total = 0.0
    gaps = 0
    for i, c in enumerate(chars):
        total += c[4]
        if i + 1 < len(chars):
            a, b = c[3], chars[i + 1][3]
            if (ea(a) and (latin(b) or b.isdigit())) or ((latin(a) or a.isdigit()) and ea(b)):
                gaps += 1
                total += c[6] * (0.25 if ea(a) else 0.260)
    return total, gaps


def load_trace(path):
    """`TRACE brk` with the `TRACE sqz` that follows it, by (paragraph id, line start text)."""
    out = collections.defaultdict(list)
    if not path or not os.path.exists(path):
        return out
    last = None
    for line in open(path, encoding="utf-8", errors="replace"):
        if line.startswith("TRACE brk"):
            m = re.match(r'TRACE brk pid=(\S+) line=(\d+) start=(\d+) j=(\d+) over=(\S+) squeeze=(\S+) avail=(\S+) text="(.*)"$', line.strip())
            if m:
                last = {"pid": m[1], "line": int(m[2]), "over": float(m[5]), "squeeze": m[6] == "true", "avail": float(m[7]), "text": m[8], "sqz": None}
                out[m[1]].append(last)
        elif line.startswith("TRACE sqz") and last is not None:
            last["sqz"] = dict(kv.split("=") for kv in line.split()[2:])
    return out


def analyse(directory, name, trace):
    trace_all = [t for ts in trace.values() for t in ts]
    rec = json.load(open(os.path.join(directory, name + ".json"), encoding="utf-8"))
    sec = section(os.path.join(directory, name + ".docx"))
    pl = product_lines(rec, sec)
    wl = word_lines(os.path.join(directory, name + ".pdf"), sec)
    ps, pstarts = stream(pl)
    ws, wstarts = stream(wl)
    # Map product offsets to Word offsets.
    sm = difflib.SequenceMatcher(None, ps, ws, autojunk=False)
    to_w = {}
    for b in sm.get_matching_blocks():
        for k in range(b.size + 1):
            to_w[b.a + k] = b.b + k
    pb = {to_w[s]: i for i, s in enumerate(pstarts) if s in to_w}
    wb = {s: i for i, s in enumerate(wstarts)}
    only_p = sorted(set(pb) - set(wb))
    only_w = sorted(set(wb) - set(pb))
    col_width = (sec["w"] - sec["left"] - sec["right"] - sec["space"] * (sec["cols"] - 1)) / sec["cols"]
    # Group differing breaks by the product paragraph they fall in.
    events = collections.OrderedDict()
    for off in sorted(only_p + only_w):
        # The product line that contains (or starts at) this offset.
        back = {v: k for k, v in to_w.items()}
        po = back.get(off)
        i = max(0, max((k for k, s in enumerate(pstarts) if po is not None and s <= po), default=0))
        node = pl[i]["node"]
        events.setdefault(node, []).append(off)
    rows = []
    for node, offs in events.items():
        lo, hi = min(offs), max(offs)
        # The first difference: the unit between the two breaks nearest to it.
        first = offs[0]
        side = "word_later" if first in pb else "word_earlier"  # product breaks at `first`; Word does not
        other = min((s for s in (set(wb) if side == "word_later" else set(pb)) if s > first), default=first)
        unit = ws[first:other]
        # The Word line holding the disputed unit (the longer line).
        if side == "word_later":
            wi = max(k for k, s in enumerate(wstarts) if s <= first)
        else:
            wi = max(k for k, s in enumerate(wstarts) if s < first)
        wline = wl[wi]
        nat, gaps = natural(wline["chars"], sec)
        # Word's line held the unit (word_later) or not: then its natural width plus the unit's is what overflowed.
        # The product line that ends where the unit starts (word_later) and its `TRACE brk` + `TRACE sqz`.
        pi = max(k for k, s in enumerate(pstarts) if to_w.get(s, -1) <= first)
        before = norm(pl[pi - 1]["text"]) if side == "word_later" and pi else norm(pl[pi]["text"])
        tr = [t for t in trace_all if norm(t["text"]).startswith(before) and len(norm(t["text"])) > len(before) and abs(t["avail"] - col_width) < 1.0]
        # The trailing closing punctuation of the unit and its width in Word's line.
        tail = [c for c in wline["chars"] if c[3] != " "]
        punct = tail[-1][4] if tail and tail[-1][3] in CLOSING else 0.0
        rows.append({
            "doc": name[:2], "node": node, "page": wline["page"], "col": wline["col"], "n": len(offs), "side": side,
            "unit": unit[:14], "classes": classes(unit), "word_line": norm(wline["text"])[-14:],
            "word_nat_over": round(nat - col_width, 2) if side == "word_later" else None, "gaps": gaps,
            "fonts": sorted({c[5] for c in wline["chars"]}), "trace": tr[-1:], "punct": round(punct, 3), "punct_char": tail[-1][3] if tail else "",
            "p_lines": [norm(pl[k]["text"]) for k in range(len(pl)) if pl[k]["node"] == node],
            "w_lines": [norm(wl[k]["text"]) for k in range(len(wl)) if lo - 200 <= wstarts[k] <= hi + 50],
        })
    return {"name": name, "p_lines": len(pl), "w_lines": len(wl), "same_text": ps == ws, "rows": rows, "col_width": col_width}


def cause(row):
    """A first guess from the row alone. `closing mark`: Word holds the longer line and the unit ends in a Korean no-line-start mark,
    the case of word-justify-model.md §3.9 (fixed by record 285); compare with the product's own numbers when a trace is given."""
    if row["side"] == "word_later" and row["punct"]:
        return "closing mark at the end of the pulled word (§3.9)"
    return "other"


# ---------------------------------------------------------------- corpus

def norm_chars(chars):
    """The normalised characters of a line as (char, x, advance, font, size, after_space): spaces and marks out (`norm`)."""
    out, space = [], False
    for x, c, adv, font, size in chars:
        n = norm(c)
        if not n:
            space = space or c.isspace()
            continue
        for k, ch in enumerate(n):
            out.append((ch, x + k * adv / len(n), adv / len(n), font, size, space and k == 0))
        space = False
    return out


def align(a, b, k=12, gap_limit=4000):
    """For each position of `a`, the matched position of `b` or -1: k-character anchors unique in both in increasing order
    (longest increasing chain), each extended forward; a gap between them is aligned the same way with anchors unique inside
    the gap (repeated text), and difflib takes a small gap, or a large one cut into proportional pieces."""
    amap = [-1] * len(a)
    _align(a, b, 0, len(a), 0, len(b), k, gap_limit, amap, 0)
    return amap


def _align(a, b, i0, i1, j0, j1, k, gap_limit, amap, depth):
    import bisect

    def grams(s, lo, hi):
        d = {}
        for i in range(lo, hi - k + 1):
            g = s[i:i + k]
            d[g] = -1 if g in d else i
        return d

    def gap(gi0, gi1, gj0, gj1):
        if gi1 <= gi0 or gj1 <= gj0:
            return
        if gi1 - gi0 <= gap_limit and gj1 - gj0 <= gap_limit:
            sm = difflib.SequenceMatcher(None, a[gi0:gi1], b[gj0:gj1], autojunk=False)
            for blk in sm.get_matching_blocks():
                for q in range(blk.size):
                    amap[gi0 + blk.a + q] = gj0 + blk.b + q
        elif depth < 4:
            _align(a, b, gi0, gi1, gj0, gj1, k, gap_limit, amap, depth + 1)
        else:
            pieces = max((gi1 - gi0) // gap_limit, (gj1 - gj0) // gap_limit) + 1
            for t in range(pieces):
                gap(gi0 + (gi1 - gi0) * t // pieces, gi0 + (gi1 - gi0) * (t + 1) // pieces, gj0 + (gj1 - gj0) * t // pieces, gj0 + (gj1 - gj0) * (t + 1) // pieces)

    if depth and a[i0:i1] == b[j0:j1]:
        for q in range(i1 - i0):
            amap[i0 + q] = j0 + q
        return
    ga, gb = grams(a, i0, i1), grams(b, j0, j1)
    pairs = sorted((i, gb[g]) for g, i in ga.items() if i >= 0 and gb.get(g, -1) >= 0)
    tails, tail_idx, prev = [], [], [-1] * len(pairs)
    for n, (_, j) in enumerate(pairs):
        t = bisect.bisect_left(tails, j)
        if t == len(tails):
            tails.append(j)
            tail_idx.append(n)
        else:
            tails[t] = j
            tail_idx[t] = n
        prev[n] = tail_idx[t - 1] if t else -1
    chain = []
    n = tail_idx[-1] if tail_idx else -1
    while n >= 0:
        chain.append(pairs[n])
        n = prev[n]
    chain.reverse()
    if not chain and depth:  # nothing unique inside the gap: proportional pieces
        depth = 4
    ci, cj = i0, j0
    for i, j in chain:
        if i < ci or j < cj:
            continue
        gap(ci, i, cj, j)
        q = 0
        while i + q < i1 and j + q < j1 and a[i + q] == b[j + q]:
            amap[i + q] = j + q
            q += 1
        ci, cj = i + q, j + q
    gap(ci, i1, cj, j1)


def flat(lines):
    """The normalised stream, the offset where each non-empty line starts, its line index, and every character's data."""
    text, starts, idx, chars = [], [], [], []
    n = 0
    for k, line in enumerate(lines):
        nc = line["nc"]
        if not nc:
            continue
        starts.append(n)
        idx.append(k)
        text.extend(c[0] for c in nc)
        chars.extend(nc)
        n += len(nc)
    return "".join(text), starts, idx, chars


def font_of(chars):
    c = collections.Counter(re.sub(r"^[A-Z]{6}\+", "", ch[3] or "") for ch in chars)
    return c.most_common(1)[0][0] if c else ""


def corpus_file(stem, corpus_dir, product_dir, pdf_dir):
    import bisect
    rec = json.load(open(os.path.join(product_dir, stem + ".json"), encoding="utf-8"))
    if "page_items" not in rec:
        return {"name": stem, "skip": "product: " + (rec.get("layout_error") or rec.get("error") or rec.get("open", "no layout"))[:60]}
    pdf = os.path.join(pdf_dir, stem + ".pdf")
    if not os.path.exists(pdf):
        return {"name": stem, "skip": "no Word PDF"}
    sec = section(os.path.join(corpus_dir, stem + ".docx"))
    # A document whose sections differ in columns: lines are taken whole, then cut only where a gap covers a column gutter.
    one = dict(sec, cols=1)
    pl, wl = split_columns(product_lines(rec, one), sec, "p"), split_columns(word_lines(pdf, one), sec, "w")
    for line in pl:
        line["nc"] = norm_chars(line.get("chars", []))
    for line in wl:
        # A glyph Word draws twice (shadow, outline, simulated bold) is one character.
        chars = []
        for c in line["chars"]:
            if chars and chars[-1][3] == c[3] and abs(chars[-1][2] - c[2]) < 1.0:
                continue
            chars.append(c)
        line["chars"] = chars
        line["nc"] = norm_chars([(c[2], c[3], c[4], c[5], c[6]) for c in chars])
    floats = word_floats(pdf)
    ps, pstarts, pidx, pchars = flat(pl)
    ws, wstarts, widx, wchars = flat(wl)
    amap = align(ps, ws)
    wmap = [-1] * len(ws)
    for i, j in enumerate(amap):
        if j >= 0:
            wmap[j] = i
    p_at = {amap[s]: pidx[n] for n, s in enumerate(pstarts) if amap[s] >= 0}  # Word offset -> product line
    w_at = {s: widx[n] for n, s in enumerate(wstarts) if wmap[s] >= 0}
    only_p, only_w = set(p_at) - set(w_at), set(w_at) - set(p_at)
    common = sorted(set(p_at) & set(w_at))
    moved = [o for o in common if pl[p_at[o]]["page"] != wl[w_at[o]]["page"]]
    same_page = [o for o in common if pl[p_at[o]]["page"] == wl[w_at[o]]["page"]]
    dys = [pl[p_at[o]]["y"] - wl[w_at[o]]["y"] for o in same_page]
    paragraphs = rec.get("paragraphs", {})
    # Differing starts grouped by the product paragraph that holds them.
    events = collections.OrderedDict()
    for off in sorted(only_p | only_w):
        n = bisect.bisect_right(pstarts, wmap[off]) - 1
        node = pl[pidx[max(0, n)]]["node"]
        para = paragraphs.get(node.split("#")[0])
        events.setdefault(("p", para[0]) if para else node, []).append(off)
    rows = []
    for key, offs in events.items():
        node = pl[pidx[max(0, bisect.bisect_right(pstarts, wmap[offs[0]]) - 1)]]["node"]
        first = offs[0]
        side = "word_later" if first in p_at else "word_earlier"
        c = max((o for o in common if o < first), default=None)
        seg = [(k, wmap[k]) for k in range(c if c is not None else first, first) if wmap[k] >= 0]
        pw = sum(pchars[i][2] for _, i in seg)
        ww = sum(wchars[k][2] for k, _ in seg)
        # Word's PDF advances leave out the East Asian-Latin space (word-autospace-model.md); the product's carets hold it.
        gaps = 0.0
        for (k0, _), (k1, _) in zip(seg, seg[1:]):
            a, b = wchars[k0], wchars[k1]
            if k1 == k0 + 1 and not b[5] and ((ea(a[0]) and (latin(b[0]) or b[0].isdigit())) or ((latin(a[0]) or a[0].isdigit()) and ea(b[0]))):
                gaps += a[4] * (0.25 if ea(a[0]) else 0.260)
        dx = (pchars[seg[0][1]][1] - wchars[seg[0][0]][1]) if seg and c is not None else 0.0
        other = min((s for s in (set(w_at) if side == "word_later" else set(p_at)) if s > first), default=first)
        wl_first = wl[widx[bisect.bisect_right(wstarts, first) - 1]]
        pl_first = pl[pidx[max(0, bisect.bisect_right(pstarts, wmap[first]) - 1)]]
        para = paragraphs.get(node.split("#")[0])
        band = [f for f in floats.get(wl_first["page"], []) if f[1] - 2 <= wl_first["y"] <= f[3] + 12]
        rows.append({
            "float": bool(band), "p_x": [round(pl_first["chars"][0][0], 1), round(pl_first["chars"][-1][0] + pl_first["chars"][-1][2], 1)] if pl_first.get("chars") else None,
            "w_x": [round(wl_first["chars"][0][2], 1), round(wl_first["chars"][-1][2] + wl_first["chars"][-1][4], 1)],
            "node": node, "para": para[0] if para else None, "table": bool(para and para[1]), "story": "body" if para else "other",
            "n": len(offs), "side": side, "unit": ws[first:other][:14], "classes": classes(ws[first:other][:40]),
            "start": ws[c:c + 10] if c is not None else "", "seg_chars": len(seg), "d_width": round(pw - ww - gaps, 2), "gaps": round(gaps, 2), "dx": round(dx, 2),
            "p_font": font_of([pchars[i] for _, i in seg]), "w_font": font_of([wchars[k] for k, _ in seg]),
            "page": wl_first["page"], "w_y": round(wl_first["y"], 1), "p_y": round(pl_first["y"], 1),
            "end_char": ws[first - 1] if first else "",
        })
    matched = sum(1 for j in amap if j >= 0)
    import pymupdf
    with pymupdf.open(pdf) as d:
        w_pages = d.page_count
    return {"name": stem, "pages": [len(rec["page_items"]), w_pages],
            "lines": [len(pl), len(wl)], "differ": len(only_p | only_w), "moved": len(moved),
            "first_moved": (wl[w_at[moved[0]]]["page"], ws[moved[0]:moved[0] + 10]) if moved else None,
            "max_dy": round(max((abs(d) for d in dys), default=0.0), 1), "matched": round(matched / max(1, len(ps), len(ws)), 3), "rows": rows}


def split_columns(lines, sec, side):
    """`lines` (grouped as one column) cut where the gap between two characters covers a gutter of the last section's columns;
    each piece takes the column of its first character, and each page's lines are put in column order."""
    if sec["cols"] < 2:
        return lines
    width = (sec["w"] - sec["left"] - sec["right"] - sec["space"] * (sec["cols"] - 1)) / sec["cols"]
    gutters = [(sec["left"] + k * width + (k - 1) * sec["space"], sec["left"] + k * (width + sec["space"])) for k in range(1, sec["cols"])]
    pos = (lambda c: (c[0], c[0] + c[2])) if side == "p" else (lambda c: (c[2], c[2] + c[4]))
    out = []
    for line in lines:
        chars = line.get("chars", [])
        pieces, cur = [], []
        for c in chars:
            if cur and any(pos(cur[-1])[1] <= g0 + 1 and pos(c)[0] >= g1 - 1 for g0, g1 in gutters):
                pieces.append(cur)
                cur = []
            cur.append(c)
        if cur:
            pieces.append(cur)
        if len(pieces) < 2:
            out.append(line)
            continue
        for piece in pieces:
            x0, x1 = pos(piece[0])[0], pos(piece[-1])[1]
            new = dict(line, chars=piece, col=column_of(x0, sec))
            if side == "p":
                parts = [pt for pt in line["parts"] if x0 - 0.5 <= pt[0] < x1]
                new.update(parts=parts or line["parts"], text=" ".join(t for _, t, _, _ in parts) or "".join(c[1] for c in piece),
                           node=(parts or line["parts"])[0][3], x0=x0, x1=x1)
            else:
                new["text"] = "".join(c[3] for c in piece)
            out.append(new)
    out.sort(key=lambda l: (l["page"], l.get("col", 0), l["y"]))
    return out


def word_floats(pdf):
    """Per page the boxes (x0, y0, x1, y1) of Word's pictures and of drawings at least 20 pt both ways (shapes, text boxes)."""
    import pymupdf
    out = {}
    with pymupdf.open(pdf) as d:
        for p, page in enumerate(d, start=1):
            boxes = [tuple(i["bbox"]) for i in page.get_image_info()]
            boxes += [tuple(dr["rect"]) for dr in page.get_drawings() if dr["rect"].width >= 20 and dr["rect"].height >= 20]
            out[p] = boxes
    return out


FONT_ALIASES = {"맑은고딕": "malgungothic", "바탕": "batang", "굴림": "gulim", "돋움": "dotum", "궁서": "gungsuh", "바탕체": "batangche",
                "굴림체": "gulimche", "돋움체": "dotumche", "ＭＳ明朝": "msmincho", "ＭＳゴシック": "msgothic", "宋体": "simsun",
                "함초롬바탕": "hcrbatang", "함초롬돋움": "hcrdotum"}


def font_key(name):
    """A font name without spaces, subset prefix, PostScript style and MT/PS suffixes, lower case."""
    n = re.sub(r"^[A-Z]{6}\+", "", name or "").split(",")[0].split("-")[0].replace(" ", "")
    n = FONT_ALIASES.get(n, n).lower()
    return re.sub(r"(psmt|mt|ps)$", "", n)


def corpus_cause(row):
    """The cause of one paragraph's differing breaks, from the first of them (the later ones follow it), first match of:
    a picture or shape of Word's PDF beside the line (wrap around a floating object); the line's font in Word's PDF is another
    family than the one the product asks for (font substituted); glyph widths of the shared start of the line differ by 0.5 pt or
    more; its start x differs; else the break rule."""
    where = "table " if row["table"] else ("" if row["story"] == "body" else "non-body ")
    if row["seg_chars"] == 0:
        return where + "no shared line start"
    if row.get("float"):
        return where + "wrap around a floating object"
    # The product's family may be a list (`name, font table alternate name`, word-font-model.md §4.7): any of them.
    pks, wk = [k for k in (font_key(part) for part in (row["p_font"] or "").split(",")) if k], font_key(row["w_font"])
    if pks and wk and not any(pk.startswith(wk) or wk.startswith(pk) for pk in pks):
        return where + "font substituted"
    if abs(row["d_width"]) >= 0.5:
        return where + f"glyph widths {'wider' if row['d_width'] > 0 else 'narrower'} in product"
    if abs(row["dx"]) >= 0.5:
        return where + "line start x differs"
    return where + f"break rule ({row['side']})"


def corpus_main(corpus_dir, product_dir, pdf_dir, only=None):
    # The files the product half laid out (a file added to CORPUS_DIR since is left out).
    stems = sorted(n[:-5] for n in os.listdir(corpus_dir) if n.lower().endswith(".docx") and (not only or any(o in n for o in only.split(",")))
                   and os.path.exists(os.path.join(product_dir, n[:-5] + ".json")))
    results = []
    for stem in stems:
        try:
            results.append(corpus_file(stem, corpus_dir, product_dir, pdf_dir))
        except Exception as e:  # one bad file does not stop the run
            results.append({"name": stem, "skip": f"error {type(e).__name__}: {str(e)[:60]}"})
    with open(os.path.join(product_dir, "lines.json"), "w", encoding="utf-8") as f:
        json.dump(results, f, ensure_ascii=False, indent=1)
    done = [r for r in results if "skip" not in r]
    print(f"files {len(results)}, compared {len(done)}, skipped {len(results) - len(done)}; "
          f"pages same {sum(r['pages'][0] == r['pages'][1] for r in done)}; no differing line start {sum(r['differ'] == 0 for r in done)}; "
          f"line starts differing {sum(r['differ'] for r in done)}, lines on another page {sum(r['moved'] for r in done)}")
    print("file | pages P/W | lines P/W | starts differing | on another page | max |dy| same page | matched")
    for r in results:
        if "skip" in r:
            print(f"{r['name'][:44]} | skip: {r['skip']}")
            continue
        print(f"{r['name'][:44]} | {r['pages'][0]}/{r['pages'][1]} | {r['lines'][0]}/{r['lines'][1]} | {r['differ']} | {r['moved']} | {r['max_dy']} | {r['matched']}")
    files, lines, paras = collections.defaultdict(set), collections.Counter(), collections.Counter()
    for r in done:
        for row in r["rows"]:
            row["cause"] = corpus_cause(row)
            files[row["cause"]].add(r["name"])
            lines[row["cause"]] += row["n"]
            paras[row["cause"]] += 1
    with open(os.path.join(product_dir, "lines.json"), "w", encoding="utf-8") as f:
        json.dump(results, f, ensure_ascii=False, indent=1)
    print("cause | files | paragraphs | line starts")
    for cause, n in lines.most_common():
        print(f"{cause} | {len(files[cause])} | {paras[cause]} | {n}")


def main():
    args = sys.argv[1:]
    if args and args[0] == "corpus":
        only = args[args.index("--only") + 1] if "--only" in args else None
        return corpus_main(args[1], args[2], args[3], only)
    only = None
    if "--only" in args:
        i = args.index("--only")
        only = args[i + 1].split(",")
        del args[i:i + 2]
    directory = args[0]
    trace = load_trace(args[1] if len(args) > 1 else None)
    names = sorted(n[:-5] for n in os.listdir(directory) if n.endswith(".json") and n != "word.json" and (not only or n[:2] in only))
    results = [analyse(directory, n, trace) for n in names]
    with open(os.path.join(directory, "breaks.jsonl"), "w", encoding="utf-8") as f:
        json.dump(results, f, ensure_ascii=False, indent=1)
    causes = collections.Counter()
    for r in results:
        for row in r["rows"]:
            row["cause"] = cause(row)
            causes[row["cause"]] += 1
    for r in results:
        print(f"{r['name']}: lines product {r['p_lines']} Word {r['w_lines']}, same text {r['same_text']}, column {r['col_width']:.1f} pt, paragraphs differing {len(r['rows'])}")
        for row in r["rows"]:
            t = row["trace"][0] if row["trace"] else {}
            s = t.get("sqz") or {}
            print(f"  {row['node']:<6} p{row['page']}c{row['col']} n{row['n']} {row['side']:<12} unit={row['unit']!r} [{row['classes']}] "
                  f"Wnat_over={row['word_nat_over']} gaps={row['gaps']} P_over={t.get('over')} sqz(over={s.get('over')} room={s.get('room')} word={s.get('word')} str={s.get('stretch')} ok={s.get('ok')}) punct={row['punct_char']!r}{row['punct']} -> {row['cause']}")
    print("causes (paragraphs):", dict(causes))


if __name__ == "__main__":
    main()
