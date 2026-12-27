//! XML fragments shared by fixture replay and the Windows measurement tool.
use super::esc;
use serde_json::{json, Value};
/// The numbers of the objects written so far.
#[derive(Default)]
pub(super) struct Written {
    objects: u32,
    tables: usize,
}

fn field(o: &Value, name: &str, default: i64) -> i64 {
    o[name].as_i64().unwrap_or(default)
}

fn word<'a>(o: &'a Value, name: &str, default: &'a str) -> &'a str {
    o[name].as_str().unwrap_or(default)
}

fn placing(o: &Value) -> String {
    let margin = |i: usize| o["om"][i].as_i64().unwrap_or(0);
    format!(
        r#"<hp:pos treatAsChar="{}" affectLSpacing="0" flowWithText="{}" allowOverlap="{}" holdAnchorAndSO="0" vertRelTo="{}" horzRelTo="{}" vertAlign="{}" horzAlign="{}" vertOffset="{}" horzOffset="{}"/><hp:outMargin left="{}" right="{}" top="{}" bottom="{}"/>"#,
        field(o, "treat", 0),
        field(o, "fwt", 1),
        field(o, "ao", 0),
        word(o, "vrel", "PARA"),
        word(o, "hrel", "PARA"),
        word(o, "va", "TOP"),
        word(o, "ha", "LEFT"),
        field(o, "vo", 0),
        field(o, "ho", 0),
        margin(0),
        margin(1),
        margin(2),
        margin(3)
    )
}

fn object(o: &Value, written: &mut Written) -> String {
    written.objects += 1;
    let id = written.objects;
    let head = format!(
        r#"id="{}" zOrder="{id}" textWrap="{}" textFlow="{}" lock="0" dropcapstyle="None""#,
        100_000_000 + id,
        word(o, "wrap", "TOP_AND_BOTTOM"),
        word(o, "flow", "BOTH_SIDES")
    );
    if o["kind"] == "pic" {
        let (w, h) = (field(o, "w", 12000), field(o, "h", 8000));
        // Hangul opens a picture without its matrices but fails when it saves it.
        let matrix =
            |name: &str| format!(r#"<hc:{name} e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>"#);
        let turned = format!(
            r#"<hp:rotationInfo angle="0" centerX="{}" centerY="{}" rotateimage="1"/><hp:renderingInfo>{}</hp:renderingInfo>"#,
            w / 2,
            h / 2,
            ["transMatrix", "scaMatrix", "rotMatrix"]
                .map(matrix)
                .concat()
        );
        return format!(
            r#"<hp:pic {head} numberingType="PICTURE" href="" groupLevel="0" instid="{id}" reverse="0"><hp:offset x="0" y="0"/><hp:orgSz width="{w}" height="{h}"/><hp:curSz width="0" height="0"/><hp:flip horizontal="0" vertical="0"/>{turned}<hp:imgRect><hc:pt0 x="0" y="0"/><hc:pt1 x="{w}" y="0"/><hc:pt2 x="{w}" y="{h}"/><hc:pt3 x="0" y="{h}"/></hp:imgRect><hp:imgClip left="0" right="32" top="0" bottom="32"/><hp:inMargin left="0" right="0" top="0" bottom="0"/><hp:imgDim dimwidth="32" dimheight="32"/><hc:img binaryItemIDRef="image1" bright="0" contrast="0" effect="REAL_PIC" alpha="0"/><hp:effects/><hp:sz width="{w}" widthRelTo="ABSOLUTE" height="{h}" heightRelTo="ABSOLUTE" protect="0"/>{}</hp:pic>"#,
            placing(o)
        );
    }
    let fill = 3 + written.tables;
    written.tables += 1;
    let (count, cols, width, pad) = (
        field(o, "rows", 2),
        field(o, "cols", 2),
        field(o, "w", 20000),
        field(o, "pad", 0),
    );
    let height = |r: i64| {
        o["heights"][r as usize]
            .as_i64()
            .unwrap_or(field(o, "rh", 5000))
    };
    let mut body = String::new();
    for r in 0..count {
        body.push_str("<hp:tr>");
        for c in 0..cols {
            let label = format!("{} R{r}C{c}", word(o, "tag", "T"));
            let paras = match o["cells"][format!("{r},{c}")].as_array() {
                Some(paras) => paras.iter().map(|p| paragraph(p, 0, written)).collect(),
                None => paragraph(&json!([label]), 0, written),
            };
            let header = i32::from(r == 0 && (o["hdr"] == true || o["hdr"] == 1));
            body.push_str(&format!(
                r#"<hp:tc name="" header="{header}" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="{fill}"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="{}" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">{paras}</hp:subList><hp:cellAddr colAddr="{c}" rowAddr="{r}"/><hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="{}" height="{}"/><hp:cellMargin left="141" right="141" top="141" bottom="141"/></hp:tc>"#,
                word(o, "valign", "TOP"), width / cols, height(r)
            ));
        }
        body.push_str("</hp:tr>");
    }
    format!(
        r#"<hp:tbl {head} numberingType="NONE" pageBreak="{}" repeatHeader="{}" rowCnt="{count}" colCnt="{cols}" cellSpacing="0" borderFillIDRef="{fill}" noAdjust="0"><hp:sz width="{width}" widthRelTo="ABSOLUTE" height="{}" heightRelTo="ABSOLUTE" protect="0"/>{}<hp:inMargin left="{pad}" right="{pad}" top="{pad}" bottom="{pad}"/>{body}</hp:tbl>"#,
        word(o, "pb", "CELL"),
        field(o, "rep", 0),
        (0..count).map(height).sum::<i64>(),
        placing(o)
    )
}

pub(super) fn paragraph(items: &Value, id: usize, written: &mut Written) -> String {
    let runs: String = items
        .as_array()
        .unwrap()
        .iter()
        .map(|item| match item.as_str() {
            Some(text) => format!(
                r#"<hp:run charPrIDRef="0"><hp:t>{}</hp:t></hp:run>"#,
                esc(text)
            ),
            None => format!(
                r#"<hp:run charPrIDRef="0">{}</hp:run>"#,
                object(item, written)
            ),
        })
        .collect();
    let runs = if runs.is_empty() {
        r#"<hp:run charPrIDRef="0"><hp:t></hp:t></hp:run>"#.to_string()
    } else {
        runs
    };
    format!(
        r#"<hp:p id="{id}" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">{runs}</hp:p>"#
    )
}
