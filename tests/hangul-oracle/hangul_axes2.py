# -*- coding: utf-8 -*-
"""Hancom Hangul's answers for crossed editing and formatting conditions (second Hangul slice, HWPX).

    python -I tests/hangul-oracle/hangul_axes2.py specs WORK
    (cargo) DLT_HANGUL_WORK=WORK cargo test -p designllm-hwpx --lib hangul_axes2_write_inputs -- --ignored
    python -I tests/hangul-oracle/hangul_axes2.py measure WORK docs/office/hangul-axes2.jsonl [id-prefix[,id-prefix...]]

`specs` writes the meta line (character shapes, paragraph shapes, styles, numberings of every input) and one line per
case. The Rust side (crates/formats/hwpx/src/hangul_axes2.rs) builds every input as plain HWPX XML from its spec,
applies the product's edit and writes both files with the hash of the input's parts. `measure` opens each input in
Hangul, checks that Hangul reads it back as written (setup), applies the same edit with Hangul's own actions, checks
that the edit landed where the spec says (text, shape, style or block count), and records what Hangul saved. It also
opens every file the product saved and records what Hangul reads and lays out there. No expected value is written by
hand on either side.

Families (all HWPX):
- text: insert, delete and replace text in a paragraph with four character shapes, a plain paragraph, a table cell with
  two shapes, the header, the footer and a footnote x position (paragraph start, run start, inside a run, run end,
  across runs, paragraph end). Truth: text and character-shape runs of every paragraph.
- para: alignment, left and right margin, first-line indent and outdent, line spacing (percent, fixed), space before
  and after, keep with next, widow control, page break before x one paragraph or three paragraphs at a page boundary.
  Truth: paragraph shapes and the first and last page of every paragraph.
- style: the styles 바탕글, 본문, 개요 1-3 and a user style x a paragraph without and with direct character and paragraph
  formatting x one or three paragraphs. Truth: style, paragraph shape, runs and the numbering label Hangul shows.
- number: outline numbering, paragraph numbering and bullets on levels 1-3 x no edit, a plain paragraph inserted inside
  the list, one level deeper. Truth: the label text of every paragraph.
- object: an inline picture, a picture floating relative to its paragraph and one relative to the paper x in an early
  paragraph or at a page boundary x an edit elsewhere (same-width text, a long paragraph inserted before, a page break
  before the picture's paragraph). Truth: picture attributes and the page of its anchor, and the pages of paragraphs.
- insert: a paragraph, a paragraph in 개요 1 or a user style, a paragraph that starts a page, a 2x2 table, an inline
  picture and a landscape section x at the start, in the middle, before and after a table, before the last paragraph.
  Truth: blocks, shapes, sections and pages.

Hangul runs in its own automation instance (see hangul_axes.py: hidden window, the path check module found under
HKCU\\Software\\HNC\\HwpAutomation\\Modules, a watchdog on the process it started, `Clear(1)` before every open).
"""
import base64
import datetime
import hashlib
import json
import os
import shutil
import struct
import sys
import tempfile
import time
import zipfile
import zlib
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import hangul_axes as ha  # noqa: E402
from hangul_axes import Harness, Refused, para_text, A4  # noqa: E402

HP = "http://www.hancom.co.kr/hwpml/2011/paragraph"
HH = "http://www.hancom.co.kr/hwpml/2011/head"
HC = "http://www.hancom.co.kr/hwpml/2011/core"
T = lambda tag: "{%s}%s" % (HP, tag)
H = lambda tag: "{%s}%s" % (HH, tag)
C = lambda tag: "{%s}%s" % (HC, tag)

# ---------------------------------------------------------------- shapes of every input (the meta line)

FACES = ["함초롬바탕", "함초롬돋움"]
# Character shapes: height (HWPUNIT), bold, italic, font (index into FACES, all languages).
CS = [
    {"h": 1000, "b": 0, "i": 0, "f": 0},  # 0 base
    {"h": 1000, "b": 1, "i": 0, "f": 0},  # 1 bold
    {"h": 1400, "b": 0, "i": 0, "f": 0},  # 2 14 pt
    {"h": 1000, "b": 0, "i": 0, "f": 1},  # 3 돋움
    {"h": 1000, "b": 0, "i": 1, "f": 0},  # 4 italic
    {"h": 1200, "b": 1, "i": 0, "f": 0},  # 5 the user style's
]


def pp(al="JUSTIFY", intent=0, left=0, right=0, prev=0, next_=0, line=("PERCENT", 160), keep=0, widow=0, head=("NONE", 0, 0)):
    """A paragraph shape. Margins are the values of Hangul's HwpUnitChar branch (hp:case); the input's hp:default branch
    holds twice the value, as Hangul writes it."""
    return {"al": al, "in": intent, "l": left, "r": right, "pv": prev, "nx": next_, "ls": list(line), "kn": keep, "wo": widow,
            "hd": list(head)}


PP = [
    pp(),  # 0 바탕글
    pp(left=1500),  # 1 본문
    pp(left=1000, head=("OUTLINE", 0, 0)),  # 2 개요 1
    pp(left=2000, head=("OUTLINE", 0, 1)),  # 3 개요 2
    pp(left=3000, head=("OUTLINE", 0, 2)),  # 4 개요 3
    pp(al="CENTER", prev=1000),  # 5 the user style
    pp(al="CENTER", intent=1000),  # 6 direct paragraph formatting
    pp(head=("NUMBER", 2, 0)),  # 7 numbered, level 1
    pp(head=("NUMBER", 2, 1)),  # 8 level 2
    pp(head=("NUMBER", 2, 2)),  # 9 level 3
    pp(head=("BULLET", 1, 0)),  # 10 bullet
]
# Styles: name, English name, paragraph shape, character shape. The id is the position (Hangul's style index).
STYLES = [["바탕글", "Normal", 0, 0], ["본문", "Body", 1, 0], ["개요 1", "Outline 1", 2, 0], ["개요 2", "Outline 2", 3, 0],
          ["개요 3", "Outline 3", 4, 0], ["강조 문단", "Emphasis", 5, 5]]


