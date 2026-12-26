"""What Hangul does to a floating table or picture when the text around its anchor is deleted or joined (record 488).

    python -I floating_edits.py WORK          builds each case, presses its keys in a hidden Hangul, prints the paragraphs saved
    python -I floating_edits.py --open FILE.. opens saved files in a hidden Hangul, prints the paragraphs it saves again

A paragraph prints as (alignment, text with `[tbl]` / `[pic]` where an object is anchored). Runs under the lock in
DLT_HANGUL_LOCK, as tests/hangul-oracle/floating_objects.py does.
"""
import os
import sys
import time
import zipfile
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "..", "tests", "hangul-oracle"))
import floating_objects as fo  # noqa: E402
from hangul_axes import Hangul  # noqa: E402

HP = "{http://www.hancom.co.kr/hwpml/2011/paragraph}"
HH = "{http://www.hancom.co.kr/hwpml/2011/head}"
T, P = fo.T, fo.P

# (name, paragraphs after the file's own empty first one, the paragraph alignments, keys). Alignment: 1 left, 2 right, 3 centre.
CASES = [
    ("join_object_only_first", [[T()], ["다라"]], (3, 2), "back:2"),
    ("join_text_first_object_second", [["가나"], [T(), "다라"]], (3, 2), "back:2"),
    ("join_empty_first_object_second", [[""], [T(), "다라"]], (3, 2), "back:2"),
    ("join_both_object_only", [[T()], [P()]], (3, 2), "back:2"),
    ("join_text_first_object_only_second", [["가나"], [T()]], (3, 2), "back:2"),
    ("join_object_mid_second", [["가나"], ["다", P(), "라"]], (3, 2), "back:2"),
    ("delete_key_joins", [["가나", T()], ["다라"]], (3, 2), "delete:1"),
    ("select_paragraph_delete", [["가나", T(), "다라"], ["마바"]], (3, 2), "select:1"),
    ("select_paragraph_type", [["가나", P(), "다라"], ["마바"]], (3, 2), "type:1"),
    ("select_across_delete", [["가나", T(), "다라"], ["마바"]], (3, 2), "across:1"),
    ("select_object_delete", [["가나", T(), "다라"], ["마바"]], (3, 2), "object"),
]


def paragraphs(path):
    with zipfile.ZipFile(path) as z:
        head = ET.fromstring(z.read("Contents/header.xml"))
        body = ET.fromstring(z.read("Contents/section0.xml"))
    align = {p.get("id"): p.find(HH + "align").get("horizontal") for p in head.iter(HH + "paraPr")}
    out = []
    for p in body.findall(HP + "p"):
        text = ""
        for run in p.findall(HP + "run"):
            for child in run:
                kind = child.tag.split("}")[1]
                if kind == "t":
                    text += "".join(child.itertext())
                elif kind in ("tbl", "pic"):
                    text += "[" + kind + "]"
        out.append((align[p.get("paraPrIDRef")], text))
    return out


def shape(h, para, align):
    hwp = h.hwp
    hwp.SetPos(0, para, 0)
    pset = hwp.HParameterSet.HParaShape
    hwp.HAction.GetDefault("ParagraphShape", pset.HSet)
    pset.HSet.SetItem("AlignType", align)
    hwp.HAction.Execute("ParagraphShape", pset.HSet)


def press(h, keys):
    name, _, para = keys.partition(":")
    hwp = h.hwp
    if name == "object":
        ctrl = hwp.HeadCtrl
        while ctrl is not None and ctrl.CtrlID != "tbl":
            ctrl = ctrl.Next
        hwp.DeleteCtrl(ctrl)
        return
    hwp.SetPos(0, int(para), 0)
    h.run("MoveParaBegin")
    if name == "back":
        h.run("DeleteBack")
    elif name == "delete":
        h.run("MoveParaEnd")
        h.run("Delete")
    else:
        h.run("MoveSelParaEnd")
        if name == "across":
            h.run("MoveSelNextParaBegin")
            h.run("MoveSelRight")
        if name == "type":
            h.insert_text("새")
        else:
            h.run("Delete")


def main(argv):
    opening = argv[1] == "--open"
    fo.acquire_lock()
    h = None
    try:
        h = Hangul()
        h.hwp.SetMessageBoxMode(0x00011011)  # answers OK or Yes to a question, so none waits on screen
        if opening:
            for path in argv[2:]:
                h.deadline = time.time() + 90
                h.open(path)
                out = path + ".again.hwpx"
                h.save_hwpx(out)
                print(os.path.basename(path), paragraphs(out))
            return
        os.makedirs(argv[1], exist_ok=True)
        for name, paras, aligns, keys in CASES:
            path = os.path.join(argv[1], name + ".hwpx")
            fo.build_case({"id": name, "paras": paras}, path)
            h.deadline = time.time() + 90
            h.open(path)
            for i, align in enumerate(aligns):
                shape(h, i + 1, align)
            press(h, keys)
            out = os.path.join(argv[1], name + "_hangul.hwpx")
            h.save_hwpx(out)
            print(name, paragraphs(out)[1:])
    finally:
        if h is not None:
            h.deadline = None
            h.close()
        fo.release_lock()


if __name__ == "__main__":
    main(sys.argv)
