//! Package for a new, empty document. The bytes are a real DOCX package built with the shared package
//! helper. A new document is opened from these bytes like an imported file, so every later save is a
//! patch of an original package.

use designllm_contracts::{DltError, DltResult, PageSetup, Size, Style, EMU_PER_MM};
use designllm_package::opc::{CT_CORE_PROPS, CT_EXT_PROPS, REL_CORE_PROPS, REL_EXT_PROPS};
use designllm_package::xml::escape_text;
use designllm_package::Package;

use crate::tree::{NS_A, NS_PIC, NS_R, NS_W, NS_WP};
use crate::units;
use crate::write::{
    CONTENT_TYPES_PART, CT_DOCUMENT_MAIN, CT_STYLES, DOCUMENT_RELS_PART, MAIN_DOCUMENT_PART, REL_OFFICE_DOCUMENT, REL_STYLES,
    STYLES_PART,
};

pub const DOCX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

const CT_SETTINGS: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml";
const REL_SETTINGS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings";
const CT_THEME: &str = "application/vnd.openxmlformats-officedocument.theme+xml";
const REL_THEME: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme";
const THEME_PART: &str = "word/theme/theme1.xml";
/// Office theme fonts (Word 2013 and later). `minorHAnsi` resolves to Calibri and `minorEastAsia` (script Hang) to 맑은 고딕.
const MAJOR_LATIN: &str = "Calibri Light";
const MINOR_LATIN: &str = "Calibri";
const HANG_FONT: &str = "맑은 고딕";
/// The compatibility mode of Word 2013 and later, as Word 2016 writes it in a new blank document (its other `w:compatSetting`
/// entries are left out: the product does not model them). Without it Word opens the document in compatibility mode 12 and
/// places its tables by the older rule (`table_rows::legacy_tables`). In `CT_Settings` `w:compat` follows `w:defaultTabStop`.
const COMPAT: &str = r#"<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat>"#;