def numbering_xml(nid, nine_ten):
    heads = [("DIGIT", "^1."), ("HANGUL_SYLLABLE", "^2."), ("DIGIT", "^3)"), ("HANGUL_SYLLABLE", "^4)"), ("DIGIT", "(^5)"),
             ("HANGUL_SYLLABLE", "(^6)"), ("CIRCLED_DIGIT", "^7"), ("CIRCLED_HANGUL_SYLLABLE", "^8"), (nine_ten[0], ""), (nine_ten[1], "")]
    out = []
    for level, (fmt, text) in enumerate(heads, start=1):
        attrs = (f'start="1" level="{level}" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" '
                 f'textOffset="50" numFormat="{fmt}" charPrIDRef="4294967295" checkable="{1 if level in (7, 8) or (level == 10 and nine_ten[1] == "ROMAN_SMALL") else 0}"')
        out.append(f"<hh:paraHead {attrs}>{text}</hh:paraHead>" if text else f"<hh:paraHead {attrs}/>")
    return f'<hh:numbering id="{nid}" start="0">{"".join(out)}</hh:numbering>'


# Outline numbering (id 1, the section's outlineShapeIDRef) and paragraph numbering (id 2), as Hangul 11 writes its own.
NUMBERINGS = ('<hh:numberings itemCnt="2">' + numbering_xml(1, ("HANGUL_JAMO", "ROMAN_SMALL")) + numbering_xml(2, ("DIGIT", "DIGIT"))
              + "</hh:numberings>")
BULLETS = ('<hh:bullets itemCnt="1"><hh:bullet id="1" char="●" useImage="0"><hh:paraHead level="0" align="LEFT" useInstWidth="0" '
           'autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="DIGIT" charPrIDRef="4294967295" '
           'checkable="0"/></hh:bullet></hh:bullets>')


def png(w, h, rgb=(200, 80, 40)):
    raw = b"".join(b"\x00" + bytes(rgb) * w for _ in range(h))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9))
            + chunk(b"IEND", b""))


PNG = png(60, 40)
PIC_W, PIC_H = 8504, 5669  # 30 mm x 20 mm

META = {"faces": FACES, "cs": CS, "pp": PP, "styles": STYLES, "numberings": NUMBERINGS, "bullets": BULLETS,
        "png": PNG.hex(), "pic": [PIC_W, PIC_H]}

# ---------------------------------------------------------------- case generation

END = {"runs": [["끝 문단 한글", 0]], "pp": 0, "st": 0}
# The product's unrelated edit for `repeat`: the first character of the last paragraph.
REPEAT = ("끝", "끗")
# The layout-neutral edit of swap cases: the character at this offset of the last paragraph (as hangul_axes.SWAP).
SWAP_AT = 5
# Paragraphs of the para and object documents: 20 of 150 characters, then END. With 함초롬바탕 10 pt and 160 % on A4,
# paragraph BOUNDARY is the last one that starts on page 1 in Hangul (checked by the oracle on every such input).
COUNT, LENGTH, BOUNDARY = 20, 150, 13


def doc(blocks, header=None, footer=None):
    return {"page": dict(A4), "header": header, "footer": footer, "blocks": blocks}


def gen_block(i, length=LENGTH, **extra):
    return dict({"runs": [[[i, length], 0]], "pp": 0, "st": 0}, **extra)


TEXT_DOC = doc([
    {"runs": [["앞 문단 한글", 0]], "pp": 0, "st": 0},
    {"runs": [["가나다라", 0], ["마바사아", 1], ["자차카타", 2], ["ABCDefgh", 3]], "pp": 0, "st": 0},
    {"table": {"rows": 2, "cols": 2, "cells": [[0, 0, [["셀가나다", 0], ["셀마바사", 1]]], [0, 1, [["r0c1", 0]]],
                                               [1, 0, [["r1c0", 0]]], [1, 1, [["r1c1", 0]]]]}},
    {"runs": [["각주 문단 한", 0]], "pp": 0, "st": 0, "note": "각주 내용 글"},
    {"runs": [["평문 문단 한글", 0]], "pp": 0, "st": 0},
    END,
], header="머리말 글자", footer="꼬리말 글자")


def text_cases():
    cases = []
    inserts = {"b1": [0, 4, 6, 8, 20], "b4": [3], "cell": [0, 4, 6, 8], "header": [3], "footer": [3], "note": [3]}
    ranges = {"b1": [[0, 2], [4, 6], [5, 7], [6, 8], [6, 10], [18, 20]], "b4": [[3, 5]], "cell": [[2, 4], [3, 5], [6, 8]],
              "header": [[1, 3]], "footer": [[1, 3]], "note": [[1, 3]]}
    where = {"b1": ("body", 1), "b4": ("body", 4), "cell": ("cell", 2), "header": ("header", None), "footer": ("footer", None),
             "note": ("note", 3)}
    for loc in inserts:
        kind, block = where[loc]
        edits = [("insert", a, a, "새") for a in inserts[loc]]
        edits += [("delete", a, b, "") for a, b in ranges[loc]]
        edits += [("replace", a, b, "새글") for a, b in ranges[loc]]
        for name, a, b, text in edits:
            edit = {"kind": "text", "where": kind, "block": block, "start": a, "end": b, "text": text}
            if kind == "cell":
                edit["cell"] = [0, 0]
            cases.append({"id": f"text/{loc}/{name}/{a}-{b}", "family": "text", "axes": {"where": loc, "edit": name, "range": [a, b]},
                          "doc": TEXT_DOC, "edit": edit})
    return cases


