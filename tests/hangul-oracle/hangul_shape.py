# -*- coding: utf-8 -*-
"""Hancom Hangul's rules for character decorations, paragraph styles, lists and text typed at a run boundary.

    python -I tests/hangul-oracle/hangul_shape.py measure WORK docs/office/hangul-shape.jsonl [id-prefix]
    python -I tests/hangul-oracle/hangul_shape.py read OUT.jsonl FILE...

`measure` builds one base document in Hangul (WORK/base.hwpx), runs every case of `CASES` on it with Hangul's own menu
actions and writes one line per case: the paragraphs Hangul saved (text, runs, paragraph shape, style) and the label
Hangul shows before each paragraph. Each result is also kept as WORK/<id>.hwpx and WORK/<id>.hwp, so the product can
open files Hangul made. `read` opens given files (HWPX or HWP) in Hangul and writes the same observation of each.

A paragraph shape is [head type, level, id, align, indent, left, right, before, after]; a run is [length, shape] with
shape = height, then the names of what is on. The margins are those of the hp:case branch.
"""
import json
import os
import re
import sys
import time
import zipfile
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import hangul_axes2 as h2  # noqa: E402
from hangul_axes import Harness  # noqa: E402

H, T, C = h2.H, h2.T, h2.C
LOCK = os.environ.get("DLT_HANGUL_LOCK")
SLOT = "hshape"

# Paragraph 0 holds the section controls. 1: four shapes, 2: plain, 3-7: list lines, 8: end.
TEXTS = ["머리", "가나다라마바사아자차카타파하갸냐", "평문 문단 한글", "항목 하나", "항목 둘", "항목 셋", "항목 넷", "항목 다섯", "끝 문단"]


def style_of(name):
    return ("style", name)


# Steps: ("sel", para, start, end), ("paras", first, last), ("at", para, offset), ("run", action), ("type", text), ("style", name)
def on(para, *actions):
    return [("at", para, 1)] + [("run", a) for a in actions]


def three(first, last, *actions):
    return [("paras", first, last)] + [("run", a) for a in actions]


UL, ST, SUP, SUB = "CharShapeUnderline", "CharShapeCenterline", "CharShapeSuperscript", "CharShapeSubscript"
NUM, BUL, OUT = "PutParaNumber", "PutBullet", "PutOutlineNumber"
DOWN, UP = "ParaNumberBulletLevelDown", "ParaNumberBulletLevelUp"


def chars(*actions, rng=(1, 4), para=2):
    steps = []
    for a in actions:
        steps += [("sel", para, *rng), ("run", a)]
    return steps