/// Builds a blank document package with the given page setup (EMU values, applied as twips) and title.
pub fn blank_package(size: Option<Size>, title: &str) -> DltResult<Vec<u8>> {
    let page = match size {
        Some(size) => {
            if !size.valid() {
                return Err(DltError::invalid("page size must be positive and within 10 m"));
            }
            size
        }
        None => Size::a4(),
    };
    let margin = 20 * EMU_PER_MM;
    let setup = PageSetup { section_break: Default::default(), columns: Default::default(),  size: page, margin_left: margin, margin_top: margin, margin_right: margin, margin_bottom: margin };
    let (w, h) = (units::to_twips(page.width)?.0, units::to_twips(page.height)?.0);
    let landscape = if page.width > page.height { " w:orient=\"landscape\"" } else { "" };
    let margins = [
        units::to_twips(setup.margin_top)?.0,
        units::to_twips(setup.margin_right)?.0,
        units::to_twips(setup.margin_bottom)?.0,
        units::to_twips(setup.margin_left)?.0,
    ];
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\" xmlns:wp=\"{NS_WP}\" xmlns:a=\"{NS_A}\" xmlns:pic=\"{NS_PIC}\"><w:body><w:p/><w:sectPr><w:pgSz w:w=\"{w}\" w:h=\"{h}\"{landscape}/><w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
        margins[0], margins[1], margins[2], margins[3]
    );
    let color = units::color_file(&Style::default().color)?;
    let half_points = units::to_half_points(Style::default().font_size)?.0;
    let styles = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:styles xmlns:w=\"{NS_W}\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme=\"minorHAnsi\" w:eastAsiaTheme=\"minorEastAsia\" w:hAnsiTheme=\"minorHAnsi\" w:cstheme=\"minorBidi\" w:ascii=\"{MINOR_LATIN}\" w:eastAsia=\"{HANG_FONT}\" w:hAnsi=\"{MINOR_LATIN}\" w:cs=\"Arial\"/><w:color w:val=\"{color}\"/><w:sz w:val=\"{half_points}\"/><w:szCs w:val=\"{half_points}\"/><w:lang w:val=\"en-US\" w:eastAsia=\"ko-KR\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"120\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style><w:style w:type=\"paragraph\" w:styleId=\"Heading1\"><w:name w:val=\"heading 1\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"240\" w:after=\"120\"/><w:outlineLvl w:val=\"0\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"32\"/><w:szCs w:val=\"32\"/></w:rPr></w:style>{WORD_STANDARD_STYLES}<w:style w:type=\"character\" w:default=\"1\" w:styleId=\"DefaultParagraphFont\"><w:name w:val=\"Default Paragraph Font\"/><w:uiPriority w:val=\"1\"/><w:semiHidden/><w:unhideWhenUsed/></w:style></w:styles>"
    );
    let settings = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:settings xmlns:w=\"{NS_W}\"><w:defaultTabStop w:val=\"720\"/>{COMPAT}</w:settings>");
    let title = escape_text(title)?;
    let core = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{title}</dc:title></cp:coreProperties>"
    );
    let app = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\"><Application>DesignLLMTool</Application></Properties>";
    let content_types = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/{MAIN_DOCUMENT_PART}\" ContentType=\"{CT_DOCUMENT_MAIN}\"/><Override PartName=\"/{STYLES_PART}\" ContentType=\"{CT_STYLES}\"/><Override PartName=\"/word/settings.xml\" ContentType=\"{CT_SETTINGS}\"/><Override PartName=\"/{THEME_PART}\" ContentType=\"{CT_THEME}\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"{CT_CORE_PROPS}\"/><Override PartName=\"/docProps/app.xml\" ContentType=\"{CT_EXT_PROPS}\"/></Types>"
    );
    let root_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{REL_OFFICE_DOCUMENT}\" Target=\"{MAIN_DOCUMENT_PART}\"/><Relationship Id=\"rId2\" Type=\"{REL_CORE_PROPS}\" Target=\"docProps/core.xml\"/><Relationship Id=\"rId3\" Type=\"{REL_EXT_PROPS}\" Target=\"docProps/app.xml\"/></Relationships>"
    );
    let document_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{REL_STYLES}\" Target=\"styles.xml\"/><Relationship Id=\"rId2\" Type=\"{REL_SETTINGS}\" Target=\"settings.xml\"/><Relationship Id=\"rId3\" Type=\"{REL_THEME}\" Target=\"theme/theme1.xml\"/></Relationships>"
    );

    let mut package = Package::new();
    package.set_part(CONTENT_TYPES_PART, content_types.into_bytes())?;
    package.set_part("_rels/.rels", root_rels.into_bytes())?;
    package.set_part(MAIN_DOCUMENT_PART, document.into_bytes())?;
    package.set_part(DOCUMENT_RELS_PART, document_rels.into_bytes())?;
    package.set_part(STYLES_PART, styles.into_bytes())?;
    package.set_part("word/settings.xml", settings.into_bytes())?;
    package.set_part(THEME_PART, theme_part().into_bytes())?;
    package.set_part("docProps/core.xml", core.into_bytes())?;
    package.set_part("docProps/app.xml", app.as_bytes().to_vec())?;
    package.encode()
}