def para_doc(obj_at=None, obj=None):
    blocks = [gen_block(i) for i in range(COUNT)]
    if obj_at is not None:
        blocks[obj_at] = dict(blocks[obj_at], obj=obj)
    return doc(blocks + [END])


FORMATS = {
    "none": {}, "align-left": {"al": "LEFT"}, "align-center": {"al": "CENTER"}, "align-right": {"al": "RIGHT"},
    "align-distribute": {"al": "DISTRIBUTE"}, "left-2000": {"l": 2000}, "right-2000": {"r": 2000}, "indent-1000": {"in": 1000},
    "outdent-1000": {"in": -1000}, "line-pct100": {"ls": ["PERCENT", 100]}, "line-pct250": {"ls": ["PERCENT", 250]},
    "line-fixed2400": {"ls": ["FIXED", 2400]}, "prev-1000": {"pv": 1000}, "next-2000": {"nx": 2000}, "keep-next": {"kn": 1},
    "widow": {"wo": 1}, "break-before": {"pb": 1},
}


def para_cases():
    cases = []
    for name, change in FORMATS.items():
        for extent, blocks in (("one", [BOUNDARY]), ("three", [BOUNDARY - 1, BOUNDARY, BOUNDARY + 1])):
            if name == "none" and extent == "three":
                continue
            cases.append({"id": f"para/{name}/{extent}", "family": "para", "axes": {"format": name, "extent": extent},
                          "doc": para_doc(), "edit": {"kind": "para", "blocks": blocks, "set": change}})
    return cases


def style_cases():
    targets = {
        "plain": {"runs": [["대상 문단 글자", 0]], "pp": 0, "st": 0},
        "chars": {"runs": [["대상 ", 0], ["굵은 ", 1], ["큰 글자", 2]], "pp": 0, "st": 0},
        "para": {"runs": [["대상 문단 글자", 0]], "pp": 6, "st": 0},
        "both": {"runs": [["대상 ", 0], ["굵은 ", 1], ["큰 글자", 2]], "pp": 6, "st": 0},
    }
    cases = []
    for tname, target in targets.items():
        d = doc([{"runs": [["앞 문단 한글", 0]], "pp": 0, "st": 0}, target, {"runs": [["뒤 문단 한글", 0]], "pp": 0, "st": 0}, END])
        for sid, (sname, _, _, _) in enumerate(STYLES):
            cases.append({"id": f"style/{tname}/{sid}", "family": "style", "axes": {"target": tname, "style": sname}, "doc": d,
                          "edit": {"kind": "style", "blocks": [1], "style": sid}})
    d = doc([{"runs": [["앞 문단 한글", 0]], "pp": 0, "st": 0}, targets["chars"], {"runs": [["뒤 문단 한글", 0]], "pp": 0, "st": 0}, END])
    for sid in (2, 3):
        cases.append({"id": f"style/three/{sid}", "family": "style", "axes": {"target": "three", "style": STYLES[sid][0]}, "doc": d,
                      "edit": {"kind": "style", "blocks": [0, 1, 2], "style": sid}})
    return cases


LEVELS = [0, 1, 1, 2, 0, 1]


def number_doc(kind):
    blocks = []
    for i, level in enumerate(LEVELS):
        shape = {"outline": (2 + level, 2 + level), "number": (7 + level, 0), "bullet": (10, 0)}[kind]
        blocks.append({"runs": [[f"항목 {i} 글", 0]], "pp": shape[0], "st": shape[1]})
    return doc(blocks + [END])


def number_cases():
    cases = []
    for kind in ("outline", "number", "bullet"):
        edits = {"swap": {"kind": "swap"}, "insert": {"kind": "insert", "at": 2, "block": {"p": "새 문단 글", "st": 0}}}
        if kind != "bullet":
            edits["level"] = {"kind": "level", "block": 2, "level": 2, "list": kind}
        for name, edit in edits.items():
            cases.append({"id": f"number/{kind}/{name}", "family": "number", "axes": {"kind": kind, "edit": name},
                          "doc": number_doc(kind), "edit": edit})
    return cases


OBJECTS = {
    "inline": {"inline": 1, "vrel": "PARA", "hrel": "COLUMN", "voff": 0, "hoff": 0, "wrap": "TOP_AND_BOTTOM"},
    "para": {"inline": 0, "vrel": "PARA", "hrel": "COLUMN", "voff": 1000, "hoff": 2000, "wrap": "SQUARE"},
    "paper": {"inline": 0, "vrel": "PAPER", "hrel": "PAPER", "voff": 20000, "hoff": 10000, "wrap": "IN_FRONT_OF_TEXT"},
}