CASES = {
    "none": [],
    # characters: on, off, crossed
    "char/underline": chars(UL), "char/underline-off": chars(UL, UL),
    "char/strike": chars(ST), "char/strike-off": chars(ST, ST),
    "char/super": chars(SUP), "char/super-off": chars(SUP, SUP),
    "char/sub": chars(SUB), "char/sub-off": chars(SUB, SUB),
    "char/super-sub": chars(SUP, SUB), "char/sub-super": chars(SUB, SUP),
    "char/all": chars(UL, ST, SUP, "CharShapeBold"),
    "char/half-on": [("sel", 2, 1, 3), ("run", UL), ("sel", 2, 1, 5), ("run", UL)],
    "char/mixed-runs": chars(UL, rng=(2, 14), para=1),
    # styles
    "style/decorated": chars(UL) + [("sel", 2, 5, 7), ("run", SUP), ("at", 2, 0), style_of("강조 문단")],
    "style/decorated-back": [("at", 2, 0), style_of("강조 문단"), ("sel", 2, 1, 3), ("run", UL), ("at", 2, 0), style_of("바탕글")],
    "style/runs": [("at", 1, 0), style_of("강조 문단")],
    "style/runs-outline": [("at", 1, 0), style_of("개요 1")],
    "style/runs-back": [("at", 1, 0), style_of("강조 문단"), ("at", 1, 0), style_of("바탕글")],
    "style/numbered-to-user": on(3, NUM) + [style_of("강조 문단")],
    "style/numbered-to-outline": on(3, NUM) + [style_of("개요 2")],
    "style/outline-to-plain": [("at", 3, 0), style_of("개요 2"), ("at", 3, 0), style_of("바탕글")],
    "style/outline-level-to-user": [("at", 3, 0), style_of("개요 1"), ("run", DOWN), style_of("강조 문단")],
    "style/centred-to-outline": [("at", 3, 0), ("run", "ParagraphShapeAlignCenter"), style_of("개요 1")],
    # The style the paragraph already has.
    "style/again-outline": [("at", 3, 0), style_of("개요 1"), ("run", "ParagraphShapeAlignCenter"), ("sel", 3, 1, 3), ("run", UL), ("at", 3, 0), style_of("개요 1")],
    "style/again-numbered": on(3, NUM) + [("run", "ParagraphShapeAlignCenter"), style_of("바탕글")],
    "style/again-runs": [("at", 1, 0), style_of("바탕글")],
    # lists
    "list/number": on(3, NUM), "list/number-off": on(3, NUM, NUM),
    "list/number-three": three(3, 5, NUM), "list/number-three-off-middle": three(3, 5, NUM) + on(4, NUM),
    "list/number-next": on(3, NUM) + on(4, NUM),
    "list/number-gap": on(3, NUM) + on(5, NUM),
    "list/number-far": three(3, 4, NUM) + three(6, 7, NUM),
    "list/number-above": on(5, NUM) + on(3, NUM),
    "list/bullet": on(3, BUL), "list/bullet-off": on(3, BUL, BUL), "list/bullet-three": three(3, 5, BUL),
    "list/number-to-bullet": three(3, 5, NUM) + on(4, BUL),
    "list/bullet-to-number": three(3, 5, BUL) + on(4, NUM),
    "list/outline": on(3, OUT), "list/outline-off": on(3, OUT, OUT),
    "list/outline-style-number": [("at", 3, 0), style_of("개요 1"), ("run", NUM)],
    "list/outline-style-off": [("at", 3, 0), style_of("개요 1"), ("run", OUT)],
    "list/level": three(3, 7, NUM) + on(4, DOWN) + on(5, DOWN) + on(6, DOWN, DOWN),
    "list/level-up": three(3, 5, NUM) + on(4, DOWN, UP), "list/level-up-top": on(3, NUM, UP),
    "list/level-deep": on(3, NUM, *([DOWN] * 11)),
    "list/level-off-on": on(3, NUM, DOWN, NUM, NUM),
    "list/bullet-level": three(3, 5, BUL) + on(4, DOWN) + on(5, DOWN, DOWN),
    "list/plain-level": on(3, DOWN), "list/outline-level": [("at", 3, 0), style_of("개요 1"), ("run", DOWN)],
    "list/outline-level-up": [("at", 3, 0), style_of("개요 2"), ("run", UP)],
    "list/margin": [("at", 3, 1), ("para", {"l": 2000, "in": -1000}), ("run", NUM)],
    "list/outdent": [("at", 3, 1), ("para", {"l": 2000, "in": -1000})], "list/outdent-number": [("at", 3, 1), ("para", {"in": -1000}), ("run", NUM)],
    "list/indent-number": [("at", 3, 1), ("para", {"in": 1000}), ("run", NUM)],
    "list/level-seven": on(3, NUM, *([DOWN] * 6)), "list/level-off": on(3, NUM, DOWN, NUM),
    "list/centred": [("at", 3, 1), ("run", "ParagraphShapeAlignCenter"), ("run", BUL)],
    "list/edge-outline-bullet": [("at", 3, 0), style_of("개요 1"), ("run", BUL)],
    "list/edge-indent-bullet": [("at", 3, 1), ("para", {"in": 1000}), ("run", BUL)],
    "list/edge-outdent-bullet": [("at", 3, 1), ("para", {"l": 2000, "in": -1000}), ("run", BUL)],
    "list/edge-outline-up": [("at", 3, 0), style_of("개요 1"), ("run", UP)], "list/edge-plain-up": on(3, UP),
    "list/edge-enter-margin": [("at", 3, 1), ("para", {"l": 2000}), ("run", NUM), ("run", "MoveParaEnd"), ("run", "BreakPara"), ("type", "새 항목")],
    "list/edge-enter-bullet": on(3, BUL) + [("run", "MoveParaEnd"), ("run", "BreakPara"), ("type", "새 항목")],
    "list/edge-enter-outline": [("at", 3, 0), style_of("개요 2"), ("run", "MoveParaEnd"), ("run", "BreakPara"), ("type", "새 항목")],
    "list/edge-enter-empty": on(3, NUM) + [("run", "MoveParaEnd"), ("run", "BreakPara"), ("run", "BreakPara")],
    "list/enter": on(3, NUM) + [("run", "MoveParaEnd"), ("run", "BreakPara"), ("type", "새 항목")],
    # replaced text: paragraph 1 has runs 0-4 plain, 4-8 bold, 8-12 14 pt, 12-16 italic
    **{f"type/{a}-{b}": [("sel", 1, a, b), ("type", "새글")] for a, b in [(0, 2), (0, 4), (0, 6), (4, 6), (4, 8), (4, 10), (5, 7), (6, 8), (8, 12), (14, 16), (12, 16), (0, 16)]},
    **{f"type/at-{a}": [("at", 1, a), ("type", "새글")] for a in (0, 4, 16)},
    **{f"find/{word}": [("replace", word, "새글")] for word in ("가나", "마바", "라마", "사아자", "가나다라", "마바사아")},
    "find/longer": [("replace", "라마", "새글자임")],
    "find/shorter": [("replace", "다라마", "새")],
}