/// Word's standard styles with Word's style ids and names (`w:styleId` as Word writes them). Heading 1 is written above
/// with the document's own values. Formatting follows Word's defaults in size and spacing; headings use the body font.
const WORD_STANDARD_STYLES: &str = concat!(
    r#"<w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="26"/><w:szCs w:val="26"/></w:rPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40"/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:b/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Heading4"><w:name w:val="heading 4"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40"/><w:outlineLvl w:val="3"/></w:pPr><w:rPr><w:b/><w:i/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Heading5"><w:name w:val="heading 5"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40"/><w:outlineLvl w:val="4"/></w:pPr><w:rPr><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Heading6"><w:name w:val="heading 6"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="40"/><w:outlineLvl w:val="5"/></w:pPr><w:rPr><w:i/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="10"/><w:qFormat/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/><w:contextualSpacing/></w:pPr><w:rPr><w:kern w:val="28"/><w:sz w:val="56"/><w:szCs w:val="56"/></w:rPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Subtitle"><w:name w:val="Subtitle"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="11"/><w:qFormat/><w:pPr><w:spacing w:after="160"/></w:pPr><w:rPr><w:color w:val="5A5A5A"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="29"/><w:qFormat/><w:pPr><w:spacing w:before="200"/><w:ind w:left="864" w:right="864"/><w:jc w:val="center"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val="404040"/></w:rPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="34"/><w:qFormat/><w:pPr><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="35"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:spacing w:after="200" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val="44546A"/><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr></w:style>"#,
    // Word's default table style, as Word writes it in a new document. Word takes a style named "Normal Table" for its own cell
    // margins (108 twips left and right) whatever it holds; without one a table with no style of its own has none (record 265).
    r#"<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>"#,
    r#"<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style>"#,
    r#"<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="FootnoteText"><w:name w:val="footnote text"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#,
);

/// Office theme part that the theme font references of the document defaults resolve through.
fn theme_part() -> String {
    let fill = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>";
    let lines: String = [6350, 12700, 19050]
        .iter()
        .map(|w| format!("<a:ln w=\"{w}\" cap=\"flat\" cmpd=\"sng\" algn=\"ctr\">{fill}<a:prstDash val=\"solid\"/><a:miter lim=\"800000\"/></a:ln>"))
        .collect();
    let effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    let fills = fill.repeat(3);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<a:theme xmlns:a=\"{NS_A}\" name=\"Office Theme\"><a:themeElements><a:clrScheme name=\"Office\"><a:dk1><a:sysClr val=\"windowText\" lastClr=\"000000\"/></a:dk1><a:lt1><a:sysClr val=\"window\" lastClr=\"FFFFFF\"/></a:lt1><a:dk2><a:srgbClr val=\"44546A\"/></a:dk2><a:lt2><a:srgbClr val=\"E7E6E6\"/></a:lt2><a:accent1><a:srgbClr val=\"4472C4\"/></a:accent1><a:accent2><a:srgbClr val=\"ED7D31\"/></a:accent2><a:accent3><a:srgbClr val=\"A5A5A5\"/></a:accent3><a:accent4><a:srgbClr val=\"FFC000\"/></a:accent4><a:accent5><a:srgbClr val=\"5B9BD5\"/></a:accent5><a:accent6><a:srgbClr val=\"70AD47\"/></a:accent6><a:hlink><a:srgbClr val=\"0563C1\"/></a:hlink><a:folHlink><a:srgbClr val=\"954F72\"/></a:folHlink></a:clrScheme><a:fontScheme name=\"Office\"><a:majorFont><a:latin typeface=\"{MAJOR_LATIN}\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/><a:font script=\"Hang\" typeface=\"{HANG_FONT}\"/></a:majorFont><a:minorFont><a:latin typeface=\"{MINOR_LATIN}\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/><a:font script=\"Hang\" typeface=\"{HANG_FONT}\"/></a:minorFont></a:fontScheme><a:fmtScheme name=\"Office\"><a:fillStyleLst>{fills}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst><a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fills}</a:bgFillStyleLst></a:fmtScheme></a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>"
    )
}

#[cfg(test)]
mod tests {
    use designllm_contracts::{sha256, Size, EMU_PER_MM};