def object_cases():
    cases = []
    for oname, obj in OBJECTS.items():
        for where, j in (("early", 2), ("boundary", BOUNDARY)):
            edits = {
                "swap": {"kind": "swap"},
                "push": {"kind": "insert", "at": 1, "block": {"p": [90, 300], "st": 0}},
                "break": {"kind": "para", "blocks": [j - 1], "set": {"pb": 1}},
            }
            for ename, edit in edits.items():
                cases.append({"id": f"object/{oname}/{where}/{ename}", "family": "object", "axes": {"object": oname, "at": where, "edit": ename},
                              "doc": para_doc(j, obj), "edit": edit})
    return cases


INSERT_DOC = doc([gen_block(0), gen_block(1),
                  {"table": {"rows": 2, "cols": 2, "cells": [[r, c, [[f"r{r}c{c}", 0]]] for r in range(2) for c in range(2)]}},
                  gen_block(3), gen_block(4), END])


def insert_cases():
    blocks = {
        "p": {"p": "새 문단 한글 글자", "st": 0},
        "outline1": {"p": "새 개요 문단", "st": 2},
        "userstyle": {"p": "새 강조 문단", "st": 5},
        "pagebreak": {"p": "새 쪽 문단", "st": 0, "pb": 1},
        "table": {"table": {"rows": 2, "cols": 2, "cells": [[r, c, [[f"t{r}c{c}", 0]]] for r in range(2) for c in range(2)]}},
        "picture": {"pic": True},
        "section": {"section": {"landscape": 1}, "p": "새 구역 문단", "st": 0},
    }
    cases = []
    for name, block in blocks.items():
        for at in (0, 1, 2, 3, 5):
            if name == "section" and at in (0, 2):
                continue
            cases.append({"id": f"insert/{name}/{at}", "family": "insert", "axes": {"block": name, "at": at}, "doc": INSERT_DOC,
                          "edit": {"kind": "insert", "at": at, "block": block}})
    return cases


def all_cases():
    cases = text_cases() + para_cases() + style_cases() + number_cases() + object_cases() + insert_cases()
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    return cases


def run_text(text):
    return para_text(*text) if isinstance(text, list) else text


def block_text(block):
    return "".join(run_text(t) for t, _ in block.get("runs", []))


# ---------------------------------------------------------------- reading a saved HWPX into the observation

def first(el, tag):
    for e in el.iter(tag):
        return e
    return None


def as_int(v):
    return int(v) if v is not None else 0


def flag(v):
    return 1 if v in ("1", "true") else 0


class Head:
    def __init__(self, root):
        faces = {}
        for face in root.iter(H("fontface")):
            faces[face.get("lang")] = {f.get("id"): f.get("face") for f in face.findall(H("font"))}
        self.cs = {}
        for c in root.iter(H("charPr")):
            ref = c.find(H("fontRef"))
            ul = c.find(H("underline"))
            self.cs[c.get("id")] = [as_int(c.get("height")), 1 if c.find(H("bold")) is not None else 0,
                                    1 if c.find(H("italic")) is not None else 0, 1 if ul is not None and ul.get("type", "NONE") != "NONE" else 0,
                                    faces.get("HANGUL", {}).get(ref.get("hangul") if ref is not None else "0", ""),
                                    faces.get("LATIN", {}).get(ref.get("latin") if ref is not None else "0", "")]
        self.pp = {}
        for p in root.iter(H("paraPr")):
            align, head, brk = p.find(H("align")), p.find(H("heading")), p.find(H("breakSetting"))
            line = first(p, H("lineSpacing"))
            vals = [as_int((first(p, C(k)) if first(p, C(k)) is not None else ET.Element("x")).get("value")) for k in ("intent", "left", "right", "prev", "next")]
            self.pp[p.get("id")] = ([align.get("horizontal") if align is not None else "JUSTIFY"] + vals
                                    + [line.get("type") if line is not None else "PERCENT", as_int(line.get("value")) if line is not None else 160,
                                       flag(brk.get("keepWithNext")) if brk is not None else 0, flag(brk.get("widowOrphan")) if brk is not None else 0,
                                       head.get("type") if head is not None else "NONE", as_int(head.get("level")) if head is not None else 0],
                                    flag(brk.get("pageBreakBefore")) if brk is not None else 0)
        self.st = {s.get("id"): s.get("name") for s in root.iter(H("style"))}


def merge_runs(runs):
    out = []
    for n, cs in runs:
        if n == 0:
            continue
        if out and out[-1][1] == cs:
            out[-1][0] += n
        else:
            out.append([n, cs])
    return out


def obj_obs(el):
    pos, sz = el.find(T("pos")), el.find(T("sz"))
    return [el.tag.split("}")[1], as_int(pos.get("treatAsChar")), pos.get("vertRelTo"), pos.get("horzRelTo"), as_int(pos.get("vertOffset")),
            as_int(pos.get("horzOffset")), el.get("textWrap"), as_int(sz.get("width")) if sz is not None else 0,
            as_int(sz.get("height")) if sz is not None else 0]


def sub_paras(sub, head):
    return [list(para_obs(p, head, None)[k] for k in ("t", "runs")) for p in sub.findall(T("p"))] if sub is not None else []