class Shape(h2.Hangul2):
    def select(self, para, start, end):
        self.caret_at(0, para, start)
        for _ in range(end - start):
            self.run("MoveSelRight")

    def step(self, step, styles):
        kind, args = step[0], step[1:]
        if kind == "sel":
            self.select(*args)
        elif kind == "paras":
            self.caret_at(0, args[0], 0)
            for _ in range(args[1] - args[0]):
                self.run("MoveSelNextParaBegin")
            self.run("MoveSelParaEnd")
        elif kind == "at":
            self.run("Cancel")
            self.caret_at(0, args[0], args[1])
        elif kind == "run":
            if not self.run(args[0]):
                return f"{args[0]} refused"
        elif kind == "type":
            self.insert_text(args[0])
        elif kind == "para":
            self.para_shape(args[0])
        elif kind == "style":
            self.apply_style(styles[args[0]])
        elif kind == "replace":
            self.run("Cancel")
            self.hwp.SetPos(0, 0, 0)
            ps = self.hwp.HParameterSet.HFindReplace
            self.hwp.HAction.GetDefault("AllReplace", ps.HSet)
            ps.FindString, ps.ReplaceString = args
            ps.IgnoreMessage, ps.Direction = 1, 0
            self.hwp.HAction.Execute("AllReplace", ps.HSet)  # returns False although it replaced
        else:
            raise Harness(f"unknown step {kind}")
        return None

    def save(self, path, fmt):
        if os.path.exists(path):
            os.remove(path)
        if not self.hwp.SaveAs(os.path.abspath(path), fmt, ""):
            raise Harness(f"Hangul did not save {path}")


def header(path):
    with zipfile.ZipFile(path) as z:
        return z.read("Contents/header.xml").decode("utf-8")


def char_shapes(root):
    out = {}
    for c in root.iter(H("charPr")):
        ul, st = c.find(H("underline")), c.find(H("strikeout"))
        names = [k for k in ("bold", "italic", "supscript", "subscript") if c.find(H(k)) is not None]
        if ul is not None and ul.get("type", "NONE") != "NONE":
            names.append(f"ul:{ul.get('type')}:{ul.get('shape')}:{ul.get('color')}")
        if st is not None and st.get("shape", "NONE") != "NONE":
            names.append(f"st:{st.get('shape')}:{st.get('color')}")
        out[c.get("id")] = [int(c.get("height"))] + names
    return out


