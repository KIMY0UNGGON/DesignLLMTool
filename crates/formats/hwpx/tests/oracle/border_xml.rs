//! Paragraph border fragments shared by fixture replay and Windows measurements.
use serde_json::Value;
pub(super) fn n(value: &Value) -> i64 {
    value.as_i64().unwrap()
}

pub(super) fn border_fill(id: usize, p: &Value) -> String {
    let side = |name: &str, letter: char| {
        let kind = if p["sides"].as_str().unwrap().contains(letter) {
            p["kind"].as_str().unwrap()
        } else {
            "NONE"
        };
        format!(
            r#"<hh:{name} type="{kind}" width="{} mm" color="{}"/>"#,
            p["width"].as_str().unwrap(),
            p["color"].as_str().unwrap()
        )
    };
    let brush = p["fill"].as_str().map_or(String::new(), |fill| format!(r##"<hc:fillBrush><hc:winBrush faceColor="{fill}" hatchColor="#999999" alpha="0"/></hc:fillBrush>"##));
    format!(
        r##"<hh:borderFill id="{id}" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>{}{}{}{}<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/>{brush}</hh:borderFill>"##,
        side("leftBorder", 'L'),
        side("rightBorder", 'R'),
        side("topBorder", 'T'),
        side("bottomBorder", 'B')
    )
}

pub(super) fn para_shape(id: usize, fill: usize, p: &Value) -> String {
    // `hp:default` holds twice the values of `hp:case`.
    let margin = |k: i64| {
        let value =
            |name: &str, v: &Value| format!(r#"<hc:{name} value="{}" unit="HWPUNIT"/>"#, n(v) * k);
        format!(
            r#"<hh:margin>{}{}{}{}{}</hh:margin><hh:lineSpacing type="PERCENT" value="{}" unit="HWPUNIT"/>"#,
            value("intent", &p["margins"][2]),
            value("left", &p["margins"][0]),
            value("right", &p["margins"][1]),
            value("prev", &p["space"][0]),
            value("next", &p["space"][1]),
            n(&p["line"])
        )
    };
    let o = &p["offsets"];
    format!(
        r#"<hh:paraPr id="{id}" tabPrIDRef="0" condense="0" fontLineHeight="0" snapToGrid="1" suppressLineNumbers="0" checked="0"><hh:align horizontal="JUSTIFY" vertical="BASELINE"/><hh:heading type="NONE" idRef="0" level="0"/><hh:breakSetting breakLatinWord="KEEP_WORD" breakNonLatinWord="KEEP_WORD" widowOrphan="0" keepWithNext="0" keepLines="0" pageBreakBefore="0" lineWrap="BREAK"/><hh:autoSpacing eAsianEng="0" eAsianNum="0"/><hp:switch><hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">{}</hp:case><hp:default>{}</hp:default></hp:switch><hh:border borderFillIDRef="{fill}" offsetLeft="{}" offsetRight="{}" offsetTop="{}" offsetBottom="{}" connect="{}" ignoreMargin="{}"/></hh:paraPr>"#,
        margin(1),
        margin(2),
        n(&o[0]),
        n(&o[1]),
        n(&o[2]),
        n(&o[3]),
        n(&p["connect"]),
        n(&p["ignore"])
    )
}

/// A one-cell table with no paragraph space contributed by the table itself.
pub(super) fn one_cell(body: &str) -> String {
    format!(
        r#"<hp:tbl id="100000001" zOrder="1" textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" numberingType="NONE" pageBreak="CELL" repeatHeader="0" rowCnt="1" colCnt="1" cellSpacing="0" borderFillIDRef="1" noAdjust="0"><hp:sz width="30000" widthRelTo="ABSOLUTE" height="1000" heightRelTo="ABSOLUTE" protect="0"/><hp:pos treatAsChar="1" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="PARA" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/><hp:outMargin left="0" right="0" top="0" bottom="0"/><hp:inMargin left="0" right="0" top="0" bottom="0"/><hp:tr><hp:tc name="" header="0" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="1"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">{body}</hp:subList><hp:cellAddr colAddr="0" rowAddr="0"/><hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="30000" height="1000"/><hp:cellMargin left="141" right="141" top="141" bottom="141"/></hp:tc></hp:tr></hp:tbl>"#
    )
}