def para_obs(p, head, subs):
    """One paragraph: its text, runs, shape, style, page break, section start, tables and drawing objects. Header, footer
    and footnote paragraphs go to `subs` (None inside them and in table cells, where they are not collected)."""
    text, runs, tables, objs, sec = [], [], [], [], 0
    for run in p.findall(T("run")):
        cs = head.cs[run.get("charPrIDRef", "0")]
        for ch in run:
            if ch.tag == T("t"):
                s = "".join(ch.itertext())
                text.append(s)
                runs.append([len(s), cs])
            elif ch.tag == T("tbl"):
                tables.append(table_obs(ch, head))
            elif ch.tag == T("secPr"):
                sec = 1
            elif ch.tag == T("ctrl"):
                for c in ch:
                    kind = {T("header"): "header", T("footer"): "footer", T("footNote"): "note"}.get(c.tag)
                    if kind and subs is not None:
                        subs[kind].extend(sub_paras(c.find(T("subList")), head))
            elif ch.find(T("pos")) is not None:
                objs.append(obj_obs(ch))
    shape, pbb = head.pp[p.get("paraPrIDRef", "0")]
    out = {"t": "".join(text), "runs": merge_runs(runs), "pp": shape, "st": head.st.get(p.get("styleIDRef", "0"), ""),
           "pb": 1 if flag(p.get("pageBreak")) or pbb else 0}
    if tables:
        out["tbl"] = tables
    if objs:
        out["obj"] = objs
    if sec:
        out["sec"] = 1
    return out


def table_obs(tbl, head):
    cells = []
    for tr in tbl.findall(T("tr")):
        for tc in tr.findall(T("tc")):
            addr, span = tc.find(T("cellAddr")), tc.find(T("cellSpan"))
            cells.append([as_int(addr.get("rowAddr")), as_int(addr.get("colAddr")), as_int(span.get("rowSpan")), as_int(span.get("colSpan")),
                          sub_paras(tc.find(T("subList")), head)])
    cells.sort(key=lambda c: (c[0], c[1]))
    return {"rows": as_int(tbl.get("rowCnt")), "cols": as_int(tbl.get("colCnt")), "cells": cells}


def section_names(z):
    names = [n for n in z.namelist() if n.startswith("Contents/section") and n.endswith(".xml")]
    return sorted(names, key=lambda n: int(n[len("Contents/section"):-4]))


def observe(path):
    with zipfile.ZipFile(path) as z:
        head = Head(ET.fromstring(z.read("Contents/header.xml")))
        secs, blocks, subs = [], [], {"header": [], "footer": [], "note": []}
        for name in section_names(z):
            root = ET.fromstring(z.read(name))
            page = first(root, T("pagePr"))
            margin = page.find(T("margin")) if page is not None else None
            secs.append([as_int(page.get("width")), as_int(page.get("height")), page.get("landscape")]
                        + [as_int(margin.get(k)) for k in ("left", "right", "top", "bottom")] if page is not None else [])
            blocks.extend(para_obs(p, head, subs) for p in root.findall(T("p")))
    return {"secs": secs, "blocks": blocks, "subs": subs}


def canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def obs_sha(obs):
    return hashlib.sha256(canonical(obs).encode("utf-8")).hexdigest()


def parts_sha(path):
    """Hash of every part of an input, by name: what the Rust builder hashes."""
    h = hashlib.sha256()
    with zipfile.ZipFile(path) as z:
        for name in sorted(z.namelist()):
            h.update(name.encode() + b"\0" + z.read(name) + b"\0")
    return h.hexdigest()


def first_diff(a, b):
    if a == b:
        return None
    for k in ("secs", "subs"):
        if a[k] != b[k]:
            return f"{k}: {json.dumps(a[k], ensure_ascii=False)[:300]} / {json.dumps(b[k], ensure_ascii=False)[:300]}"
    if len(a["blocks"]) != len(b["blocks"]):
        return f"{len(a['blocks'])} / {len(b['blocks'])} blocks: {[x['t'][:12] for x in a['blocks']]} / {[x['t'][:12] for x in b['blocks']]}"
    for i, (x, y) in enumerate(zip(a["blocks"], b["blocks"])):
        if x != y:
            return f"block {i}: {json.dumps(x, ensure_ascii=False)[:400]} / {json.dumps(y, ensure_ascii=False)[:400]}"
    return "?"


# ---------------------------------------------------------------- Hangul side