def observe(path):
    with zipfile.ZipFile(path) as z:
        root = ET.fromstring(z.read("Contents/header.xml"))
        body = [ET.fromstring(z.read(n)) for n in h2.section_names(z)]
    cs = char_shapes(root)
    pp = {}
    for p in root.iter(H("paraPr")):
        head = h2.first(p, H("heading"))  # levels 8-10 stand in an hp:switch, their hp:case first
        margins = [h2.as_int((h2.first(p, C(k)) if h2.first(p, C(k)) is not None else ET.Element("x")).get("value")) for k in ("intent", "left", "right", "prev", "next")]
        pp[p.get("id")] = [head.get("type"), int(head.get("level")), int(head.get("idRef")), p.find(H("align")).get("horizontal")] + margins
    st = {s.get("id"): s.get("name") for s in root.iter(H("style"))}
    paras = []
    for sec in body:
        for p in sec.findall(T("p")):
            text, runs = "", []
            for r in p.findall(T("run")):
                s = "".join("".join(t.itertext()) for t in r.findall(T("t")))
                text += s
                runs.append([len(s), cs[r.get("charPrIDRef")]])
            if not text:
                runs = [[0, r[1]] for r in runs[-1:]]
                paras.append({"t": text, "runs": runs, "pp": pp[p.get("paraPrIDRef")], "st": st[p.get("styleIDRef")]})
                continue
            paras.append({"t": text, "runs": h2.merge_runs(runs), "pp": pp[p.get("paraPrIDRef")], "st": st[p.get("styleIDRef")]})
    return paras


def add_style(path):
    """Adds the user style 강조 문단 (12 pt bold underlined, centred, 10 pt before) to the base file."""
    with zipfile.ZipFile(path) as z:
        parts = [(i, z.read(i.filename)) for i in z.infolist()]
    xml = header(path)

    def append(tag, item, source, change):
        nonlocal xml
        block = re.search(rf"<hh:{tag} itemCnt=\"(\d+)\">(.*?)</hh:{tag}>", xml, re.S)
        count = int(block.group(1))
        one = change(re.search(rf"<hh:{item} id=\"{source}\".*?(?:</hh:{item}>)", block.group(2), re.S).group(0).replace(f'id="{source}"', f'id="{count}"', 1))
        xml = xml[:block.start()] + f'<hh:{tag} itemCnt="{count + 1}">{block.group(2)}{one}</hh:{tag}>' + xml[block.end():]
        return count

    normal = re.search(r'<hh:style id="0"[^>]*paraPrIDRef="(\d+)"[^>]*charPrIDRef="(\d+)"', xml)
    cid = append("charProperties", "charPr", normal.group(2), lambda x: re.sub(r'height="\d+"', 'height="1200"', x, count=1)
                 .replace('<hh:underline type="NONE"', '<hh:bold/><hh:underline type="BOTTOM"'))
    pid = append("paraProperties", "paraPr", normal.group(1), lambda x: re.sub(r'horizontal="\w+"', 'horizontal="CENTER"', x, count=1)
                 .replace('<hc:prev value="0"', '<hc:prev value="1000"', 1).replace('<hc:prev value="0"', '<hc:prev value="2000"', 1))
    block = re.search(r'<hh:styles itemCnt="(\d+)">(.*?)</hh:styles>', xml, re.S)
    n = int(block.group(1))
    style = f'<hh:style id="{n}" type="PARA" name="강조 문단" engName="Emphasis" paraPrIDRef="{pid}" charPrIDRef="{cid}" nextStyleIDRef="{n}" langID="1042" lockForm="0"/>'
    xml = xml[:block.start()] + f'<hh:styles itemCnt="{n + 1}">{block.group(2)}{style}</hh:styles>' + xml[block.end():]
    with zipfile.ZipFile(path, "w") as z:
        for info, data in parts:
            z.writestr(info, xml.encode("utf-8") if info.filename == "Contents/header.xml" else data)


def build_base(h, path):
    h.hwp.Clear(1)
    for i, text in enumerate(TEXTS):
        if i:
            h.run("BreakPara")
        h.insert_text(text)
    for a, b, action in ((4, 8, "CharShapeBold"), (12, 16, "CharShapeItalic")):
        h.select(1, a, b)
        h.run(action)
    h.select(1, 8, 12)
    ps = h.hwp.HParameterSet.HCharShape
    h.hwp.HAction.GetDefault("CharShape", ps.HSet)
    ps.Height = 1400
    h.hwp.HAction.Execute("CharShape", ps.HSet)
    h.run("Cancel")
    h.save(path, "HWPX")
    add_style(path)


def labels(h, paras):
    try:
        return h.labels(paras)
    except Harness as e:
        return str(e)


