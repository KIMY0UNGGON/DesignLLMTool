//! Word's text watermark (record 435, `watermark.rs`): a gallery entry is written in every header a page shows as Word writes
//! it, replaces the watermark already there, is drawn, and 워터마크 제거 takes it out of every header and keeps the paragraphs.

use designllm_contracts::{Artifact, EngineAdapter, EngineContext, Operation, Primitive};
use designllm_package::Package;

use crate::engine::DocxEngine;
use crate::template;
use crate::word_axes::{Assets, Product};
use crate::write;

const ROOT: &str = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#;
const SECT: &str = r#"<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>"#;
const REL_HEADER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
const CT_HEADER: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml";

/// The blank package with `body` as its body, the header parts `headers` (`word/{name}`, related as `rId{name}`), and
/// `w:trackRevisions` when `track`.
fn docx(body: &str, headers: &[(&str, &str)], track: bool) -> Vec<u8> {
    let mut package = Package::open(&template::blank_package(None, "Test").unwrap()).unwrap();
    package.set_part(write::MAIN_DOCUMENT_PART, format!("{ROOT}<w:body>{body}</w:body></w:document>").into_bytes()).unwrap();
    let rels_name = "word/_rels/document.xml.rels";
    let mut rels = String::from_utf8(package.part(rels_name).unwrap().to_vec()).unwrap();
    let mut types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
    for (name, xml) in headers {
        package.set_part(&format!("word/{name}"), format!(r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{xml}</w:hdr>"#).into_bytes()).unwrap();
        rels = rels.replace("</Relationships>", &format!(r#"<Relationship Id="rId{name}" Type="{REL_HEADER}" Target="{name}"/></Relationships>"#));
        types = types.replace("</Types>", &format!(r#"<Override PartName="/word/{name}" ContentType="{CT_HEADER}"/></Types>"#));
    }
    package.set_part(rels_name, rels.into_bytes()).unwrap();
    package.set_part("[Content_Types].xml", types.into_bytes()).unwrap();
    if track {
        let settings = r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:trackRevisions/></w:settings>"#;
        package.set_part("word/settings.xml", settings.as_bytes().to_vec()).unwrap();
    }
    package.encode().unwrap()
}

fn change(product: &Product, assets: &Assets, artifact: &Artifact, operation: Operation) -> Result<Artifact, String> {
    let ctx = EngineContext { assets, renderer: &product.renderer };
    let next = DocxEngine.prepare_change(artifact, &[operation], &ctx).map_err(|e| e.message)?.artifact;
    let blocking: Vec<_> = DocxEngine.validate(&next, &ctx).into_iter().filter(|d| d.blocking).collect();
    assert!(blocking.is_empty(), "{blocking:?}");
    Ok(next)
}

fn watermark(text: Option<&str>, horizontal: bool) -> Operation {
    Operation::SetWatermark { text: text.map(str::to_string), horizontal }
}

/// The saved document part and the saved header parts (name, XML), in name order.
fn saved(product: &Product, assets: &Assets, artifact: &Artifact) -> (String, Vec<(String, String)>) {
    let bytes = product.save(artifact, assets).unwrap();
    if let Ok(folder) = std::env::var("DLT_WATERMARK_OUT") {
        let name = std::thread::current().name().unwrap_or("saved").rsplit("::").next().unwrap_or("saved").to_owned();
        let mut path = std::path::Path::new(&folder).join(format!("{name}.docx"));
        for k in 2.. {
            if !path.exists() {
                break;
            }
            path.set_file_name(format!("{name}_{k}.docx"));
        }
        std::fs::write(path, &bytes).unwrap();
    }
    let package = Package::open(&bytes).unwrap();
    let document = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
    let mut headers: Vec<(String, String)> = package
        .names()
        .iter()
        .filter(|n| n.starts_with("word/header"))
        .map(|n| (n.clone(), String::from_utf8(package.part(n).unwrap().to_vec()).unwrap()))
        .collect();
    headers.sort();
    (document, headers)
}

fn count(xml: &str, needle: &str) -> usize {
    xml.matches(needle).count()
}

/// The values of `attribute="…"` in `xml`, in order.
fn values(xml: &str, attribute: &str) -> Vec<String> {
    let key = format!(r#"{attribute}=""#);
    xml.split(key.as_str()).skip(1).map(|rest| rest[..rest.find('"').unwrap()].to_string()).collect()
}

/// 초안 1 in a document without a header: a new default header holding Word's block content control, paragraph and run; the
/// page draws the WordArt; 기밀 2 replaces it; 워터마크 제거 keeps the paragraph; other strings, removing nothing and Track
/// Changes are refused.
#[test]
fn a_gallery_watermark_is_written_as_word_writes_it_replaced_and_removed() {
    let product = Product::new();
    let assets = Assets::default();
    let body = format!(r#"<w:p><w:r><w:t>Alpha beta.</w:t></w:r></w:p><w:sectPr>{SECT}</w:sectPr>"#);
    let artifact = product.open(&docx(&body, &[], false), &assets).unwrap();

    let draft = change(&product, &assets, &artifact, watermark(Some("초안"), false)).unwrap();
    let (document, headers) = saved(&product, &assets, &draft);
    assert_eq!(headers.len(), 1, "{headers:?}");
    let header = &headers[0].1;
    assert!(document.contains(r#"<w:sectPr><w:headerReference w:type="default" r:id="#), "{document}");
    assert!(header.contains(r#"xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:w10="urn:schemas-microsoft-com:office:word""#), "{header}");
    let expected = concat!(
        r#"<w:sdt><w:sdtPr><w:id w:val="-2090522254"/><w:docPartObj><w:docPartGallery w:val="Watermarks"/><w:docPartUnique/></w:docPartObj></w:sdtPr>"#,
        r#"<w:sdtContent><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:pict><v:shapetype id="_x0000_t136" "#
    );
    assert!(header.contains(expected), "{header}");
    let shape = concat!(
        r##"<v:shape id="PowerPlusWaterMarkObject356913767" o:spid="_x0000_s1025" type="#_x0000_t136" style="position:absolute;left:0;text-align:left;margin-left:0;margin-top:0;"##,
        r#"width:412.4pt;height:247.45pt;rotation:315;z-index:-251658240;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin" "#,
        r#"o:allowincell="f" fillcolor="silver" stroked="f"><v:fill opacity=".5"/><v:textpath style="font-family:&quot;Malgun Gothic&quot;;font-size:1pt" string="초안"/>"#,
        r#"<w10:wrap anchorx="margin" anchory="margin"/></v:shape></w:pict></w:r></w:p></w:sdtContent></w:sdt></w:hdr>"#
    );
    assert!(header.contains(shape), "{header}");
    if product.layout_fonts {
        let scene = product.layout(&draft, &assets).unwrap();
        let paths = scene.pages[0].primitives.iter().filter(|p| matches!(p, Primitive::Path { .. })).count();
        assert_eq!(paths, 1, "the watermark is drawn");
    }

    // 기밀 2 replaces it: one watermark, horizontal.
    let secret = change(&product, &assets, &draft, watermark(Some("기밀"), true)).unwrap();
    let (_, headers) = saved(&product, &assets, &secret);
    let header = &headers[0].1;
    assert_eq!(count(header, "PowerPlusWaterMarkObject"), 1, "{header}");
    assert_eq!(count(header, "<w:sdt>"), 1, "{header}");
    assert!(header.contains(r#"width:468pt;height:117pt;z-index:"#) && header.contains(r#"string="기밀""#) && !header.contains("rotation"), "{header}");

    // 워터마크 제거: the paragraph stays.
    let removed = change(&product, &assets, &secret, watermark(None, false)).unwrap();
    let (_, headers) = saved(&product, &assets, &removed);
    let header = &headers[0].1;
    assert_eq!(count(header, "PowerPlusWaterMarkObject") + count(header, "<w:sdt"), 0, "{header}");
    assert!(header.contains(r#"<w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:p></w:hdr>"#), "{header}");

    let error = change(&product, &assets, &removed, watermark(None, false)).unwrap_err();
    assert!(error.contains("no watermark"), "{error}");
    let error = change(&product, &assets, &artifact, watermark(Some("비밀"), false)).unwrap_err();
    assert!(error.contains("기밀, 복사 금지, 초안, 예제, 급함, 긴급"), "{error}");
    let tracked = product.open(&docx(&body, &[], true), &assets).unwrap();
    let error = change(&product, &assets, &tracked, watermark(Some("초안"), false)).unwrap_err();
    assert!(error.contains("Track Changes"), "{error}");

    let reopened = product.open(&product.save(&removed, &assets).unwrap(), &assets).unwrap();
    assert!(product.save(&reopened, &assets).is_ok());
}

/// Two sections: the first with a first page (`w:titlePg`) and a default header holding text, the second with a header of its
/// own. The watermark goes at the start of each existing header's first paragraph (Word's control around the run, after the
/// paragraph's properties), into a new first-page header, with numbers no other watermark has; 워터마크 제거 takes the three
/// out and leaves the headers' text.
#[test]
fn every_header_a_page_shows_gets_the_watermark_and_loses_it() {
    let product = Product::new();
    let assets = Assets::default();
    let body = format!(
        concat!(
            r#"<w:p><w:r><w:t>First.</w:t></w:r></w:p><w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="rIdheader1.xml"/>{s}<w:titlePg/></w:sectPr></w:pPr></w:p>"#,
            r#"<w:p><w:r><w:t>Second.</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdheader2.xml"/>{s}</w:sectPr>"#
        ),
        s = SECT
    );
    let headers = [
        ("header1.xml", r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p>"#),
        ("header2.xml", r#"<w:p><w:r><w:t>Two</w:t></w:r></w:p>"#),
    ];
    let artifact = product.open(&docx(&body, &headers, false), &assets).unwrap();
    let marked = change(&product, &assets, &artifact, watermark(Some("긴급"), false)).unwrap();
    let (document, saved_headers) = saved(&product, &assets, &marked);
    assert_eq!(saved_headers.len(), 3, "a first-page header is added: {saved_headers:?}");
    assert!(document.contains(r#"<w:headerReference w:type="first" r:id="#), "{document}");
    let all: String = saved_headers.iter().map(|(_, xml)| xml.as_str()).collect();
    assert_eq!(count(&all, "PowerPlusWaterMarkObject"), 3, "{all}");
    let head = &saved_headers.iter().find(|(name, _)| name == "word/header1.xml").unwrap().1;
    assert!(head.contains(r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:sdt><w:sdtPr><w:id w:val="#), "{head}");
    assert!(head.contains(r#"</w:pict></w:r></w:sdtContent></w:sdt><w:r><w:t>Head</w:t></w:r></w:p>"#), "{head}");
    let two = &saved_headers.iter().find(|(name, _)| name == "word/header2.xml").unwrap().1;
    assert!(two.contains(r#"<w:p><w:sdt><w:sdtPr>"#) && two.contains(r#"</w:sdt><w:r><w:t>Two</w:t></w:r></w:p>"#), "{two}");
    let mut spids = values(&all, "o:spid");
    spids.sort();
    spids.dedup();
    assert_eq!(spids.len(), 3, "{spids:?}");
    let mut names = values(&all, "<v:shape id");
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 3, "{names:?}");
    let mut controls: Vec<String> = all.split("<w:sdtPr><w:id w:val=\"").skip(1).map(|r| r[..r.find('"').unwrap()].to_string()).collect();
    controls.sort();
    controls.dedup();
    assert_eq!(controls.len(), 3, "{controls:?}");
    assert!(all.contains(r#"width:439.9pt;height:219.95pt;rotation:315;"#), "{all}");

    let removed = change(&product, &assets, &marked, watermark(None, false)).unwrap();
    let (_, saved_headers) = saved(&product, &assets, &removed);
    let all: String = saved_headers.iter().map(|(_, xml)| xml.as_str()).collect();
    assert_eq!(count(&all, "PowerPlusWaterMarkObject") + count(&all, "<w:sdt"), 0, "{all}");
    assert!(all.contains(r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p>"#), "{all}");
    assert!(all.contains(r#"<w:p><w:r><w:t>Two</w:t></w:r></w:p>"#), "{all}");
}