class Hangul2(ha.Hangul):
    def para_shape(self, change):
        """Hangul's 문단 모양 on the paragraph at the caret. HParaShape takes margins, spacing and a fixed line pitch in
        twice the HwpUnitChar value (what Hangul then writes to hp:case)."""
        h = self.hwp
        ps = h.HParameterSet.HParaShape
        h.HAction.GetDefault("ParagraphShape", ps.HSet)
        names = {"l": "LeftMargin", "r": "RightMargin", "in": "Indentation", "pv": "PrevSpacing", "nx": "NextSpacing"}
        for key, value in change.items():
            if key == "al":
                ps.AlignType = {"JUSTIFY": 0, "LEFT": 1, "RIGHT": 2, "CENTER": 3, "DISTRIBUTE": 4}[value]
            elif key in names:
                setattr(ps, names[key], 2 * value)
            elif key == "ls":
                ps.LineSpacingType = {"PERCENT": 0, "FIXED": 1}[value[0]]
                ps.LineSpacing = value[1] if value[0] == "PERCENT" else 2 * value[1]
            elif key == "kn":
                ps.KeepWithNext = value
            elif key == "wo":
                ps.WidowOrphan = value
            elif key == "pb":
                ps.PagebreakBefore = value
            elif key == "level":
                ps.Level = value
            else:
                raise Harness(f"unknown paragraph change {key}")
        if not h.HAction.Execute("ParagraphShape", ps.HSet):
            raise Refused("ParagraphShape")

    def apply_style(self, sid):
        h = self.hwp
        ps = h.HParameterSet.HStyle
        h.HAction.GetDefault("Style", ps.HSet)
        ps.Apply = sid
        # Applying the style a paragraph already has, to a paragraph with direct formatting, asks with a Yes/No box
        # whether to reset the shapes to the style; Hangul's answer for the measurement is Yes (0x10, apply the style).
        # No (0x20) makes the action fail; a box left open hangs the hidden window.
        old = h.SetMessageBoxMode(0x10)
        try:
            if not h.HAction.Execute("Style", ps.HSet):
                raise Refused("Style")
        finally:
            h.SetMessageBoxMode(old)

    def at_para(self, index, end=False):
        h = self.hwp
        h.SetPos(0, index, 0)
        if h.GetPos()[:2] != (0, index):
            raise Harness(f"paragraph {index} not reached: {h.GetPos()}")
        if end:
            self.run("MoveParaEnd")

    def list_of(self, text):
        """The list id (header, footer, footnote) whose text is `text`."""
        h = self.hwp
        for lst in range(1, 16):
            h.SetPos(lst, 0, 0)
            if h.GetPos()[0] != lst:
                continue
            self.run("MoveSelListEnd")
            got = h.GetTextFile("UNICODE", "saveblock")
            self.run("Cancel")
            if got is not None and got.replace("\r\n", "").endswith(text):
                return lst
        raise Harness(f"no list holds {text!r}")

    def caret_at(self, lst, para, steps):
        h = self.hwp
        h.SetPos(lst, para, 0)
        if h.GetPos()[:2] != (lst, para):
            raise Harness(f"list {lst} paragraph {para} not reached: {h.GetPos()}")
        for _ in range(steps):
            self.run("MoveRight")

    def pages(self, count):
        """First and last page (KeyIndicator's printed page) of each body paragraph."""
        h = self.hwp
        out = []
        for i in range(count):
            self.at_para(i)
            start = h.KeyIndicator()[3]
            self.run("MoveParaEnd")
            out.append([start, h.KeyIndicator()[3]])
        h.SetPos(0, count, 0)
        if h.GetPos()[:2] == (0, count):
            raise Harness(f"Hangul has more than {count} body paragraphs")
        return out

    def object_pages(self):
        """[paragraph, page] of the anchor of every drawing object in the body (pictures and shapes: `gso`)."""
        h = self.hwp
        out = []
        c = h.HeadCtrl
        while c is not None:
            if c.CtrlID == "gso":
                anchor = c.GetAnchorPos(0)
                if anchor.Item("List") == 0:
                    h.SetPosBySet(anchor)
                    out.append([anchor.Item("Para"), h.KeyIndicator()[3]])
            c = c.Next
        return out

    def labels(self, blocks):
        """The numbering label Hangul shows before each body paragraph (its text export holds it)."""
        lines = self.hwp.GetTextFile("UNICODE", "").split("\r\n")
        while lines and lines[-1] == "":
            lines.pop()
        if len(lines) != len(blocks):
            raise Harness(f"text export has {len(lines)} lines for {len(blocks)} paragraphs")
        out = []
        for line, b in zip(lines, blocks):
            if not line.endswith(b["t"]):
                raise Harness(f"line {line!r} does not end with the paragraph text {b['t']!r}")
            out.append(line[:len(line) - len(b["t"])].strip())
        return out


def apply_text(h, case, setup):
    e = case["edit"]
    if e["where"] == "body":
        h.caret_at(0, e["block"], e["start"])
    elif e["where"] == "cell":
        h.goto(*e["cell"])
        h.run("MoveListBegin")
        lst, para, _ = h.hwp.GetPos()
        h.caret_at(lst, para, e["start"])
    else:
        text = {"header": case["doc"]["header"], "footer": case["doc"]["footer"], "note": setup["subs"]["note"][0][0] if setup["subs"]["note"] else None}[e["where"]]
        lst = h.list_of(text.strip() if e["where"] == "note" else text)
        # A footnote paragraph starts with its number (one control), then the text.
        h.caret_at(lst, 0, e["start"] + (1 if e["where"] == "note" else 0))
    for _ in range(e["end"] - e["start"]):
        h.run("MoveSelRight")
    if e["end"] > e["start"] and not e["text"]:
        if not h.run("Delete"):
            raise Refused("Delete")
    elif e["text"]:
        h.insert_text(e["text"])
    h.run("Cancel")


def edited_text(e, text):
    return text[:e["start"]] + e["text"] + text[e["end"]:]


def insert_block(h, e, scratch):
    at, block = e["at"], e["block"]
    if at == 0:
        h.at_para(0)
        h.run("BreakPara")
        h.at_para(0, end=True)
    else:
        h.at_para(at - 1, end=True)
        h.run("BreakPara")
    if "p" in block:
        h.insert_text(run_text(block["p"]))
        if "st" in block:
            h.apply_style(block["st"])
        if block.get("pb"):
            if at == 0:
                raise Refused("a page break before the first paragraph")
            h.at_para(at - 1, end=True)
            if not h.run("BreakPage"):
                raise Refused("BreakPage")
        if "section" in block:
            # BreakSection at the end of a paragraph makes the next paragraph start the new section (no new
            # paragraph), as BreakPage does for a page; the caret moves there and the page setup applies to it.
            h.at_para(at - 1, end=True)
            if not h.run("BreakSection"):
                raise Refused("BreakSection")
            sd = h.hwp.HParameterSet.HSecDef
            h.hwp.HAction.GetDefault("PageSetup", sd.HSet)
            sd.PageDef.Landscape = block["section"]["landscape"]
            sd.HSet.SetItem("ApplyTo", 2)
            if not h.hwp.HAction.Execute("PageSetup", sd.HSet):
                raise Refused("PageSetup")
    elif "table" in block:
        ts = h.hwp.HParameterSet.HTableCreation
        h.hwp.HAction.GetDefault("TableCreate", ts.HSet)
        ts.Rows, ts.Cols = block["table"]["rows"], block["table"]["cols"]
        if not h.hwp.HAction.Execute("TableCreate", ts.HSet):
            raise Refused("TableCreate")
        for k, (_, _, runs) in enumerate(block["table"]["cells"]):
            if k:
                h.run("TableRightCell")
            h.insert_text("".join(t for t, _ in runs))
        h.run("Cancel")
    elif "pic" in block:
        path = os.path.join(scratch, "picture.png")
        with open(path, "wb") as f:
            f.write(PNG)
        if not h.hwp.InsertPicture(path, True, 1, False, False, 0, 30, 20):
            raise Refused("InsertPicture")
        h.run("Cancel")
    else:
        raise Harness(f"unknown block {block}")