def take_lock():
    for _ in range(60):
        try:
            os.mkdir(LOCK)
            with open(os.path.join(LOCK, "owner.txt"), "w") as f:
                f.write(SLOT)
            return
        except FileExistsError:
            time.sleep(5)
    raise SystemExit("the Hangul lock is held")


def drop_lock():
    os.remove(os.path.join(LOCK, "owner.txt"))
    os.rmdir(LOCK)


def new_shapes(base, path):
    """The header entries of `path` that `base` does not have (charPr, paraPr, numbering, bullet), ids left out."""
    def entries(p):
        return {re.sub(r'^(<hh:\w+) id="\d+"', r"\1", m.group(0)) for tag in ("charPr", "paraPr", "numbering", "bullet")
                for m in re.finditer(rf"<hh:{tag} id=.*?</hh:{tag}>", header(p), re.S)}
    return sorted(entries(path) - entries(base))


def measure(work, out, prefix):
    os.makedirs(work, exist_ok=True)
    h, lines = Shape(), []
    try:
        base = os.path.join(work, "base.hwpx")
        h.deadline = time.time() + 60
        build_base(h, base)
        with zipfile.ZipFile(base) as z:
            ids = {s.get("name"): int(s.get("id")) for s in ET.fromstring(z.read("Contents/header.xml")).iter(H("style"))}
        for name, steps in CASES.items():
            if not name.startswith(prefix):
                continue
            h.deadline = time.time() + 60
            line = {"id": name}
            try:
                h.open(base)
                notes = [n for n in (h.step(s, ids) for s in steps) if n]
                if notes:
                    line["notes"] = notes
                h.run("Cancel")
                saved = os.path.join(work, name.replace("/", "_"))
                h.save(saved + ".hwpx", "HWPX")
                h.save(saved + ".hwp", "HWP")
                line["paras"] = observe(saved + ".hwpx")
                line["labels"] = labels(h, line["paras"])
                line["new"] = new_shapes(base, saved + ".hwpx")
            except Exception as e:  # recorded, not hidden: the case has no answer
                line["error"] = f"{type(e).__name__}: {e}"
            lines.append(line)
    finally:
        h.close()
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        for line in lines:
            f.write(json.dumps(line, ensure_ascii=False) + "\n")
    print(len(lines), "cases,", sum("error" in l for l in lines), "errors")


def read(out, files):
    h = Shape()
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        try:
            for path in files:
                h.deadline = time.time() + 60
                line = {"file": os.path.basename(path)}
                try:
                    h.open(path)
                    temp = os.path.abspath(out) + ".tmp.hwpx"
                    h.save(temp, "HWPX")
                    line["paras"] = observe(temp)
                    line["labels"] = labels(h, line["paras"])
                    os.remove(temp)
                except Exception as e:
                    line["error"] = f"{type(e).__name__}: {e}"
                f.write(json.dumps(line, ensure_ascii=False) + "\n")
        finally:
            h.close()


def compare(measured, seen):
    """Hangul's reading of the program's files against its own files of the same cases (shapes, styles, list labels)."""
    want = {l["id"].replace("/", "_"): l for l in map(json.loads, open(measured, encoding="utf-8"))}
    bad = total = 0
    for line in map(json.loads, open(seen, encoding="utf-8")):
        total += 1
        case = want[os.path.splitext(line["file"])[0]]
        if "error" in line:
            bad += 1
            print(line["file"], line["error"])
            continue
        rows = [(i, a, b) for i, (a, b) in enumerate(zip(case["paras"], line["paras"])) if a != b]
        if rows or len(case["paras"]) != len(line["paras"]) or case["labels"] != line["labels"]:
            bad += 1
            print(line["file"], *(f"\n  {i} Hangul  {a}\n  {i} program {b}" for i, a, b in rows[:2]))
            if case["labels"] != line["labels"]:
                print("  labels", case["labels"], line["labels"])
    print(total, "files,", bad, "different")


def main():
    if sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    if LOCK:
        take_lock()
    try:
        if sys.argv[1] == "measure":
            measure(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) > 4 else "")
        else:
            read(sys.argv[2], sys.argv[3:])
    finally:
        if LOCK:
            drop_lock()


if __name__ == "__main__":
    main()