    /// Golden digests of the new-document package. Re-recorded for the Office theme fonts (BUG-02) and Word's standard
    /// styles (BUG-13), for the compatibility mode 15 setting (record 210) and the Normal Table style (record 265); a changed constant value or template byte changes
    /// them.
    #[test]
    fn the_blank_package_bytes_match_the_golden_digests() {
        let portrait = super::blank_package(None, "제목 & <테스트>").unwrap();
        let landscape = super::blank_package(Some(Size { width: 297 * EMU_PER_MM, height: 210 * EMU_PER_MM }), "t").unwrap();
        assert_eq!(sha256(&portrait), "71bb1ed40929f1401ed8d7fed5856d8ff05c973efed871956a6a17d86095b92c");
        assert_eq!(sha256(&landscape), "578c3d31333c4248e9c7de76e979ad8cd5bfd2cbf8b2c40794ad1aefa14183d0");
    }

    /// The names that template.rs and verify.rs each defined before task 49k keep their strings.
    #[test]
    fn the_shared_wordprocessingml_names_keep_their_values() {
        assert_eq!(super::CT_DOCUMENT_MAIN, "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml");
        assert_eq!(super::CT_STYLES, "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml");
        assert_eq!(super::REL_STYLES, "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles");
    }

    /// The blank document names no Pretendard default. Body text resolves through the theme: Calibri for Latin and
    /// 맑은 고딕 for Korean, with literal names kept for engines that do not read theme references.
    #[test]
    fn the_blank_package_uses_office_theme_fonts() {
        let bytes = super::blank_package(None, "t").unwrap();
        let package = designllm_package::Package::open(&bytes).unwrap();
        let styles = String::from_utf8(package.part("word/styles.xml").unwrap().to_vec()).unwrap();
        assert!(!styles.contains("Pretendard"), "styles.xml still names Pretendard");
        assert!(styles.contains(r#"<w:rFonts w:asciiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia" w:hAnsiTheme="minorHAnsi" w:cstheme="minorBidi" w:ascii="Calibri" w:eastAsia="맑은 고딕" w:hAnsi="Calibri" w:cs="Arial"/>"#));
        let theme = String::from_utf8(package.part("word/theme/theme1.xml").unwrap().to_vec()).unwrap();
        assert!(theme.contains(r#"<a:minorFont><a:latin typeface="Calibri"/>"#), "minor Latin is not Calibri");
        assert!(theme.contains(r#"<a:font script="Hang" typeface="맑은 고딕"/></a:minorFont>"#), "minor Hang is not 맑은 고딕");
        let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
        assert!(rels.contains(r#"Target="theme/theme1.xml""#));
        let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
        assert!(types.contains(r#"PartName="/word/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml""#));
    }

    /// The blank document carries Word's standard style ids and names, so a style chosen in Word or the DLT list
    /// resolves to the same definition in both.
    #[test]
    fn the_blank_package_ships_word_standard_styles() {
        let bytes = super::blank_package(None, "t").unwrap();
        let package = designllm_package::Package::open(&bytes).unwrap();
        let styles = crate::styles::StyleTable::parse(Some(package.part("word/styles.xml").unwrap())).unwrap();
        let expected = [
            ("Heading1", "heading 1", "paragraph"),
            ("Heading2", "heading 2", "paragraph"),
            ("Heading3", "heading 3", "paragraph"),
            ("Heading4", "heading 4", "paragraph"),
            ("Heading5", "heading 5", "paragraph"),
            ("Heading6", "heading 6", "paragraph"),
            ("Title", "Title", "paragraph"),
            ("Subtitle", "Subtitle", "paragraph"),
            ("Quote", "Quote", "paragraph"),
            ("ListParagraph", "List Paragraph", "paragraph"),
            ("Caption", "caption", "paragraph"),
            ("TableNormal", "Normal Table", "table"),
            ("TableGrid", "Table Grid", "table"),
            ("Hyperlink", "Hyperlink", "character"),
            ("FootnoteText", "footnote text", "paragraph"),
        ];
        for (id, name, kind) in expected {
            let def = styles.styles.get(id).unwrap_or_else(|| panic!("style {id} is missing"));
            assert_eq!(def.name, name, "name of {id}");
            assert_eq!(def.kind, kind, "type of {id}");
        }
        // Heading 1 keeps the document's own values (12 pt before, bold, 16 pt).
        assert_eq!(styles.para_format(Some("Heading1"), &crate::props::ParaProps::default()).space_before, 12 * designllm_contracts::EMU_PER_PT);
    }

    /// The settings of a new document give compatibility mode 15 as Word 2016's blank document does, and only that
    /// `w:compatSetting`. `w:compat` follows `w:defaultTabStop`, the order of `CT_Settings` (ECMA-376 Part 1 §17.15.1.78).
    /// Record 210.
    #[test]
    fn the_blank_package_settings_give_compatibility_mode_15() {
        let bytes = super::blank_package(None, "t").unwrap();
        let package = designllm_package::Package::open(&bytes).unwrap();
        let settings = package.part("word/settings.xml").unwrap();
        let xml = std::str::from_utf8(settings).unwrap();
        let body = xml.split_once("<w:settings ").and_then(|(_, rest)| rest.split_once('>')).map(|(_, body)| body).unwrap();
        assert_eq!(
            body,
            r#"<w:defaultTabStop w:val="720"/><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
        );
        assert!(!crate::table_rows::legacy_tables(Some(settings)).unwrap(), "the new document's tables follow the mode 15 rule");
    }

    /// The new document's tables follow the compatibility mode 15 rule (word-layout-model.md §4.6, record 205): a `TableGrid`
    /// table (left border sz4, 0.5 pt) starts half its left border right of the margin, so its cell text lies the cell's left
    /// margin (108 twips, 5.40 pt) and 0.25 pt right of the body text. The same document without the compatibility setting (the
    /// template before record 210) lines the cell text up with the body.
    #[test]
    fn a_new_document_places_a_bordered_table_by_the_mode_15_rule() {
        use designllm_contracts::{ArtifactKind, EngineAdapter, EngineContext, OpenInput, Primitive, EMU_PER_PT};
        let renderer = designllm_render::Renderer::bundled_only(&std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")).unwrap();
        let table = r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>R01C1 cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
        let cell_x = |old_settings: bool| -> f64 {
            let mut package = designllm_package::Package::open(&super::blank_package(None, "t").unwrap()).unwrap();
            let document = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
            let body = format!("<w:body><w:p><w:r><w:t>B001 body</w:t></w:r></w:p>{table}<w:p/>");
            package.set_part("word/document.xml", document.replacen("<w:body><w:p/>", &body, 1).into_bytes()).unwrap();
            if old_settings {
                let settings = String::from_utf8(package.part("word/settings.xml").unwrap().to_vec()).unwrap();
                package.set_part("word/settings.xml", settings.replace(super::COMPAT, "").into_bytes()).unwrap();
            }
            let assets = crate::word_axes::Assets::default();
            let asset = designllm_contracts::AssetStore::put(&assets, &package.encode().unwrap(), super::DOCX_MIME).unwrap();
            let ctx = EngineContext { assets: &assets, renderer: &renderer };
            let artifact = crate::DocxEngine.open(&OpenInput { kind: ArtifactKind::Docx, title: "t".into(), asset }, &ctx).unwrap();
            let scene = crate::DocxEngine.layout(&artifact, &ctx).unwrap();
            let x = |word: &str| {
                scene.pages[0]
                    .primitives
                    .iter()
                    .find_map(|p| match p {
                        Primitive::Text { text, origin, .. } if text.starts_with(word) => Some(origin.x as f64 / EMU_PER_PT as f64),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("no line starts with {word}"))
            };
            x("R01C1") - x("B001")
        };
        let new = cell_x(false);
        assert!((new - (5.40 + 0.25)).abs() <= 0.05, "new document: cell text {new:.2} pt right of the body, mode 15 5.65 pt");
        let old = cell_x(true);
        assert!(old.abs() <= 0.05, "without the compatibility setting: cell text {old:.2} pt right of the body, mode 12 0.00 pt");
    }
}