def apply_edit(h, case, setup, scratch):
    """Hangul's own edit, and the check that it landed where the spec says (else Harness)."""
    e = case["edit"]
    blocks = setup["blocks"]
    kind = e["kind"]
    if kind == "text":
        apply_text(h, case, setup)
    elif kind == "swap":
        last = len(blocks) - 1
        h.caret_at(0, last, SWAP_AT)
        h.run("MoveSelRight")
        h.insert_text(ha.SWAP[1])
        h.run("Cancel")
    elif kind == "para":
        for b in e["blocks"]:
            h.at_para(b)
            h.para_shape(e["set"])
    elif kind == "style":
        for b in e["blocks"]:
            h.at_para(b)
            h.apply_style(e["style"])
    elif kind == "level":
        h.at_para(e["block"])
        if e["list"] == "outline":
            h.apply_style(2 + e["level"])
        else:
            h.para_shape({"level": e["level"]})
    elif kind == "insert":
        insert_block(h, e, scratch)
    else:
        raise Harness(f"unknown edit {kind}")


def check_edit(case, setup, result):
    e = case["edit"]
    sb, rb = setup["blocks"], result["blocks"]
    kind = e["kind"]
    if kind == "insert":
        if len(rb) != len(sb) + 1:
            raise Harness(f"Hangul's insert gave {len(rb)} paragraphs for {len(sb)}: {[b['t'][:10] for b in rb]}")
        new = rb[e["at"]]
        block = e["block"]
        if "p" in block and new["t"] != run_text(block["p"]):
            raise Harness(f"inserted paragraph reads {new['t']!r}")
        if "st" in block and new["st"] != STYLES[block["st"]][0]:
            raise Harness(f"inserted paragraph has style {new['st']!r}")
        if block.get("pb") and not new["pb"]:
            raise Harness("the inserted paragraph does not start a page")
        if "table" in block:
            got = [[p[0] for p in c[4]] for c in new.get("tbl", [{}])[0].get("cells", [])]
            want = [["".join(t for t, _ in runs)] for _, _, runs in block["table"]["cells"]]
            if got != want:
                raise Harness(f"inserted table holds {got}")
        if "pic" in block and not any(o[0] == "pic" for o in new.get("obj", [])):
            raise Harness(f"inserted picture not in its paragraph: {new}")
        if "section" in block and len(result["secs"]) != 2:
            raise Harness(f"{len(result['secs'])} sections after BreakSection")
        return
    if len(rb) != len(sb):
        raise Harness(f"Hangul's edit gave {len(rb)} paragraphs for {len(sb)}")
    if kind == "swap":
        want = sb[-1]["t"][:SWAP_AT] + ha.SWAP[1] + sb[-1]["t"][SWAP_AT + 1:]
        if rb[-1]["t"] != want:
            raise Harness(f"last paragraph reads {rb[-1]['t']!r}, want {want!r}")
    elif kind == "text" and e["where"] in ("body",):
        want = edited_text(e, sb[e["block"]]["t"])
        if rb[e["block"]]["t"] != want:
            raise Harness(f"paragraph reads {rb[e['block']]['t']!r}, want {want!r}")
    elif kind == "text" and e["where"] == "cell":
        cell = lambda bl: bl["tbl"][0]["cells"][0][4][0][0]
        if cell(rb[e["block"]]) != edited_text(e, cell(sb[e["block"]])):
            raise Harness(f"cell reads {cell(rb[e['block']])!r}")
    elif kind == "text":
        key = e["where"]
        got, was = result["subs"][key][0][0], setup["subs"][key][0][0]
        if got != edited_text(e, was):
            raise Harness(f"{key} reads {got!r}, want {edited_text(e, was)!r}")
    elif kind == "para":
        names = {"al": 0, "in": 1, "l": 2, "r": 3, "pv": 4, "nx": 5, "kn": 8, "wo": 9}
        for b in e["blocks"]:
            for key, value in e["set"].items():
                if key == "pb":
                    ok = rb[b]["pb"] == value
                elif key == "ls":
                    ok = rb[b]["pp"][6:8] == value
                else:
                    ok = rb[b]["pp"][names[key]] == value
                if not ok:
                    raise Harness(f"paragraph {b} after {key}={value}: {rb[b]['pp']} pb {rb[b]['pb']}")
    elif kind == "style":
        for b in e["blocks"]:
            if rb[b]["st"] != STYLES[e["style"]][0]:
                raise Harness(f"paragraph {b} has style {rb[b]['st']!r}")
    elif kind == "level":
        if rb[e["block"]]["pp"][11] != e["level"]:
            raise Harness(f"paragraph {e['block']} level {rb[e['block']]['pp']}")


def layout_family(case):
    return case["family"] in ("para", "object", "insert")


def measure_case(h, case, product, scratch):
    source = product["input_file"]
    temp = os.path.join(scratch, "hangul.hwpx")
    answer = {}
    h.open(source)
    if os.path.exists(temp):
        os.remove(temp)
    if not h.hwp.SaveAs(os.path.abspath(temp), "HWPX", ""):
        raise Harness("Hangul did not save HWPX")
    setup = observe(temp)
    written = observe(source)
    if setup != written:
        raise Harness(f"Hangul reads the input differently: {first_diff(setup, written)}")
    h.open(source)
    if case["family"] == "para":
        base = h.pages(len(setup["blocks"]))
        if not (base[BOUNDARY][0] == 1 and base[BOUNDARY + 1][0] == 2):
            raise Harness(f"paragraph {BOUNDARY} is not the last one starting on page 1: {base}")
        h.open(source)
    try:
        apply_edit(h, case, setup, scratch)
    except Refused as e:
        h.run("Cancel")
        answer["refused"] = str(e)
    if os.path.exists(temp):
        os.remove(temp)
    if not h.hwp.SaveAs(os.path.abspath(temp), "HWPX", ""):
        raise Harness("Hangul did not save HWPX")
    result = observe(temp)
    if "refused" not in answer:
        check_edit(case, setup, result)
    answer["obs"] = result
    count = len(result["blocks"])
    if layout_family(case):
        answer["pages"] = h.pages(count)
        answer["objects"] = h.object_pages()
    if case["family"] in ("style", "number"):
        answer["labels"] = h.labels(result["blocks"])
    out = product.get("output_file")
    if out:
        read = {"sha": product["output_sha"]}
        mine = observe(out)
        read["obs_sha"] = obs_sha(mine)
        try:
            h.open(out)
            if os.path.exists(temp):
                os.remove(temp)
            if not h.hwp.SaveAs(os.path.abspath(temp), "HWPX", ""):
                raise Harness("Hangul did not save the product's file as HWPX")
            got = observe(temp)
            read["obs"] = "same" if got == mine else got
            h.open(out)
            n = len(got["blocks"])
            if layout_family(case):
                read["pages"] = h.pages(n)
                read["objects"] = h.object_pages()
            if case["family"] in ("style", "number"):
                read["labels"] = h.labels(got["blocks"])
        except Harness as e:
            read["error"] = str(e)
        answer["product_read"] = read
    return answer


def load_jsonl(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def measure(work, out, prefix):
    lines_in = load_jsonl(os.path.join(work, "specs.jsonl"))
    specs = lines_in[1:]
    products = {p["id"]: p for p in load_jsonl(os.path.join(work, "product-hwpx.jsonl"))}
    missing = [c["id"] for c in specs if c["id"] not in products]
    if missing:
        raise SystemExit(f"{len(missing)} cases have no product files; run hangul_axes2_write_inputs first: {missing[:3]}")
    old = {}
    if prefix and os.path.exists(out):
        old = {c["id"]: c for c in load_jsonl(out)[1:]}
    h = Hangul2()
    scratch = tempfile.mkdtemp(prefix="hangul-axes2-")
    meta = dict(lines_in[0]["meta"], hangul=h.hwp.Version, module=h.module, measured=datetime.date.today().isoformat(),
                generator="tests/hangul-oracle/hangul_axes2.py", cases=0)
    lines = []
    try:
        for i, case in enumerate(specs, start=1):
            if prefix and not case["id"].startswith(tuple(prefix.split(","))):
                if case["id"] in old:
                    lines.append(json.dumps(old[case["id"]], ensure_ascii=False))
                continue
            product = products[case["id"]]
            case["input_sha"] = product["input_sha"]
            if parts_sha(product["input_file"]) != product["input_sha"]:
                raise SystemExit(f"{case['id']}: the input file does not match its recorded hash")
            h.deadline = time.time() + 90
            try:
                case["hangul"] = measure_case(h, case, product, scratch)
            except Exception as e:
                if not h.killed:
                    print("failed case", case["id"], flush=True)
                    raise
                print("hung case", case["id"], e, flush=True)
                case["hangul"] = {"hang": True}
                h = Hangul2()
            h.deadline = None
            lines.append(json.dumps(case, ensure_ascii=False))
            if i % 20 == 0:
                print(f"{i}/{len(specs)}", flush=True)
    finally:
        h.close()
        time.sleep(1)
        shutil.rmtree(scratch, ignore_errors=True)
    meta["cases"] = len(lines)
    print("cell walks repeated:", h.retries)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join([json.dumps({"meta": meta}, ensure_ascii=False)] + lines) + "\n")
    print(f"{len(lines)} cases -> {out}")


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    command, work = sys.argv[1], sys.argv[2]
    if command == "specs":
        os.makedirs(work, exist_ok=True)
        cases = all_cases()
        with open(os.path.join(work, "specs.jsonl"), "w", encoding="utf-8", newline="\n") as f:
            f.write(json.dumps({"meta": META}, ensure_ascii=False) + "\n")
            f.write("".join(json.dumps(c, ensure_ascii=False) + "\n" for c in cases))
        print(f"{len(cases)} specs -> {work}")
    elif command == "measure":
        measure(work, sys.argv[3], sys.argv[4] if len(sys.argv) > 4 else None)
    else:
        raise SystemExit(f"unknown command {command}")


if __name__ == "__main__":
    main()
