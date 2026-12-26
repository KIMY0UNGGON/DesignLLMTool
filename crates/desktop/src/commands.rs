//! The command registry (U10, U11). Every button, menu item and shortcut of the shell is one named
//! command with an id, a JSON argument schema and a permission class. Widgets only invoke commands
//! (`DesktopApp::invoke`); the same table feeds the keyboard shortcuts and, once the core's UI
//! channel lands, `ui.command.list` / `ui.command.run`.

use eframe::egui::{Key, KeyboardShortcut, Modifiers};
use serde_json::Value;
use std::collections::BTreeSet;
use designllm_contracts::{ArtifactKind, Intent, UiPermission};

/// What a command may do (U10, U11-4). `Read` changes only what is shown; `Design` and `Content`
/// change the document; `FileWrite` writes a file, which the MCP rules gate in the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Read,
    Design,
    Content,
    /// Changes a figure's data (a dataset or the columns a plot reads).
    Data,
    FileWrite,
}

#[derive(Clone, Copy, Debug)]
pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub permission: Permission,
    /// `Ctrl+Shift+S` style, or empty.
    pub shortcut: &'static str,
    /// A JSON Schema object for the arguments, as text.
    pub args: &'static str,
    /// The screen and artifact kinds where the command is offered (`CommandScope`).
    pub scope: CommandScope,
    /// Whether an agent's run completes only with the host's answer to the request the command sends, and reports that
    /// answer or its error, rather than completing once the command is dispatched (the UI channel's `ui_run_awaits_reply`).
    pub awaits_reply: bool,
}

/// Where a command is offered: the screen and the kinds of the open artifact. The menus, the UI channel's listing and its run
/// check all read it (`DesktopApp::command_enabled_for_current_kind`). A narrower check that depends on the window's state, such
/// as a selection or an engine capability, stays there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandScope {
    Always,
    Home,
    Editor,
    /// The slides engine refuses MoveNode, SetPageSize, RenamePage and SetNodeInfo (slides guard.rs), and every other engine
    /// but the canvas refuses them too: layer moves, page size and names are Canvas only. Stacking order (SetZOrder) is
    /// `CanvasSlides`.
    Canvas,
    CanvasFigure,
    CanvasSlides,
    CanvasSlidesFigure,
    TextSetSupported,
    TextStyleSupported,
    Web,
    Slides,
    Flow,
    /// Word documents only: views drawn from Word's own rules (편집 기호 표시).
    Docx,
    /// HWP and HWPX documents only: Hangul's 쪽 나누기 and 병합 해제, which the DOCX engine does another way.
    Hangul,
    OfficeText,
    Figure,
    Workbook,
    /// The editors whose document links to a shared design system: Canvas, WebCode, Word and HWPX.
    DesignSystemLink,
}

const NONE: &str = r#"{"type":"object","properties":{}}"#;
/// A text range of one paragraph; without it, the selection.
const TEXT_RANGE: &str = r#"{"type":"object","properties":{"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0}}}"#;
const FILTER_APPLY: &str = r#"{"type":"object","required":["column","criteria"],"properties":{"column":{"type":"integer","minimum":0,"description":"AutoFilter 범위 안의 열 번호. A열은 0."},"criteria":{"type":"object","description":"kind로 종류를 고릅니다: custom(first, second, and), values(values, blanks), top10(top, percent, value), average(above)."}}}"#;
const FILTER_CLEAR: &str = r#"{"type":"object","properties":{"column":{"type":"integer","minimum":0,"description":"지울 열 번호. 없으면 모든 조건을 지웁니다. A열은 0."}}}"#;
const FILTER_SORT: &str = r#"{"type":"object","required":["column"],"properties":{"column":{"type":"integer","minimum":0,"description":"정렬 기준 열 번호. A열은 0."},"descending":{"type":"boolean"}}}"#;
const CF_RANGE: &str = r#"{"type":"object","properties":{"range":{"type":"string","description":"적용 범위(A1 또는 A1:B5). 생략하면 선택 영역."}}}"#;
const CF_ADD: &str = r#"{"type":"object","required":["rule"],"properties":{"range":{"type":"string","description":"적용 범위(A1 또는 A1:B5). 생략하면 선택 영역."},"rule":{"type":"object","description":"조건부 서식 규칙(WorkbookCfRule): priority, stop_if_true, kind, format. 새 규칙은 맨 위에 놓입니다."},"bar_options":{"type":"object","description":"데이터 막대 옵션(WorkbookDataBarOptions). 데이터 막대 규칙에만 씁니다. 생략하면 엔진 기본값."}}}"#;
const CF_EDIT: &str = r#"{"type":"object","required":["priority","rule"],"properties":{"priority":{"type":"integer","minimum":1,"description":"고칠 규칙의 우선 순위(1이 가장 먼저 적용됨)."},"range":{"type":"string","description":"새 적용 범위. 생략하면 그대로 둡니다."},"rule":{"type":"object","description":"바꿀 조건부 서식 규칙(WorkbookCfRule)."},"bar_options":{"type":"object","description":"데이터 막대 옵션(WorkbookDataBarOptions). 데이터 막대 규칙에만 씁니다. 생략하면 파일의 옵션을 그대로 둡니다."}}}"#;
const CF_PRIORITY: &str = r#"{"type":"object","required":["priority"],"properties":{"priority":{"type":"integer","minimum":1,"description":"규칙의 우선 순위(1이 가장 먼저 적용됨)."}}}"#;
const CF_MOVE: &str = r#"{"type":"object","required":["priority","to"],"properties":{"priority":{"type":"integer","minimum":1,"description":"옮길 규칙의 우선 순위."},"to":{"type":"integer","minimum":1,"description":"옮길 위치(1이 가장 먼저 적용됨)."}}}"#;
const NAME_ADD: &str = r#"{"type":"object","required":["name","refers_to"],"properties":{"name":{"type":"string","description":"이름. 공백과 기호는 쓸 수 없습니다."},"scope":{"type":["integer","null"],"minimum":0,"description":"범위(시트의 0부터 시작하는 번호). 생략하거나 null이면 통합 문서."},"refers_to":{"type":"string","description":"참조 대상. 예: Sheet1!$A$1:$B$2"},"comment":{"type":["string","null"],"description":"설명."}}}"#;
const NAME_EDIT: &str = r#"{"type":"object","required":["name","new_name","refers_to"],"properties":{"name":{"type":"string","description":"고칠 이름."},"scope":{"type":["integer","null"],"minimum":0,"description":"고칠 이름의 범위. 생략하거나 null이면 통합 문서."},"new_name":{"type":"string","description":"바꿀 이름. 바뀌면 수식과 다른 이름이 따라갑니다."},"new_scope":{"type":["integer","null"],"minimum":0,"description":"바꿀 범위. 생략하거나 null이면 통합 문서."},"refers_to":{"type":"string","description":"참조 대상."},"hidden":{"type":"boolean","description":"숨긴 이름 여부. 생략하면 false."},"comment":{"type":["string","null"],"description":"설명."}}}"#;
const NAME_DELETE: &str = r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string","description":"지울 이름."},"scope":{"type":["integer","null"],"minimum":0,"description":"지울 이름의 범위. 생략하거나 null이면 통합 문서."}}}"#;
const NAME_CREATE: &str = r#"{"type":"object","properties":{"range":{"type":"string","description":"레이블이 있는 범위(A1 또는 A1:B5). 생략하면 선택 영역."},"top":{"type":"boolean","description":"첫 행의 값으로 이름 만들기."},"left":{"type":"boolean","description":"왼쪽 열의 값으로 이름 만들기."},"bottom":{"type":"boolean","description":"끝 행의 값으로 이름 만들기."},"right":{"type":"boolean","description":"오른쪽 열의 값으로 이름 만들기."}}}"#;
const PIVOT_CREATE: &str = r#"{"type":"object","properties":{"source":{"type":"object","required":["sheet","range"],"description":"원본 범위. 생략하면 선택 영역.","properties":{"sheet":{"type":"integer","minimum":0,"description":"원본 시트 번호. 첫 시트는 0."},"range":{"type":"string","description":"원본 A1 범위(예: A1:C20). 첫 행은 필드 이름입니다."}}},"cell":{"type":"string","description":"본문의 왼쪽 위 셀(예: E3). 생략하면 원본 오른쪽 두 열 건너 원본 첫 행, 새 워크시트면 A3."},"name":{"type":["string","null"],"description":"피벗 테이블 이름. 생략하면 PivotTable1, PivotTable2 ..."},"new_sheet":{"type":"boolean","description":"true면 새 워크시트를 추가하고 그 시트에 만듭니다. 생략하면 false(원본과 같은 시트)."},"spec":{"type":"object","description":"피벗 테이블 설정. 필드 이름은 원본 첫 행의 머리글과 같아야 합니다.","properties":{"rows":{"type":"array","items":{"type":"string"},"description":"행 영역 필드."},"columns":{"type":"array","items":{"type":"string"},"description":"열 영역 필드."},"pages":{"type":"array","items":{"type":"object","required":["field"],"properties":{"field":{"type":"string"},"item":{"type":["string","null"],"description":"선택한 항목. 없으면 (모두)."}}}},"values":{"type":"array","items":{"type":"object","required":["field"],"properties":{"field":{"type":"string"},"function":{"type":"string","enum":["sum","count","average","max","min","product","count_nums","std_dev","std_dev_p","var","var_p"],"description":"요약 함수. 기본은 sum(합계)."},"name":{"type":["string","null"],"description":"값 필드 이름. 없으면 함수 : 필드."},"number_format":{"type":["string","null"],"description":"표시 형식(예: 천 단위 구분 기호 #,##0 형식의 문자열)."},"show_as":{"type":"string","enum":["none","percent_of_total","percent_of_row","percent_of_column"]}}}},"layout":{"type":"string","enum":["compact","outline","tabular"]},"row_grand_totals":{"type":"boolean","description":"행 총합계(오른쪽 열). 기본 true."},"column_grand_totals":{"type":"boolean","description":"열 총합계(아래 행). 기본 true."},"subtotals_off":{"type":"array","items":{"type":"string"},"description":"부분합을 끌 행 필드."},"filters":{"type":"array","items":{"type":"object","required":["field","hidden"],"properties":{"field":{"type":"string"},"hidden":{"type":"array","items":{"type":"string"}}}}},"sorts":{"type":"array","items":{"type":"object","required":["field","descending"],"properties":{"field":{"type":"string"},"descending":{"type":"boolean"}}}},"style":{"type":["string","null"],"description":"피벗 스타일 이름."}}}}}"#;
const PIVOT_REFRESH: &str = r#"{"type":"object","properties":{"name":{"type":["string","null"],"description":"새로 고칠 피벗 테이블 이름. 생략하면 모든 피벗 테이블."}}}"#;
const PIVOT_SET_SPEC: &str = r#"{"type":"object","required":["name","spec"],"properties":{"name":{"type":"string","description":"고칠 피벗 테이블 이름."},"spec":{"type":"object","description":"피벗 테이블 설정(피벗 테이블 만들기의 spec과 같은 형식).","properties":{"rows":{"type":"array","items":{"type":"string"},"description":"행 영역 필드."},"columns":{"type":"array","items":{"type":"string"},"description":"열 영역 필드."},"pages":{"type":"array","items":{"type":"object","required":["field"],"properties":{"field":{"type":"string"},"item":{"type":["string","null"],"description":"선택한 항목. 없으면 (모두)."}}}},"values":{"type":"array","items":{"type":"object","required":["field"],"properties":{"field":{"type":"string"},"function":{"type":"string","enum":["sum","count","average","max","min","product","count_nums","std_dev","std_dev_p","var","var_p"],"description":"요약 함수. 기본은 sum(합계)."},"name":{"type":["string","null"],"description":"값 필드 이름. 없으면 함수 : 필드."},"number_format":{"type":["string","null"],"description":"표시 형식."},"show_as":{"type":"string","enum":["none","percent_of_total","percent_of_row","percent_of_column"]}}}},"layout":{"type":"string","enum":["compact","outline","tabular"]},"row_grand_totals":{"type":"boolean","description":"행 총합계(오른쪽 열). 기본 true."},"column_grand_totals":{"type":"boolean","description":"열 총합계(아래 행). 기본 true."},"subtotals_off":{"type":"array","items":{"type":"string"},"description":"부분합을 끌 행 필드."},"filters":{"type":"array","items":{"type":"object","required":["field","hidden"],"properties":{"field":{"type":"string"},"hidden":{"type":"array","items":{"type":"string"}}}}},"sorts":{"type":"array","items":{"type":"object","required":["field","descending"],"properties":{"field":{"type":"string"},"descending":{"type":"boolean"}}}},"style":{"type":["string","null"],"description":"피벗 스타일 이름."}}}}}"#;
const PIVOT_SET_SOURCE: &str = r#"{"type":"object","required":["name","source"],"properties":{"name":{"type":"string","description":"고칠 피벗 테이블 이름."},"source":{"type":"object","required":["sheet","range"],"description":"새 원본 범위.","properties":{"sheet":{"type":"integer","minimum":0,"description":"원본 시트 번호. 첫 시트는 0."},"range":{"type":"string","description":"원본 A1 범위. 첫 행은 필드 이름입니다."}}}}}"#;
const PIVOT_DELETE: &str = r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string","description":"지울 피벗 테이블 이름."}}}"#;
const DV_SET: &str =r#"{"type":"object","required":["rule"],"properties":{"range":{"type":"string","description":"적용 범위(A1 또는 A1:B5). 생략하면 선택 영역."},"rule":{"type":"object","description":"데이터 유효성 규칙(WorkbookValidation): kind, ignore_blank, in_cell_dropdown, input, alert."}}}"#;
const DATA_DIALOG: &str = r#"{"type":"object","required":["dialog"],"properties":{"dialog":{"type":"string","enum":["dedupe","sort","subtotal","outline_group","outline_ungroup","text_to_columns","protect_sheet","unprotect_sheet","protect_workbook","unprotect_workbook"],"description":"열 대화 상자 이름."},"range":{"type":"string","description":"적용 범위(A1 또는 A1:B5). 생략하면 선택 영역."}}}"#;
const DEDUPE_RUN: &str = r#"{"type":"object","required":["columns"],"properties":{"range":{"type":"string","description":"적용 범위(A1 또는 A1:B5). 생략하면 선택 영역."},"columns":{"type":"array","items":{"type":"integer","minimum":1},"description":"중복 값을 판단할 시트의 열 번호(1부터)."},"header":{"type":"boolean","description":"첫 행을 머리글로 보고 제외합니다."}}}"#;
const SORT_RUN: &str = r#"{"type":"object","required":["keys"],"properties":{"range":{"type":"string","description":"적용 범위(A1 또는 A1:B5). 생략하면 선택 영역."},"keys":{"type":"array","minItems":1,"items":{"type":"object","required":["column"],"properties":{"column":{"type":"integer","minimum":1,"description":"시트의 열 번호(1부터)."},"descending":{"type":"boolean"},"on":{"type":"string","enum":["values","cell_color","font_color"]},"colour":{"type":"string","description":"셀 색 또는 글꼴 색 기준의 색: rgb:AARRGGBB, theme:N:TINT, indexed:N."},"custom_order":{"type":"array","items":{"type":"string"}}}}},"header":{"type":"boolean"},"match_case":{"type":"boolean"}}}"#;
const SUBTOTAL_RUN: &str = r#"{"type":"object","required":["group_column","function","columns"],"properties":{"range":{"type":"string","description":"적용 범위(A1 또는 A1:B5). 생략하면 선택 영역."},"group_column":{"type":"integer","minimum":1,"description":"그룹화할 시트의 열 번호(1부터)."},"function":{"type":"string","enum":["average","count","count_numbers","max","min","product","std_dev","std_dev_p","sum","var","var_p"]},"columns":{"type":"array","items":{"type":"integer","minimum":1}},"header":{"type":"boolean"}}}"#;
const TEXT_RUN: &str = r#"{"type":"object","required":["split"],"properties":{"columns":{"type":"array","items":{"type":"string","enum":["general","text","mdy","dmy","ymd","ydm","myd","dym","skip"]},"description":"나뉜 부분마다의 열 데이터 서식(위치 순서). general 일반, text 텍스트, mdy/dmy/ymd/ydm/myd/dym 날짜 순서, skip 열 가져 안 함. 생략하면 모두 일반."},"range":{"type":"string","description":"적용 범위(A1 또는 A1:B5). 생략하면 선택 영역."},"split":{"type":"object","description":"kind가 delimited(tab, semicolon, comma, space, other, consecutive, qualifier) 또는 fixed(breaks)인 나누기 방식."}}}"#;
const OUTLINE_GROUP: &str = r#"{"type":"object","required":["axis"],"properties":{"range":{"type":"string","description":"적용 범위(A1 또는 A1:B5). 생략하면 선택 영역."},"axis":{"type":"string","enum":["rows","columns"]},"ungroup":{"type":"boolean"}}}"#;
const OUTLINE_LEVELS: &str = r#"{"type":"object","required":["axis","level"],"properties":{"axis":{"type":"string","enum":["rows","columns"]},"level":{"type":"integer","minimum":1,"maximum":8,"description":"표시할 윤곽 레벨(1부터 8까지)."}}}"#;
const PROTECT_SHEET: &str = r#"{"type":"object","properties":{"password":{"type":"string","description":"암호. 생략하면 암호 없이 보호합니다."},"allow":{"type":"object","description":"보호된 시트에서도 허용할 작업(true가 허용). 키: select_locked_cells, select_unlocked_cells, format_cells, format_columns, format_rows, insert_columns, insert_rows, insert_hyperlinks, delete_columns, delete_rows, sort, autofilter, pivot_tables, edit_objects, edit_scenarios."}}}"#;
const PASSWORD: &str = r#"{"type":"object","properties":{"password":{"type":"string","description":"암호. 생략하면 암호 없이 시도합니다."}}}"#;
const PROTECT_WORKBOOK: &str = r#"{"type":"object","properties":{"password":{"type":"string","description":"암호. 생략하면 암호 없이 보호합니다."},"structure":{"type":"boolean","description":"시트의 추가, 삭제, 이름 변경, 이동을 막습니다."},"windows":{"type":"boolean","description":"통합 문서 창의 위치와 크기를 고정합니다."}}}"#;
const DOCK_LEFT_TAB: &str = r#"{"type":"object","required":["tab"],"properties":{"tab":{"type":"string","enum":["layers","tools","ai"]}}}"#;
const DOCK_RIGHT_TAB: &str = r#"{"type":"object","required":["tab"],"properties":{"tab":{"type":"string","enum":["properties","activity"]}}}"#;
const SHEET: &str = r#"{"type":"object","properties":{"sheet":{"type":"integer","minimum":1}}}"#;
const NODE: &str = r#"{"type":"object","required":["node_id"],"properties":{"node_id":{"type":"string"}}}"#;
const NUMBER_PX: &str = r#"{"type":"object","required":["value"],"properties":{"value":{"type":"number"}}}"#;
const COLOR: &str = r#"{"type":"object","required":["color"],"properties":{"color":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"}}}"#;
const XY: &str = r#"{"type":"object","required":["x","y"],"properties":{"x":{"type":"number"},"y":{"type":"number"}}}"#;
const POSITION: &str = r#"{"type":"object","properties":{"x":{"type":"number"},"y":{"type":"number"}}}"#;
const SIZE: &str = r#"{"type":"object","properties":{"width":{"type":"number"},"height":{"type":"number"}}}"#;
const PERCENT: &str = r#"{"type":"object","required":["percent"],"properties":{"percent":{"type":"number","minimum":0,"maximum":100}}}"#;
const ALIGN: &str = r#"{"type":"object","required":["edge"],"properties":{"edge":{"type":"string","enum":["left","h-center","right","top","v-center","bottom"]}}}"#;
const PAGE_INDEX: &str = r#"{"type":"object","required":["page_index"],"properties":{"page_index":{"type":"integer","minimum":0}}}"#;
const PAGE_COMPONENT: &str = r#"{"type":"object","required":["enabled"],"properties":{"enabled":{"type":"boolean"},"page_index":{"type":"integer","minimum":0}}}"#;
const COMPONENT_INSTANTIATE: &str = r#"{"type":"object","required":["component_page_id","instance_id"],"properties":{"component_page_id":{"type":"string","minLength":1},"instance_id":{"type":"string","minLength":1},"page_index":{"type":"integer","minimum":0},"parent_id":{"type":"string"},"bounds":{"type":"object","required":["x","y","width","height"],"description":"EMU in the target page or parent coordinate space","properties":{"x":{"type":"integer","description":"EMU"},"y":{"type":"integer","description":"EMU"},"width":{"type":"integer","minimum":1,"description":"EMU"},"height":{"type":"integer","minimum":1,"description":"EMU"}}}}}"#;
const PRESET: &str = r#"{"type":"object","properties":{"preset":{"type":"string"}}}"#;
const PROMPT: &str = r#"{"type":"object","required":["prompt"],"properties":{"prompt":{"type":"string"}}}"#;
const ARTIFACT: &str = r#"{"type":"object","required":["artifact_id"],"properties":{"artifact_id":{"type":"string"}}}"#;
const BOOL: &str = r#"{"type":"object","required":["on"],"properties":{"on":{"type":"boolean"}}}"#;
const TEXT_LIST: &str = r#"{"type":"object","required":["list"],"properties":{"list":{"type":"string","enum":["bullet","numbered","none"]}}}"#;
const TAB: &str = r#"{"type":"object","required":["tab"],"properties":{"tab":{"type":"string","enum":["layers","tools","ai","outline","files","projects","design_systems","templates"]}}}"#;
const FILE_EXPORT: &str = r#"{"type":"object","required":["format","target_path"],"properties":{"format":{"type":"string","enum":["png","jpeg","svg","pdf","html","pptx","zip"]},"target_path":{"type":"string"},"overwrite":{"type":"boolean"},"expected_target_hash":{"type":"string"},"allowed_losses":{"type":"array","items":{"type":"string"}},"scale":{"type":"integer","enum":[1,2,3]},"dpi":{"type":"integer","minimum":72,"maximum":1200},"background":{"type":"string","enum":["page","transparent"]},"scope":{"type":"string","enum":["page","selection","all","range"],"description":"내보낼 범위. 슬라이드 덱의 pptx는 all만 받습니다(모든 슬라이드). 슬라이드 하나는 pdf나 png로 내보냅니다"},"pages":{"type":"string","description":"scope가 range일 때 내보낼 쪽 번호. 1부터 세고, 쉼표로 나열하며 a-b로 범위를 씁니다. 예: 1,3-5"}}}"#;
const FILE_SAVE: &str = r#"{"type":"object","required":["target_path"],"properties":{"target_path":{"type":"string"},"overwrite":{"type":"boolean"},"expected_target_hash":{"type":"string"}}}"#;
const AI_CANCEL: &str = r#"{"type":"object","required":["job_id","attempt_id"],"properties":{"job_id":{"type":"string"},"attempt_id":{"type":"string"}}}"#;
const CREATE: &str = r#"{"type":"object","required":["tile"],"description":"tile로 작업물 종류를 고릅니다. 크기와 실행기 설정은 생략하면 현재 홈의 값을 사용합니다.","properties":{"tile":{"type":"string","enum":["blank","mobile","ui","wireframe","slides","document","workbook","resume","poster","social","figure","diagram","web","animation"]},"prompt":{"type":"string"},"preset":{"type":"string"},"runtime":{"type":"string","enum":["claude","agy","codex"]},"model":{"type":"string"},"effort":{"type":"string","enum":["minimal","low","medium","high","xhigh","max"]},"mode":{"type":"string","enum":["design","code"],"description":"홈 탭 표시 모드. 생성할 작업물은 tile이 결정합니다."}}}"#;
/// The optional placement of an inserted object (68g): `at` names the page and the object's centre in the document's units
/// (px for canvas and slides, mm for text documents), measured from the page's top left. Without it the object goes to the
/// fixed place of the page. An `at` outside the page is refused.
const ARG_AT: &str = r#"{"type":"object","properties":{"at":{"type":"object","description":"삽입할 위치. 개체의 가운데 점을 쪽의 왼쪽 위에서 잰 x, y(캔버스·슬라이드는 px)로 줍니다. page_index를 생략하면 현재 쪽입니다. 쪽 밖이면 거부합니다.","required":["x","y"],"properties":{"page_index":{"type":"integer","minimum":0},"x":{"type":"number"},"y":{"type":"number"}}}}}"#;
const ARG_ICON: &str = r##"{"type":"object","required":["icon"],"properties":{"icon":{"type":"string"},"size":{"type":"number","minimum":8},"color":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"at":{"type":"object","description":"삽입할 위치(add.text와 같은 뜻). 아이콘의 가운데 점을 줍니다.","required":["x","y"],"properties":{"page_index":{"type":"integer","minimum":0},"x":{"type":"number"},"y":{"type":"number"}}}}}"##;
/// `add.shape`: one recipe of the shared shape library (contracts `shape_library`), in library order, and the drop point.
const ARG_SHAPE: &str = r#"{"type":"object","required":["shape"],"properties":{"shape":{"type":"string","enum":["trapezoid_narrowing_right","trapezoid_widening_right","trapezoid_narrowing_up","trapezoid_widening_up","parallelogram","cylinder","circle_plus","circle_times","circle","diamond","hexagon","cuboid","triangle","block_arrow_right","document"]},"at":{"type":"object","description":"삽입할 위치. 개체의 가운데 점을 쪽의 왼쪽 위에서 잰 x, y(캔버스는 px)로 줍니다. page_index를 생략하면 현재 쪽입니다. 쪽 밖이면 거부합니다.","required":["x","y"],"properties":{"page_index":{"type":"integer","minimum":0},"x":{"type":"number"},"y":{"type":"number"}}}}}"#;
const ARG_FUNCTION: &str = r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string"}}}"#;
const ARG_FUNCTION_DIALOG: &str = r#"{"type":"object","properties":{"category":{"type":"integer","minimum":0}}}"#;
const ARG_PATH: &str = r#"{"type":"object","required":["d","view_box"],"properties":{"d":{"type":"string"},"view_box":{"type":"string"}}}"#;
const ARG_NODE_PATH: &str = r#"{"type":"object","required":["d","view_box"],"properties":{"d":{"type":"string"},"view_box":{"type":"string"},"node_id":{"type":"string"}}}"#;
const TOKEN_PUT_ARGS: &str = r##"{"type":"object","required":["token_id","name","values"],"description":"선택한 캔버스 작업물의 로컬 디자인 토큰을 추가하거나 갱신합니다.","properties":{"token_id":{"type":"string","minLength":1},"name":{"type":"string","minLength":1},"values":{"type":"object","description":"font_size, spacing, radius의 숫자 값은 정수 EMU입니다. 예: 16 CSS px = 152400 EMU. GUI의 px 입력은 한 번만 EMU로 변환됩니다.","oneOf":[{"type":"object","required":["kind","light","dark"],"properties":{"kind":{"type":"string","enum":["color"]},"light":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"dark":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"}},"additionalProperties":false},{"type":"object","required":["kind","light","dark"],"properties":{"kind":{"type":"string","enum":["font_family"]},"light":{"type":"string","minLength":1},"dark":{"type":"string","minLength":1}},"additionalProperties":false},{"type":"object","required":["kind","light","dark"],"properties":{"kind":{"type":"string","enum":["font_size","spacing","radius"]},"light":{"type":"integer"},"dark":{"type":"integer"}},"additionalProperties":false}]}}}"##;
const TOKEN_BIND_ARGS: &str = r##"{"type":"object","required":["token_id","target"],"description":"현재 GUI 선택에 로컬 또는 연결된 공유 토큰을 연결합니다. source는 local(기본값) 또는 shared입니다. MCP에서는 먼저 select.node 또는 select.many를 실행하세요. layout_padding_side에는 side가 필요하고 breakpoint_gap/padding에는 min_width_css_px가 필요합니다.","properties":{"token_id":{"type":"string","minLength":1},"source":{"type":"string","enum":["local","shared"]},"target":{"type":"string","enum":["style_color","style_fill","style_stroke","style_font_family","style_font_size","style_corner_radius","layout_gap","layout_row_gap","layout_padding","layout_padding_side","breakpoint_gap","breakpoint_padding"]},"side":{"type":"string","enum":["top","right","bottom","left"]},"min_width_css_px":{"type":"integer","minimum":1}}}"##;
const DESIGN_SYSTEM_SET_ARGS: &str = r##"{"type":"object","required":["design_system"],"description":"현재 Canvas, WebCode, Word, HWPX 작업물을 공유 디자인 시스템에 연결하거나 null로 연결 해제합니다. 연결 시 expected_system_revision을 전달하면 원본이 바뀐 경우 Core가 거부합니다. Word와 HWPX 연결에는 direct_formatting이 필요합니다: keep은 직접 서식을 그대로 두고, clear는 그 스타일을 쓰는 글자의 직접 서식을 지웁니다(HWPX는 keep만).","properties":{"design_system":{"oneOf":[{"type":"string","minLength":1},{"type":"null"}]},"expected_system_revision":{"type":"integer","minimum":0},"direct_formatting":{"type":"string","enum":["keep","clear"]}}}"##;
const TOKEN_UNBIND_ARGS: &str = r##"{"type":"object","required":["target"],"description":"현재 GUI 선택에서 지정한 로컬 토큰 대상을 연결 해제합니다. MCP에서는 먼저 select.node 또는 select.many를 실행하세요. layout_padding_side에는 side가 필요하고 breakpoint_gap/padding에는 min_width_css_px가 필요합니다.","properties":{"target":{"type":"string","enum":["style_color","style_fill","style_stroke","style_font_family","style_font_size","style_corner_radius","layout_gap","layout_row_gap","layout_padding","layout_padding_side","breakpoint_gap","breakpoint_padding"]},"side":{"type":"string","enum":["top","right","bottom","left"]},"min_width_css_px":{"type":"integer","minimum":1}}}"##;
const ORDER: &str = NONE;
const GUIDES_SET: &str = r#"{"type":"object","required":["axis","count","spacing_emu","leading_margin_emu","trailing_margin_emu"],"description":"캔버스 페이지의 열 또는 행 안내선 한 축을 설정합니다. 간격과 여백은 EMU 정수이며 0 이상이고, 모든 트랙은 최소 1 EMU를 가져야 합니다. 다른 축은 그대로 둡니다.","properties":{"page_index":{"type":"integer","minimum":0},"axis":{"type":"string","enum":["columns","rows"]},"count":{"type":"integer","minimum":1,"maximum":24},"spacing_emu":{"type":"integer","minimum":0},"leading_margin_emu":{"type":"integer","minimum":0},"trailing_margin_emu":{"type":"integer","minimum":0}}}"#;
const GUIDES_CLEAR: &str = r#"{"type":"object","description":"캔버스 페이지의 안내선을 지웁니다. axis를 주면 그 축만 지웁니다.","properties":{"page_index":{"type":"integer","minimum":0},"axis":{"type":"string","enum":["columns","rows"]}}}"#;

/// `SetTheme` of a slides deck (task 49a): the arguments are its `ThemePatch`. The engine checks the slot names and the faces.
const SLIDES_THEME: &str = r##"{"type":"object","description":"슬라이드 덱의 테마 색과 글꼴을 바꿉니다. 준 값만 바꾸고 나머지는 그대로 둡니다. 글꼴 이름은 64자 이하이고 제어 문자, <, &를 쓸 수 없습니다.","properties":{"colors":{"type":"object","properties":{"dk1":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"lt1":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"dk2":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"lt2":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"accent1":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"accent2":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"accent3":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"accent4":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"accent5":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"accent6":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"hlink":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"folHlink":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"}}},"major_latin":{"type":"string","minLength":1},"minor_latin":{"type":"string","minLength":1},"major_ea":{"type":"string","minLength":1},"minor_ea":{"type":"string","minLength":1}}}"##;

// The five operations of task 39 (GUI <-> MCP parity): the arguments name what the change set carries.
const PLOT_DISPLAY: &str = r#"{"type":"object","required":["panel_id","on"],"properties":{"panel_id":{"type":"string"},"on":{"type":"boolean"}}}"#;
const IMAGE_REPLACE: &str = r#"{"type":"object","required":["node_id","asset_sha256"],"description":"선택한 캔버스 이미지를 이미 가져온 자산(asset_sha256)으로 바꿉니다. node_id는 지금 선택한 이미지여야 합니다. 파일을 고르려면 이미지 교체 버튼을 쓰세요.","properties":{"node_id":{"type":"string"},"asset_sha256":{"type":"string"}}}"#;
const IMAGE_CROP: &str = r#"{"type":"object","required":["node_id","expected_asset_sha256"],"description":"캔버스 이미지를 원본 픽셀 사각형(x, y, width, height)으로 자릅니다. 네 값을 모두 빼면 자르기를 지웁니다.","properties":{"node_id":{"type":"string"},"expected_asset_sha256":{"type":"string"},"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}}}"#;
const BOARD_MEMOS_SET: &str = r#"{"type":"object","required":["page_id","expected","memos"],"description":"페이지의 보드 메모 목록을 바꿉니다. expected는 지금 목록이고 memos는 바꿀 목록입니다.","properties":{"page_id":{"type":"string"},"expected":{"type":"array"},"memos":{"type":"array"}}}"#;
const PAGE_SECTIONS_SET: &str = r#"{"type":"object","required":["expected","sections"],"description":"캔버스 페이지 섹션 목록을 바꿉니다. expected는 지금 목록이고 sections는 바꿀 목록입니다.","properties":{"expected":{"type":"array"},"sections":{"type":"array"}}}"#;
// Workbook page layout (X5-E): the sheet's print settings, print area, print titles and manual page breaks.
const PAGE_MARGINS: &str = r#"{"type":"object","description":"여백 종류(preset)를 고르거나 여백을 인치로 직접 줍니다. 준 값만 바꾸고 나머지는 그대로 둡니다.","properties":{"preset":{"type":"string","enum":["normal","wide","narrow"]},"left":{"type":"number","minimum":0,"maximum":10},"right":{"type":"number","minimum":0,"maximum":10},"top":{"type":"number","minimum":0,"maximum":10},"bottom":{"type":"number","minimum":0,"maximum":10},"header":{"type":"number","minimum":0,"maximum":10},"footer":{"type":"number","minimum":0,"maximum":10},"center_horizontally":{"type":"boolean"},"center_vertically":{"type":"boolean"}}}"#;
const PAGE_ORIENTATION: &str = r#"{"type":"object","required":["orientation"],"properties":{"orientation":{"type":"string","enum":["portrait","landscape"]}}}"#;
const PAGE_SIZE: &str = r#"{"type":"object","required":["paper_size"],"description":"OOXML 용지 코드: 1 Letter, 3 Tabloid, 5 Legal, 8 A3, 9 A4, 11 A5, 12 B4(JIS), 13 B5(JIS).","properties":{"paper_size":{"type":"integer","enum":[1,3,5,8,9,11,12,13]}}}"#;
const PAGE_AXIS: &str = r#"{"type":"object","required":["axis"],"description":"선택한 셀의 행이나 열 위치에 페이지 나누기를 넣거나 뺍니다. 첫 행과 첫 열에는 넣을 수 없습니다.","properties":{"axis":{"type":"string","enum":["row","column"]}}}"#;
const PAGE_TITLES: &str = r#"{"type":"object","required":["target"],"description":"인쇄 제목으로 반복할 대상. rows는 행, columns는 열, both는 둘 다입니다.","properties":{"target":{"type":"string","enum":["rows","columns","both"]}}}"#;
const PAGE_SCALE: &str = r#"{"type":"object","required":["percent"],"properties":{"percent":{"type":"integer","minimum":10,"maximum":400}}}"#;
const PAGE_FIT: &str = r#"{"type":"object","description":"가로와 세로 쪽 수. 0은 그 방향을 제한하지 않습니다. 생략하면 가로 1쪽, 세로 제한 없음입니다.","properties":{"width":{"type":"integer","minimum":0,"maximum":999},"height":{"type":"integer","minimum":0,"maximum":999}}}"#;

/// Every command, grouped as in the design: navigation and view, selection, editing, adding,
/// properties, text, AI requests, files and home.
const PAINTER_ARGS: &str = r#"{"type":"object","properties":{"sticky":{"type":"boolean","description":"true면 Esc를 누를 때까지 여러 번 복사합니다."}}}"#;
const NAME_ARGS: &str = r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string","description":"셀 스타일 이름"}}}"#;
const TABLE_STYLE_ARGS: &str = r#"{"type":"object","required":["style"],"properties":{"style":{"type":"string","description":"표 스타일 이름. 예: TableStyleMedium2"}}}"#;
const ON_ARGS: &str = r#"{"type":"object","required":["on"],"properties":{"on":{"type":"boolean"}}}"#;
const OPTIONAL_NAME_ARGS: &str = r#"{"type":"object","properties":{"name":{"type":"string","description":"고칠 셀 스타일 이름. 없으면 활성 셀의 서식으로 새 셀 스타일을 엽니다"}}}"#;
const TABLE_NAME_ARGS: &str = r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string","description":"새 표 이름"}}}"#;
const RANGE_ARGS: &str = r#"{"type":"object","required":["range"],"properties":{"range":{"type":"string","description":"표의 새 범위. A1 형식, 예: A1:D10"}}}"#;
const TABLE_TOTAL_ARGS: &str = r#"{"type":"object","required":["column","function"],"properties":{"column":{"type":"integer","minimum":0,"description":"표 안의 열 번호. 첫 열은 0."},"function":{"type":"string","enum":["none","average","count","count_numbers","max","min","std_dev","sum","var"]}}}"#;
const GOTO_ARGS: &str = r#"{"type":"object","properties":{"range":{"type":"string","description":"이동할 셀 또는 범위. 예: B2, A1:C5. 생략하면 이동 대화 상자를 엽니다."}}}"#;

pub const COMMANDS: &[CommandSpec] = &[
    // Screens and navigation.
    CommandSpec { id: "nav.home", label: "홈", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Always, awaits_reply: false },
    CommandSpec { id: "nav.new", label: "새로 만들기", permission: Permission::Read, shortcut: "Ctrl+N", args: NONE, scope: CommandScope::Always, awaits_reply: false },
    CommandSpec { id: "nav.open_project", label: "작업물 열기", permission: Permission::Read, shortcut: "", args: ARTIFACT, scope: CommandScope::Always, awaits_reply: false },
    CommandSpec { id: "nav.open_file", label: "파일 열기", permission: Permission::Content, shortcut: "Ctrl+O", args: r#"{"type":"object","required":["path"],"description":"열 파일의 절대 경로를 지정합니다.","properties":{"path":{"type":"string"},"kind":{"type":"string","enum":["canvas","web_code","slides","docx","hwpx","hwp","figure","xlsx","xlsm"],"description":"작업물 종류. 빼면 확장자나 이 도구의 파일에 적힌 종류로 정합니다."}}}"#, scope: CommandScope::Always, awaits_reply: false },
    CommandSpec { id: "nav.toggle_ribbon", label: "리본", permission: Permission::Read, shortcut: "Ctrl+F1", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "nav.ribbon_tab", label: "리본 탭 선택", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","required":["tab"],"properties":{"tab":{"type":"string","enum":["home","insert","design","page_layout","references","formulas","data","review","view","word_table","table_design","pivot_analyze","pivot_design"]}}}"#, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "workbook.copy", label: "복사", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cut", label: "잘라내기", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.paste", label: "붙여넣기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.paste_values", label: "값 붙여넣기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.paste_formats", label: "서식 붙여넣기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.add_sheet", label: "시트 추가", permission: Permission::Content, shortcut: "", args: SHEET, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.rename_sheet", label: "시트 이름 바꾸기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string"},"sheet":{"type":"integer","minimum":1}}}"#, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.delete_sheet", label: "시트 삭제", permission: Permission::Content, shortcut: "", args: SHEET, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.hide_sheet", label: "시트 숨기기", permission: Permission::Content, shortcut: "", args: SHEET, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.unhide_sheet", label: "시트 숨기기 취소", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["sheet"],"properties":{"sheet":{"type":"integer","minimum":1}}}"#, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.sum", label: "합계", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.average", label: "평균", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.count", label: "숫자 개수", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.max", label: "최대값", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.min", label: "최소값", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.clear_contents", label: "내용 지우기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.clear_all", label: "모두 지우기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.clear_formats", label: "서식 지우기", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.sort_ascending", label: "오름차순 정렬", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.sort_descending", label: "내림차순 정렬", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.freeze_panes", label: "틀 고정", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.freeze_top_row", label: "첫 행 고정", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.freeze_first_column", label: "첫 열 고정", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.unfreeze", label: "틀 고정 취소", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.filter_toggle", label: "필터", permission: Permission::Data, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.filter_apply", label: "필터 조건 적용", permission: Permission::Data, shortcut: "", args: FILTER_APPLY, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.filter_clear", label: "필터 지우기", permission: Permission::Data, shortcut: "", args: FILTER_CLEAR, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.filter_reapply", label: "필터 다시 적용", permission: Permission::Data, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false }, CommandSpec { id: "workbook.calc_mode_automatic", label: "계산 옵션: 자동", permission: Permission::Data, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false }, CommandSpec { id: "workbook.calc_mode_auto_except_tables", label: "계산 옵션: 데이터 표만 수동", permission: Permission::Data, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false }, CommandSpec { id: "workbook.calc_mode_manual", label: "계산 옵션: 수동", permission: Permission::Data, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false }, CommandSpec { id: "workbook.calc_now", label: "지금 계산", permission: Permission::Data, shortcut: "F9", args: NONE, scope: CommandScope::Workbook, awaits_reply: false }, CommandSpec { id: "workbook.calc_sheet", label: "시트 계산", permission: Permission::Data, shortcut: "Shift+F9", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.filter_sort", label: "필터 정렬", permission: Permission::Content, shortcut: "", args: FILTER_SORT, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cf_manage", label: "규칙 관리…", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cf_new", label: "새 규칙…", permission: Permission::Read, shortcut: "", args: CF_RANGE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cf_add", label: "조건부 서식 추가", permission: Permission::Design, shortcut: "", args: CF_ADD, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cf_edit", label: "조건부 서식 편집", permission: Permission::Design, shortcut: "", args: CF_EDIT, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cf_delete", label: "조건부 서식 삭제", permission: Permission::Design, shortcut: "", args: CF_PRIORITY, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cf_move", label: "조건부 서식 순서 변경", permission: Permission::Design, shortcut: "", args: CF_MOVE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cf_clear", label: "조건부 서식 지우기", permission: Permission::Design, shortcut: "", args: CF_RANGE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.dv_open", label: "데이터 유효성 검사…", permission: Permission::Read, shortcut: "", args: CF_RANGE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.dv_set", label: "데이터 유효성 설정", permission: Permission::Data, shortcut: "", args: DV_SET, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.dv_clear", label: "데이터 유효성 지우기", permission: Permission::Data, shortcut: "", args: CF_RANGE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.dv_circles", label: "잘못된 데이터 표시", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.data_dialog_open", label: "데이터 도구 대화 상자 열기", permission: Permission::Read, shortcut: "", args: DATA_DIALOG, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.dedupe_run", label: "중복 값 제거 실행", permission: Permission::Data, shortcut: "", args: DEDUPE_RUN, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.sort_run", label: "정렬 실행", permission: Permission::Data, shortcut: "", args: SORT_RUN, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.subtotal_run", label: "부분합 실행", permission: Permission::Data, shortcut: "", args: SUBTOTAL_RUN, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.text_to_columns_run", label: "텍스트 나누기 실행", permission: Permission::Data, shortcut: "", args: TEXT_RUN, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.outline_group", label: "윤곽 그룹 설정", permission: Permission::Data, shortcut: "", args: OUTLINE_GROUP, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.outline_levels", label: "윤곽 레벨 표시", permission: Permission::Data, shortcut: "", args: OUTLINE_LEVELS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.protect_sheet_run", label: "시트 보호 실행", permission: Permission::Data, shortcut: "", args: PROTECT_SHEET, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.unprotect_sheet_run", label: "시트 보호 해제 실행", permission: Permission::Data, shortcut: "", args: PASSWORD, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.protect_workbook_run", label: "통합 문서 보호 실행", permission: Permission::Data, shortcut: "", args: PROTECT_WORKBOOK, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.unprotect_workbook_run", label: "통합 문서 보호 해제 실행", permission: Permission::Data, shortcut: "", args: PASSWORD, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.name_manage", label: "이름 관리자", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.name_new", label: "이름 정의...", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.name_from_selection", label: "선택 영역에서 만들기...", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.name_add", label: "이름 추가", permission: Permission::Data, shortcut: "", args: NAME_ADD, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.name_edit", label: "이름 편집", permission: Permission::Data, shortcut: "", args: NAME_EDIT, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.name_delete", label: "이름 삭제", permission: Permission::Data, shortcut: "", args: NAME_DELETE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.name_create", label: "이름 만들기", permission: Permission::Data, shortcut: "", args: NAME_CREATE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.audit_precedents", label: "참조되는 셀 추적", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.audit_dependents", label: "참조하는 셀 추적", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.audit_remove_precedents", label: "참조되는 셀 연결선 제거", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.audit_remove_dependents", label: "참조하는 셀 연결선 제거", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.audit_remove_all", label: "모든 연결선 제거", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.error_check_options", label: "오류 검사...", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.evaluate_formula_dialog", label: "수식 계산", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.name_use", label: "수식에서 사용", permission: Permission::Read, shortcut: "", args: ARG_FUNCTION, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.function_insert_dialog", label: "함수 삽입...", permission: Permission::Read, shortcut: "", args: ARG_FUNCTION_DIALOG, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.function_insert", label: "함수 삽입", permission: Permission::Read, shortcut: "", args: ARG_FUNCTION, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.pivot_new", label: "피벗 테이블", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.pivot_create", label: "피벗 테이블 만들기", permission: Permission::Data, shortcut: "", args: PIVOT_CREATE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.pivot_fields", label: "피벗 테이블 필드", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.pivot_refresh", label: "피벗 테이블 새로 고침", permission: Permission::Data, shortcut: "", args: PIVOT_REFRESH, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.pivot_refresh_all", label: "모두 새로 고침", permission: Permission::Data, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.pivot_set_spec", label: "피벗 테이블 필드 적용", permission: Permission::Data, shortcut: "", args: PIVOT_SET_SPEC, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.pivot_set_source", label: "피벗 테이블 원본 바꾸기", permission: Permission::Data, shortcut: "", args: PIVOT_SET_SOURCE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.pivot_delete", label: "피벗 테이블 삭제", permission: Permission::Data, shortcut: "", args: PIVOT_DELETE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_margins", label: "여백", permission: Permission::Design, shortcut: "", args: PAGE_MARGINS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_orientation", label: "용지 방향", permission: Permission::Design, shortcut: "", args: PAGE_ORIENTATION, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_size", label: "용지 크기", permission: Permission::Design, shortcut: "", args: PAGE_SIZE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_print_area", label: "인쇄 영역 설정", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_print_area_clear", label: "인쇄 영역 지우기", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_print_titles", label: "인쇄 제목 설정", permission: Permission::Design, shortcut: "", args: PAGE_TITLES, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_print_titles_clear", label: "인쇄 제목 지우기", permission: Permission::Design, shortcut: "", args: PAGE_TITLES, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_break_insert", label: "페이지 나누기 삽입", permission: Permission::Design, shortcut: "", args: PAGE_AXIS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_break_remove", label: "페이지 나누기 제거", permission: Permission::Design, shortcut: "", args: PAGE_AXIS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_break_reset", label: "페이지 나누기 모두 지우기", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_scale", label: "인쇄 배율", permission: Permission::Design, shortcut: "", args: PAGE_SCALE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_fit", label: "자동 맞춤", permission: Permission::Design, shortcut: "", args: PAGE_FIT, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_print_gridlines", label: "눈금선 인쇄", permission: Permission::Design, shortcut: "", args: BOOL, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_print_headings", label: "행·열 머리글 인쇄", permission: Permission::Design, shortcut: "", args: BOOL, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_preview", label: "인쇄 미리 보기", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.page_break_preview", label: "페이지 나누기 미리 보기", permission: Permission::Read, shortcut: "", args: BOOL, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.border_all", label: "모든 테두리", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.border_outside", label: "바깥쪽 테두리", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.border_none", label: "테두리 없음", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.border_bottom", label: "아래쪽 테두리", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.border_top", label: "위쪽 테두리", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.border_left", label: "왼쪽 테두리", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.border_right", label: "오른쪽 테두리", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.border_thick_outside", label: "굵은 바깥쪽 테두리", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.number_format", label: "표시 형식", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["value"],"properties":{"value":{"type":"string","enum":["general","number","currency","accounting","short_date","long_date","time","percentage","fraction","scientific","text"]}}}"#, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.percent_style", label: "백분율 스타일", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.comma_style", label: "쉼표 스타일", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.decimal_increase", label: "자릿수 늘림", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.decimal_decrease", label: "자릿수 줄임", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.font_family", label: "글꼴", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["value"],"properties":{"value":{"type":"string"}}}"#, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.font_size", label: "글꼴 크기", permission: Permission::Design, shortcut: "", args: NUMBER_PX, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.font_grow", label: "글꼴 크기 크게", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.font_shrink", label: "글꼴 크기 작게", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.bold", label: "굵게", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.italic", label: "기울임", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.underline", label: "밑줄", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.underline_double", label: "이중 밑줄", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.indent_increase", label: "들여쓰기 늘림", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.indent_decrease", label: "들여쓰기 줄임", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.strikethrough", label: "취소선", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.fill_color", label: "채우기 색", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["color"],"properties":{"color":{"type":"string"}}}"#, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.font_color", label: "글꼴 색", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["color"],"properties":{"color":{"type":"string"}}}"#, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.align_top", label: "위쪽 맞춤", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.align_middle", label: "중간 맞춤", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.align_bottom", label: "아래쪽 맞춤", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.align_left", label: "왼쪽 맞춤", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.align_center", label: "가운데 맞춤", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.align_right", label: "오른쪽 맞춤", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.wrap_text", label: "텍스트 줄 바꿈", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.merge_center", label: "병합하고 가운데 맞춤", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.merge_across", label: "가로로 병합", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.merge_cells", label: "셀 병합", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.unmerge", label: "병합 해제", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.insert_rows", label: "시트 행 삽입", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.insert_columns", label: "시트 열 삽입", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.delete_rows", label: "시트 행 삭제", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.insert_cells_right", label: "셀 오른쪽으로 밀기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.insert_cells_down", label: "셀 아래로 밀기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.delete_cells_left", label: "셀 왼쪽으로 밀기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.delete_cells_up", label: "셀 위로 밀기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.delete_columns", label: "시트 열 삭제", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.row_height", label: "행 높이…", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["value"],"properties":{"value":{"type":"number","minimum":0,"maximum":409}}}"#, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.hide_rows", label: "행 숨기기", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.unhide_rows", label: "행 숨기기 취소", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.hide_columns", label: "열 숨기기", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.unhide_columns", label: "열 숨기기 취소", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.column_width", label: "열 너비…", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["value"],"properties":{"value":{"type":"number","minimum":0,"maximum":255}}}"#, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "nav.toggle_left", label: "왼쪽 사이드바", permission: Permission::Read, shortcut: "Alt+1", args: NONE, scope: CommandScope::Always, awaits_reply: false },
    CommandSpec { id: "nav.toggle_right", label: "속성 패널", permission: Permission::Read, shortcut: "Ctrl+\\", args: NONE, scope: CommandScope::Always, awaits_reply: false },
    CommandSpec { id: "nav.toggle_panels", label: "패널 모두", permission: Permission::Read, shortcut: "Ctrl+Shift+\\", args: NONE, scope: CommandScope::Always, awaits_reply: false },
    CommandSpec { id: "nav.ai", label: "AI 탭 열기", permission: Permission::Read, shortcut: "Ctrl+J", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "nav.tab", label: "탭 고르기", permission: Permission::Read, shortcut: "", args: TAB, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.left_tab", label: "왼쪽 탭 고르기", permission: Permission::Read, shortcut: "", args: DOCK_LEFT_TAB, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.right_tab", label: "오른쪽 탭 고르기", permission: Permission::Read, shortcut: "", args: DOCK_RIGHT_TAB, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "nav.page", label: "페이지로 가기", permission: Permission::Read, shortcut: "", args: PAGE_INDEX, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "nav.focus_request", label: "요청 상자에 포커스", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Always, awaits_reply: false },
    // View.
    CommandSpec { id: "view.zoom_in", label: "확대", permission: Permission::Read, shortcut: "Ctrl+=", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.zoom_out", label: "축소", permission: Permission::Read, shortcut: "Ctrl+-", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.zoom_100", label: "100%", permission: Permission::Read, shortcut: "Ctrl+0", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.zoom_fit", label: "전체 맞춤", permission: Permission::Read, shortcut: "Shift+1", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.zoom_selection", label: "선택 맞춤", permission: Permission::Read, shortcut: "Shift+2", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.zoom_set", label: "배율 지정", permission: Permission::Read, shortcut: "", args: PERCENT, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.play", label: "재생", permission: Permission::Read, shortcut: "F5", args: NONE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "view.zoom_page", label: "이 페이지만 보기", permission: Permission::Read, shortcut: "", args: PAGE_INDEX, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.toggle_guides", label: "안내선 보기", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "edit.select_all", label: "모두 선택", permission: Permission::Read, shortcut: "Ctrl+A", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "view.formatting_marks", label: "편집 기호 표시", permission: Permission::Read, shortcut: "Ctrl+Shift+8", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "view.ruler", label: "눈금자", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "view.navigation_pane", label: "탐색 창", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Docx, awaits_reply: false },
    CommandSpec { id: "view.toggle_snap", label: "안내선에 맞춤", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "view.live_view", label: "작업 과정 보기", permission: Permission::FileWrite, shortcut: "", args: NONE, scope: CommandScope::Always, awaits_reply: false },
    // Selection.
    CommandSpec { id: "select.node", label: "선택", permission: Permission::Read, shortcut: "", args: NODE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "select.many", label: "여러 개 선택", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","required":["node_ids"],"properties":{"node_ids":{"type":"array","items":{"type":"string"}}}}"#, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "select.clear", label: "선택 해제", permission: Permission::Read, shortcut: "Esc", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "select.next", label: "다음 레이어", permission: Permission::Read, shortcut: "Tab", args: NONE, scope: CommandScope::Editor, awaits_reply: true },
    CommandSpec { id: "select.previous", label: "이전 레이어", permission: Permission::Read, shortcut: "Shift+Tab", args: NONE, scope: CommandScope::Editor, awaits_reply: true },
    CommandSpec { id: "layer.find", label: "레이어 찾기", permission: Permission::Read, shortcut: "Ctrl+F", args: r#"{"type":"object","properties":{"text":{"type":"string"}}}"#, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "layer.find.next", label: "다음 찾기", permission: Permission::Read, shortcut: "F3", args: NONE, scope: CommandScope::Editor, awaits_reply: true },
    CommandSpec { id: "layer.find.previous", label: "이전 찾기", permission: Permission::Read, shortcut: "Shift+F3", args: NONE, scope: CommandScope::Editor, awaits_reply: true },
    // History.
    CommandSpec { id: "edit.undo", label: "실행 취소", permission: Permission::Content, shortcut: "Ctrl+Z", args: NONE, scope: CommandScope::Editor, awaits_reply: true },
    CommandSpec { id: "edit.redo", label: "다시 실행", permission: Permission::Content, shortcut: "Ctrl+Y", args: NONE, scope: CommandScope::Editor, awaits_reply: true },
    // UI only: open the find/replace popover on the field the command names (no change to the document).
    CommandSpec { id: "edit.find", label: "찾기", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::OfficeText, awaits_reply: false },
    CommandSpec { id: "edit.replace", label: "바꾸기", permission: Permission::Read, shortcut: "Ctrl+H", args: NONE, scope: CommandScope::OfficeText, awaits_reply: false },
    // Node operations.
    CommandSpec { id: "edit.delete", label: "삭제", permission: Permission::Content, shortcut: "Delete", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "edit.copy", label: "복사", permission: Permission::Read, shortcut: "Ctrl+C", args: NONE, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "edit.paste", label: "붙여넣기", permission: Permission::Content, shortcut: "Ctrl+V", args: NONE, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "edit.duplicate", label: "복제", permission: Permission::Content, shortcut: "Ctrl+D", args: NONE, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "edit.copy_properties", label: "속성 복사", permission: Permission::Read, shortcut: "Ctrl+Alt+C", args: NONE, scope: CommandScope::CanvasSlidesFigure, awaits_reply: false },
    CommandSpec { id: "edit.paste_properties", label: "속성 붙여넣기", permission: Permission::Design, shortcut: "Ctrl+Alt+V", args: NONE, scope: CommandScope::CanvasSlidesFigure, awaits_reply: false },
    CommandSpec { id: "edit.group", label: "그룹", permission: Permission::Content, shortcut: "Ctrl+G", args: NONE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "edit.ungroup", label: "그룹 해제", permission: Permission::Content, shortcut: "Ctrl+Shift+G", args: NONE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "edit.stack", label: "스택으로 묶기", permission: Permission::Content, shortcut: "Shift+A", args: NONE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "edit.order_forward", label: "앞으로", permission: Permission::Content, shortcut: "Ctrl+]", args: ORDER, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "edit.order_backward", label: "뒤로", permission: Permission::Content, shortcut: "Ctrl+[", args: ORDER, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "edit.order_front", label: "맨 앞", permission: Permission::Content, shortcut: "Ctrl+Shift+]", args: ORDER, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "edit.order_back", label: "맨 뒤", permission: Permission::Content, shortcut: "Ctrl+Shift+[", args: ORDER, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "edit.lock", label: "잠금", permission: Permission::Design, shortcut: "Ctrl+Shift+L", args: NONE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "edit.unlock", label: "잠금 해제", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "edit.hide", label: "숨기기", permission: Permission::Content, shortcut: "Ctrl+Shift+H", args: NONE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "edit.show", label: "표시", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "edit.nudge", label: "옮기기", permission: Permission::Content, shortcut: "", args: XY, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "edit.rename", label: "이름 바꾸기", permission: Permission::Content, shortcut: "F2", args: r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string"},"node_id":{"type":"string"}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    // Adding.
    CommandSpec { id: "add.text", label: "텍스트", permission: Permission::Content, shortcut: "T", args: ARG_AT, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "add.rect", label: "사각형", permission: Permission::Content, shortcut: "R", args: ARG_AT, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "add.oval", label: "타원", permission: Permission::Content, shortcut: "O", args: ARG_AT, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "add.line", label: "선", permission: Permission::Content, shortcut: "L", args: ARG_AT, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "add.arrow", label: "화살표", permission: Permission::Content, shortcut: "Shift+L", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "add.frame", label: "프레임", permission: Permission::Content, shortcut: "F", args: ARG_AT, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "add.pen", label: "펜", permission: Permission::Content, shortcut: "P", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "add.pencil", label: "연필", permission: Permission::Content, shortcut: "Shift+P", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "add.memo", label: "메모", permission: Permission::Content, shortcut: "N", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "add.image", label: "이미지", permission: Permission::Content, shortcut: "Ctrl+Shift+K", args: ARG_AT, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "add.table", label: "표", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"rows":{"type":"integer","minimum":1},"columns":{"type":"integer","minimum":1}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "add.page_break", label: "페이지 나누기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"blank":{"type":"boolean","description":"true: 빈 페이지(페이지 나누기 두 개)."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "canvas.table.add", label: "표", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"rows":{"type":"integer","minimum":1},"columns":{"type":"integer","minimum":1,"maximum":24},"at":{"type":"object","description":"삽입할 위치(add.text와 같은 뜻). 표의 가운데 점을 줍니다.","required":["x","y"],"properties":{"page_index":{"type":"integer","minimum":0},"x":{"type":"number"},"y":{"type":"number"}}}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "canvas.table.add_row", label: "행 추가", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["table_id"],"properties":{"table_id":{"type":"string"},"index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.table.remove_row", label: "행 삭제", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["table_id"],"properties":{"table_id":{"type":"string"},"index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.table.add_column", label: "열 추가", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["table_id"],"properties":{"table_id":{"type":"string"},"index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.table.remove_column", label: "열 삭제", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["table_id"],"properties":{"table_id":{"type":"string"},"index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.table.set_header", label: "머리글", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["table_id","enabled"],"properties":{"table_id":{"type":"string"},"enabled":{"type":"boolean"}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.table.set_column_widths", label: "열 너비 비율", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["table_id","column_widths"],"properties":{"table_id":{"type":"string"},"column_widths":{"type":["array","null"],"items":{"type":"integer","minimum":1}}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "table.merge_cells", label: "셀 병합", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["table_id","row","column","rows","columns"],"properties":{"table_id":{"type":"string"},"row":{"type":"integer","minimum":0},"column":{"type":"integer","minimum":0},"rows":{"type":"integer","minimum":1},"columns":{"type":"integer","minimum":1}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "table.unmerge_cell", label: "병합 해제", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["table_id","row","column"],"properties":{"table_id":{"type":"string"},"row":{"type":"integer","minimum":0},"column":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "data.edit_cell", label: "칸 값 바꾸기", permission: Permission::Data, shortcut: "", args: r#"{"type":"object","required":["row_id","column_id","value"],"properties":{"dataset_id":{"type":"string"},"row_id":{"type":"string"},"column_id":{"type":"string"},"value":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "add.figure_image", label: "이미지", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["path"],"description":"그림 파일의 절대 경로를 지정합니다.","properties":{"path":{"type":"string"},"origin":{"type":"string","enum":["experimental_original","paper_extracted","generated_illustration"]},"source_ref":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "data.add_column", label: "열 추가", permission: Permission::Data, shortcut: "", args: r#"{"type":"object","properties":{"dataset_id":{"type":"string"},"name":{"type":"string"},"data_type":{"type":"string","enum":["numeric","category","count","text"]},"unit":{"type":"string"},"fill":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "data.add_row", label: "행 추가", permission: Permission::Data, shortcut: "", args: r#"{"type":"object","properties":{"dataset_id":{"type":"string"},"after_row_id":{"type":"string"},"count":{"type":"integer","minimum":1,"maximum":1000}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "data.remove_row", label: "행 삭제", permission: Permission::Data, shortcut: "", args: r#"{"type":"object","required":["row_id"],"properties":{"dataset_id":{"type":"string"},"row_id":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "data.remove_column", label: "열 삭제", permission: Permission::Data, shortcut: "", args: r#"{"type":"object","required":["column_id"],"properties":{"dataset_id":{"type":"string"},"column_id":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "add.icon", label: "아이콘", permission: Permission::Content, shortcut: "", args: ARG_ICON, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "add.path", label: "경로", permission: Permission::Content, shortcut: "", args: ARG_PATH, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "add.shape", label: "다이어그램 도형", permission: Permission::Content, shortcut: "", args: ARG_SHAPE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "add.paragraph", label: "문단", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "add.page", label: "페이지 추가", permission: Permission::Content, shortcut: "", args: PRESET, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "add.slide", label: "슬라이드 추가", permission: Permission::Content, shortcut: "Ctrl+M", args: NONE, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "add.figure_panel", label: "구조도", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "add.diagram_node", label: "상자", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"kind":{"type":"string","enum":["rect","oval"]},"panel_id":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.add_equation", label: "수식 넣기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["source"],"properties":{"source":{"type":"string","minLength":1,"description":"수식 원문. 기본 문법: 글자·숫자, x^{2}, x_{i}, \\frac{a}{b}, \\sqrt{x}, \\alpha, \\pm 등"},"panel_id":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "add.connector", label: "연결선", permission: Permission::Content, shortcut: "C", args: r#"{"type":"object","properties":{"from":{"type":"string"},"to":{"type":"string"},"label":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "add.evidence", label: "근거", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "add.csv", label: "CSV 가져오기", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "add.chart", label: "차트", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","properties":{"path":{"type":"string","description":"차트 자료로 읽을 CSV·TSV 파일의 절대 경로. 주면 대화상자 없이 그림에 자료를 넣습니다."}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "add.figure_link", label: "논문 그림", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"figure_id":{"type":"string"}}}"#, scope: CommandScope::Editor, awaits_reply: false },
    // Properties (immediate apply; one command = one change set).
    CommandSpec { id: "props.position", label: "위치", permission: Permission::Design, shortcut: "", args: POSITION, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "props.size", label: "크기", permission: Permission::Design, shortcut: "", args: SIZE, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "props.size_mode", label: "크기 방식", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"width_mode":{"type":"string","enum":["fixed","hug","fill"]},"height_mode":{"type":"string","enum":["fixed","hug","fill"]}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.opacity", label: "불투명도", permission: Permission::Design, shortcut: "", args: PERCENT, scope: CommandScope::CanvasFigure, awaits_reply: false },
    CommandSpec { id: "props.corner_radius", label: "모서리", permission: Permission::Design, shortcut: "", args: NUMBER_PX, scope: CommandScope::CanvasFigure, awaits_reply: false },
    CommandSpec { id: "props.image_fit", label: "이미지 맞춤", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["fit"],"properties":{"fit":{"type":"string","enum":["fill","contain","cover"]}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.image_alt", label: "대체 텍스트", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["alt"],"properties":{"alt":{"type":"string"}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.path", label: "경로 편집", permission: Permission::Content, shortcut: "", args: ARG_NODE_PATH, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.fill", label: "채우기", permission: Permission::Design, shortcut: "", args: COLOR, scope: CommandScope::CanvasSlidesFigure, awaits_reply: false },
    CommandSpec { id: "props.fill_remove", label: "채우기 없애기", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::CanvasSlidesFigure, awaits_reply: false },
    CommandSpec { id: "props.stroke", label: "테두리 색", permission: Permission::Design, shortcut: "", args: COLOR, scope: CommandScope::CanvasSlidesFigure, awaits_reply: false },
    CommandSpec { id: "props.stroke_width", label: "테두리 두께", permission: Permission::Design, shortcut: "", args: NUMBER_PX, scope: CommandScope::CanvasSlidesFigure, awaits_reply: false },
    CommandSpec { id: "props.stroke_remove", label: "테두리 없애기", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::CanvasSlidesFigure, awaits_reply: false },
    CommandSpec { id: "props.shadow", label: "그림자", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"x":{"type":"number"},"y":{"type":"number"},"blur":{"type":"number","minimum":0},"spread":{"type":"number"},"color":{"type":"string"},"opacity":{"type":"number","minimum":0,"maximum":100}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "props.shadow_remove", label: "그림자 없애기", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "props.text_style", label: "글자 모양", permission: Permission::Design, shortcut: "Ctrl+B", args: r#"{"type":"object","properties":{"bold":{"type":"boolean"},"italic":{"type":"boolean"},"strikethrough":{"type":"boolean"},"underline":{"type":"boolean"},"font_family":{"type":"string"},"font_size":{"type":"number","minimum":1},"color":{"type":"string"}}}"#, scope: CommandScope::TextStyleSupported, awaits_reply: false },
    CommandSpec { id: "canvas.token.put", label: "토큰 저장", permission: Permission::Design, shortcut: "", args: TOKEN_PUT_ARGS, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "design_theme.apply", label: "디자인 테마 적용", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["entry"],"properties":{"entry":{"type":"object"}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "canvas.token.remove", label: "토큰 삭제", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["token_id"],"description":"사용 중이 아닌 로컬 디자인 토큰을 삭제합니다.","properties":{"token_id":{"type":"string","minLength":1}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.token.mode", label: "토큰 모드", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["mode"],"description":"캔버스 로컬 토큰을 라이트 또는 다크 모드로 적용합니다.","properties":{"mode":{"type":"string","enum":["light","dark"]}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.token.bind", label: "선택 항목에 토큰 연결", permission: Permission::Design, shortcut: "", args: TOKEN_BIND_ARGS, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.token.unbind", label: "선택 항목에서 토큰 연결 해제", permission: Permission::Design, shortcut: "", args: TOKEN_UNBIND_ARGS, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.design_system.list", label: "공유 디자인 시스템 새로 읽기", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Editor, awaits_reply: true },
    CommandSpec { id: "canvas.design_system.publish", label: "디자인 시스템 공개 설정", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["publish"],"properties":{"publish":{"type":"boolean"}}}"#, scope: CommandScope::Canvas, awaits_reply: true },
    CommandSpec { id: "canvas.design_system.set", label: "공유 디자인 시스템 연결", permission: Permission::Design, shortcut: "", args: DESIGN_SYSTEM_SET_ARGS, scope: CommandScope::DesignSystemLink, awaits_reply: true },
    CommandSpec { id: "props.text_align", label: "문단 정렬", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["align"],"properties":{"align":{"type":"string","enum":["left","center","right","justify"]}}}"#, scope: CommandScope::CanvasSlidesFigure, awaits_reply: false },
    CommandSpec { id: "props.layout_mode", label: "배치", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["mode"],"properties":{"mode":{"type":"string","enum":["free","stack","grid"]}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.layout_direction", label: "방향", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["direction"],"properties":{"direction":{"type":"string","enum":["row","column"]}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.layout_justify", label: "배분", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["justify"],"properties":{"justify":{"type":"string","enum":["start","center","end","between"]}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.layout_align", label: "정렬", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["align"],"properties":{"align":{"type":"string","enum":["start","center","end","stretch"]}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.layout_gap", label: "간격", permission: Permission::Design, shortcut: "", args: NUMBER_PX, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.layout_padding", label: "안쪽 여백", permission: Permission::Design, shortcut: "", args: NUMBER_PX, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.align", label: "정렬 6", permission: Permission::Design, shortcut: "Alt+A", args: ALIGN, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "props.rotate_right", label: "오른쪽으로 90도 회전", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Slides, awaits_reply: false },
    CommandSpec { id: "props.rotate_left", label: "왼쪽으로 90도 회전", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Slides, awaits_reply: false },
    CommandSpec { id: "props.flip_horizontal", label: "좌우 대칭", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Slides, awaits_reply: false },
    CommandSpec { id: "props.flip_vertical", label: "상하 대칭", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Slides, awaits_reply: false },
    CommandSpec { id: "props.distribute", label: "균등 분배", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["axis"],"properties":{"axis":{"type":"string","enum":["h","v"]}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "props.page_size", label: "페이지 크기", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"preset":{"type":"string"},"width":{"type":"number"},"height":{"type":"number"}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.rename_page", label: "페이지 이름", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string"}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    // Effects and grid fields (GUI_DESIGN §9.1; lengths in px on canvases and slides, pt elsewhere).
    CommandSpec { id: "props.line_height", label: "줄 높이", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"value":{"type":"number","minimum":0}}}"#, scope: CommandScope::CanvasFigure, awaits_reply: false },
    CommandSpec { id: "props.letter_spacing", label: "자간", permission: Permission::Design, shortcut: "", args: NUMBER_PX, scope: CommandScope::CanvasFigure, awaits_reply: false },
    CommandSpec { id: "props.vertical_align", label: "세로 정렬", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["align"],"properties":{"align":{"type":"string","enum":["top","middle","bottom"]}}}"#, scope: CommandScope::CanvasFigure, awaits_reply: false },
    CommandSpec { id: "props.stroke_style", label: "선 모양", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"dash":{"type":"string","enum":["solid","dashed","dotted"]},"cap":{"type":"string","enum":["butt","round","square"]},"join":{"type":"string","enum":["miter","round","bevel"]}}}"#, scope: CommandScope::CanvasFigure, awaits_reply: false },
    CommandSpec { id: "props.gradient", label: "그라디언트", permission: Permission::Design, shortcut: "", args: r##"{"type":"object","required":["from","to"],"properties":{"from":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"to":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"},"angle":{"type":"number"}}}"##, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.gradient_remove", label: "단색으로", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.grid", label: "그리드", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"columns":{"type":"integer","minimum":1},"row_gap":{"type":"number","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.grid_span", label: "칸", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["span"],"properties":{"span":{"type":"integer","minimum":1},"node_id":{"type":"string"}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.padding_sides", label: "네 면 여백", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"top":{"type":"number","minimum":0},"right":{"type":"number","minimum":0},"bottom":{"type":"number","minimum":0},"left":{"type":"number","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.align_self", label: "자체 정렬", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["align"],"properties":{"align":{"type":"string","enum":["auto","start","center","end","stretch"]},"node_id":{"type":"string"},"node_ids":{"type":"array","items":{"type":"string"}}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "props.variant_style", label: "상태 스타일", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["variant"],"properties":{"variant":{"type":"string"},"node_id":{"type":"string"},"fill":{"type":"string"},"stroke":{"type":"string"},"color":{"type":"string"},"opacity":{"type":"number","minimum":0,"maximum":100},"bold":{"type":"boolean"},"italic":{"type":"boolean"},"font_size":{"type":"number","minimum":1}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.open_url", label: "URL 링크", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["url"],"properties":{"url":{"type":"string","maxLength":2048}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.interaction.set", label: "클릭 동작 변경", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["index","action"],"properties":{"index":{"type":"integer","minimum":0},"action":{"type":"string","enum":["navigate_page","toggle_visibility","set_variant","open_url","back"]},"target_id":{"type":"string"},"variant":{"type":"string"},"url":{"type":"string","maxLength":2048}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.interaction.remove", label: "클릭 동작 삭제", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["index"],"properties":{"index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.image.replace", label: "이미지 교체", permission: Permission::Content, shortcut: "", args: IMAGE_REPLACE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.image.crop", label: "이미지 자르기", permission: Permission::Design, shortcut: "", args: IMAGE_CROP, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.board_memos.set", label: "보드 메모 저장", permission: Permission::Content, shortcut: "", args: BOARD_MEMOS_SET, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.page_sections.set", label: "페이지 섹션 저장", permission: Permission::Content, shortcut: "", args: PAGE_SECTIONS_SET, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "layer.move_to", label: "레이어를 다른 곳으로", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["node_id","index"],"properties":{"node_id":{"type":"string"},"parent_id":{"type":"string"},"page_index":{"type":"integer","minimum":0},"index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    // Fixes a refusal callout offers for a lint finding (canvases and slides; lengths in px).
    CommandSpec { id: "fix.grow_to_min", label: "44 px로 키우기", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"node_id":{"type":"string"},"min_w":{"type":"number","minimum":1},"min_h":{"type":"number","minimum":1}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "fix.darken_text", label: "글자색 진하게", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"node_id":{"type":"string"},"min_ratio":{"type":"number","minimum":1}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "fix.grow_box", label: "상자 키우기", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"node_id":{"type":"string"}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "fix.shrink_text", label: "글자 줄이기", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"node_id":{"type":"string"}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "fix.grow_parent", label: "상위 프레임 키우기", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"node_id":{"type":"string"}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "fix.move_into_page", label: "페이지 안으로", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"node_id":{"type":"string"}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    // Pages of canvases and slides.
    CommandSpec { id: "page.remove", label: "페이지 삭제", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"page_index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "page.reorder", label: "페이지 순서", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["to_index"],"properties":{"page_index":{"type":"integer","minimum":0},"to_index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "slide.set_layout", label: "레이아웃", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["layout"],"properties":{"layout":{"type":"string"}}}"#, scope: CommandScope::Slides, awaits_reply: false },
    CommandSpec { id: "page.notes", label: "노트", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["notes"],"properties":{"notes":{"type":"string"},"page_index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::CanvasSlides, awaits_reply: false },
    CommandSpec { id: "slides.theme", label: "테마", permission: Permission::Design, shortcut: "", args: SLIDES_THEME, scope: CommandScope::Slides, awaits_reply: false },
    CommandSpec { id: "canvas.guides.set", label: "안내선 설정", permission: Permission::Design, shortcut: "", args: GUIDES_SET, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "canvas.guides.clear", label: "안내선 지우기", permission: Permission::Design, shortcut: "", args: GUIDES_CLEAR, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "page.component", label: "컴포넌트 소스 페이지", permission: Permission::Content, shortcut: "", args: PAGE_COMPONENT, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "component.instantiate", label: "컴포넌트 삽입", permission: Permission::Content, shortcut: "", args: COMPONENT_INSTANTIATE, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "component.detach", label: "컴포넌트 연결 해제", permission: Permission::Content, shortcut: "", args: NODE, scope: CommandScope::Canvas, awaits_reply: false },
    // Repeat and conditional groups (D21). The arguments are the ids and the values of one step; the stored spec is read from the document.
    CommandSpec { id: "repeat.create", label: "반복 만들기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["node_id","table_id"],"description":"최상위 항목을 컴포넌트 페이지로 옮기고, 같은 자리에 표의 데이터 행마다 그 컴포넌트를 펼칠 빈 그룹을 만듭니다.","properties":{"node_id":{"type":"string"},"table_id":{"type":"string"},"component_page_id":{"type":"string"},"group_id":{"type":"string"}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "repeat.bind", label: "반복 열 연결", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["group_id","bindings"],"properties":{"group_id":{"type":"string"},"bindings":{"type":"array","items":{"type":"object","required":["source_node_id","column"],"properties":{"source_node_id":{"type":"string"},"column":{"type":"integer","minimum":0}}}}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "repeat.clear", label: "반복 해제", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["group_id"],"properties":{"group_id":{"type":"string"}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "repeat.condition_set", label: "조건 설정", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["node_id","column","op"],"properties":{"node_id":{"type":"string"},"column":{"type":"integer","minimum":0},"op":{"type":"string","enum":["equals","not_equals","is_empty","is_not_empty"]},"value":{"type":"string"}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "repeat.condition_clear", label: "조건 해제", permission: Permission::Content, shortcut: "", args: NODE, scope: CommandScope::Canvas, awaits_reply: false },
    // Paper figures.
    CommandSpec { id: "figure.arrange_panels", label: "패널 다시 배치", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.remove_panel", label: "패널 삭제", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"panel_id":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.reorder_panels", label: "패널 순서", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["index"],"properties":{"panel_id":{"type":"string"},"index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.caption", label: "캡션", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["caption"],"properties":{"caption":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.panel_label", label: "패널 라벨", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["label"],"properties":{"label":{"type":"string"},"panel_id":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.plot", label: "차트 설정", permission: Permission::Data, shortcut: "", args: r#"{"type":"object","properties":{"panel_id":{"type":"string"},"kind":{"type":"string","enum":["bar","line","scatter"]},"x_column":{"type":"string"},"y_columns":{"type":"array","items":{"type":"string"}},"x_minimum":{"type":["number","null"]},"x_maximum":{"type":["number","null"]},"y_minimum":{"type":["number","null"]},"y_maximum":{"type":["number","null"]},"x_scale":{"type":"string","enum":["linear","log10"]},"y_scale":{"type":"string","enum":["linear","log10"]},"x_unit":{"type":"string"},"y_unit":{"type":"string"},"error_kind":{"type":"string","enum":["none","sd","sem","ci","range"]},"error_column":{"type":"string"},"error_lower_column":{"type":"string"},"error_upper_column":{"type":"string"},"error_count_column":{"type":"string"},"confidence_level":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.plot_display", label: "오차 기준 표시", permission: Permission::Design, shortcut: "", args: PLOT_DISPLAY, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.style", label: "요소 모양", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"target_id":{"type":"string"},"fill":{"type":"string"},"stroke":{"type":"string"},"stroke_width":{"type":"number","minimum":0},"color":{"type":"string"},"font_size":{"type":"number","minimum":1},"bold":{"type":"boolean"},"italic":{"type":"boolean"},"opacity":{"type":"number","minimum":0,"maximum":100},"dash":{"type":"string","enum":["solid","dashed","dotted"]}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.toggle_sheet", label: "데이터 시트", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.axis_label", label: "축 제목", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["axis","label"],"properties":{"axis":{"type":"string","enum":["x","y"]},"label":{"type":"string"},"panel_id":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.axis_ticks", label: "눈금 간격", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["axis","tick_step"],"properties":{"axis":{"type":"string","enum":["x","y"]},"tick_step":{"type":["number","null"],"minimum":0,"description":"눈금 간격. null이면 자동 눈금으로 되돌립니다."},"panel_id":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.put_dataset", label: "자료 넣기", permission: Permission::Data, shortcut: "", args: r#"{"type":"object","required":["dataset"],"properties":{"dataset":{"type":"object"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.put_evidence", label: "근거 넣기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"evidence":{"type":"object"},"text":{"type":"string"}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.diagram_provenance", label: "출처와 근거", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["element_id","origin","evidence_ids"],"properties":{"panel_id":{"type":"string"},"element_id":{"type":"string","minLength":1},"origin":{"type":["string","null"],"enum":["paper_evidence","user_authored","model_proposal"],"description":"도형의 출처. null이면 출처를 지웁니다. 연결선은 출처를 비울 수 없습니다."},"evidence_ids":{"type":"array","items":{"type":"string","minLength":1},"description":"그림에 있는 근거의 id 목록. 빈 배열이면 근거 연결을 지웁니다."}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.common_legend", label: "공통 범례", permission: Permission::Content, shortcut: "", args: r##"{"type":"object","required":["legend"],"properties":{"legend":{"description":"공통 범례 전체. null이면 범례를 지웁니다.","oneOf":[{"type":"object","required":["items"],"properties":{"items":{"type":"array","items":{"type":"object","required":["label","color"],"properties":{"label":{"type":"string","minLength":1},"color":{"type":"string","description":"#RRGGBB 또는 #RRGGBBAA"}}}},"placement":{"type":"string","enum":["bottom","top","right"]},"title":{"type":"string"}}},{"type":"null"}]}}}"##, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.output_profile", label: "출력 프로필 적용", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["profile"],"properties":{"profile":{"type":"string","enum":["single_column","one_half_column","double_column","high_res_print","presentation_16_9"]}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.visual_review", label: "시각 검토", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["review"],"properties":{"review":{"description":"시각 검토 전체. null이면 검토를 지웁니다. 승인하면 엔진이 지금 내용을 기록합니다.","oneOf":[{"type":"object","required":["state"],"properties":{"state":{"type":"string","enum":["pending","approved","needs_revision"]},"note":{"type":"string"}}},{"type":"null"}]}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.image_transform", label: "그림 자르기·회전", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["crop","rotation_millidegrees"],"properties":{"panel_id":{"type":"string"},"crop":{"description":"자를 영역(그림 픽셀). null이면 자르기를 해제합니다.","oneOf":[{"type":"object","required":["x","y","width","height"],"properties":{"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}}},{"type":"null"}]},"rotation_millidegrees":{"type":"integer","minimum":-359999,"maximum":359999,"description":"회전 각도(1/1000도). 360도 이상은 쓸 수 없습니다."}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    CommandSpec { id: "figure.image_calibration", label: "측정 보정", permission: Permission::Data, shortcut: "", args: r#"{"type":"object","required":["calibration"],"properties":{"panel_id":{"type":"string"},"calibration":{"description":"측정 보정. null이면 보정을 지웁니다.","oneOf":[{"type":"object","required":["length","unit","pixel_span"],"properties":{"length":{"type":"string","minLength":1,"description":"실제 길이. 0보다 큰 십진수 문자열"},"unit":{"type":"string","minLength":1},"pixel_span":{"type":"string","minLength":1,"description":"같은 길이의 픽셀 간격. 0보다 큰 십진수 문자열"},"evidence_id":{"type":"string","minLength":1}}},{"type":"null"}]}}}"#, scope: CommandScope::Figure, awaits_reply: false },
    // Text documents.
    CommandSpec { id: "doc.paragraph_format", label: "문단 서식", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"paragraph_id":{"type":"string"},"align":{"type":"string","enum":["left","center","right","justify","distribute"]},"indent":{"type":"number"},"space_before":{"type":"number","minimum":0},"space_after":{"type":"number","minimum":0},"line_spacing":{"type":"number","minimum":0},"line_spacing_percent":{"type":"number","minimum":1,"maximum":1000},"left_indent":{"type":"number"},"right_indent":{"type":"number"},"list":{"type":"string","enum":["bullet","numbered","none"]},"marker":{"type":"string","minLength":1,"maxLength":32}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.page_setup", label: "쪽 설정", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"section_id":{"type":"string"},"paper":{"type":"string","enum":["a4","letter"]},"orientation":{"type":"string","enum":["portrait","landscape"]},"width":{"type":"number","minimum":1},"height":{"type":"number","minimum":1},"margin_left":{"type":"number","minimum":0},"margin_top":{"type":"number","minimum":0},"margin_right":{"type":"number","minimum":0},"margin_bottom":{"type":"number","minimum":0},"columns":{"type":"integer","minimum":1,"maximum":13},"column_spacing":{"type":"number","minimum":0},"hide_first_header":{"type":"boolean"},"hide_first_footer":{"type":"boolean"},"section_start":{"type":"string","enum":["next_page","continuous","even_page","odd_page"]}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.named_style", label: "스타일 바꾸기", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string"},"font_family":{"type":"string"},"font_size":{"type":"number","minimum":1},"color":{"type":"string"},"bold":{"type":"boolean"},"italic":{"type":"boolean"},"clear_overrides":{"type":"boolean"}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.insert_rows_above", label: "위에 삽입", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.insert_rows_below", label: "아래에 삽입", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.insert_columns_left", label: "왼쪽에 삽입", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.insert_columns_right", label: "오른쪽에 삽입", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.delete_rows", label: "행 삭제", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.delete_columns", label: "열 삭제", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.delete_table", label: "표 삭제", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.merge_cells", label: "셀 병합", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.row_height", label: "행 높이", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["height"],"properties":{"height":{"type":"number","exclusiveMinimum":0,"maximum":1584,"description":"커서가 있는 행의 높이(pt). 높이가 고정인 행은 고정으로 남고, 나머지는 최소 높이가 됩니다."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.align_cells", label: "셀 세로 맞춤", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["align"],"properties":{"align":{"type":"string","enum":["top","middle","bottom"]}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.split_cell", label: "셀 분할", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"rows":{"type":"integer","minimum":1,"maximum":63},"columns":{"type":"integer","minimum":1,"maximum":63}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.cell_borders", label: "셀 테두리", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["borders"],"properties":{"borders":{"type":"string","enum":["top","bottom","left","right","outside","all","none"],"description":"고른 칸들의 테두리. top, bottom, left, right: 고른 영역의 그 가장자리(있으면 지웁니다). outside: 네 가장자리. all: 칸마다 네 변. none: 지우기."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.cell_shading", label: "셀 음영", permission: Permission::Design, shortcut: "", args: r##"{"type":"object","required":["color"],"properties":{"color":{"type":"string","description":"#RRGGBB 또는 none(색 없음). 고른 칸에 칠합니다."}}}"##, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.table.unmerge_cell", label: "병합 해제", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Hangul, awaits_reply: false },
    CommandSpec { id: "doc.page_break", label: "쪽 나누기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"paragraph_id":{"type":"string"},"offset":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Hangul, awaits_reply: false },
    CommandSpec { id: "doc.picture_size", label: "그림 크기", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["width","height"],"properties":{"image_id":{"type":"string","minLength":1,"description":"그림의 id. 없으면 고른 그림."},"width":{"type":"number","minimum":1,"maximum":1000,"description":"mm"},"height":{"type":"number","minimum":1,"maximum":1000,"description":"mm"}}}"#, scope: CommandScope::Hangul, awaits_reply: false },
    CommandSpec { id: "doc.table_columns", label: "열 너비", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["column_widths"],"properties":{"table_id":{"type":"string"},"column_widths":{"type":"array","items":{"type":"number"}}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.section_break", label: "구역 나누기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"paragraph_id":{"type":"string"},"start":{"type":"string","enum":["next_page","continuous","even_page","odd_page"]}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.column_break", label: "단 나누기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"paragraph_id":{"type":"string"},"offset":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Docx, awaits_reply: false },
    CommandSpec { id: "doc.footnote", label: "각주 삽입", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["text"],"properties":{"paragraph_id":{"type":"string"},"offset":{"type":"integer","minimum":0},"text":{"type":"string","minLength":1}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.endnote", label: "미주 삽입", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["text"],"properties":{"paragraph_id":{"type":"string"},"offset":{"type":"integer","minimum":0},"text":{"type":"string","minLength":1}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.bookmark", label: "책갈피", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["name"],"properties":{"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0},"name":{"type":"string","minLength":1,"maxLength":200}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.cross_reference", label: "상호 참조", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["bookmark"],"properties":{"paragraph_id":{"type":"string"},"offset":{"type":"integer","minimum":0},"bookmark":{"type":"string","minLength":1},"hyperlink":{"type":"boolean"}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.caption", label: "캡션 삽입", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"target_id":{"type":"string"},"offset":{"type":"integer","minimum":0},"label":{"type":"string","minLength":1,"maxLength":40},"title":{"type":"string","maxLength":2000},"above":{"type":"boolean"},"number_format":{"type":"string","enum":["ARABIC","ROMAN","roman","ALPHABETIC","alphabetic","CIRCLENUM","GANADA","CHOSUNG"],"description":"번호 매기기. 주면 같은 레이블의 기존 캡션도 이 형식이 됩니다."},"exclude_label":{"type":"boolean"}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.text_box", label: "텍스트 상자", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["text"],"properties":{"paragraph_id":{"type":"string"},"offset":{"type":"integer","minimum":0},"text":{"type":"string","minLength":1,"maxLength":20000},"width":{"type":"number","minimum":7.2,"maximum":1584},"height":{"type":"number","minimum":7.2,"maximum":1584},"wrap":{"type":"string","enum":["inline","square","top_and_bottom","in_front","behind"],"description":"텍스트 줄 바꿈. inline(기본): 텍스트 줄 안. 나머지는 떠 있는 상자."},"left":{"type":"number","minimum":-1584,"maximum":1584,"description":"떠 있는 상자: 단 왼쪽에서 (pt)."},"top":{"type":"number","minimum":-1584,"maximum":1584,"description":"떠 있는 상자: 단락 위에서 (pt)."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.page_color", label: "페이지 색", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"color":{"type":"string","pattern":"^#?[0-9A-Fa-f]{6}$","description":"RRGGBB. 없으면 페이지 색을 지웁니다(색 없음)."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.page_borders", label: "페이지 테두리", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["style"],"properties":{"style":{"type":"string","enum":["single","double","none"],"description":"상자의 선 종류(실선, 이중선). none: 페이지 테두리를 지웁니다."},"size":{"type":"integer","minimum":2,"maximum":96,"description":"선 굵기(1/8 pt). 기본 4(½ pt)."},"color":{"type":"string","pattern":"^#?[0-9A-Fa-f]{6}$","description":"RRGGBB. 없으면 자동."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.endnote_position", label: "미주 위치", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["section_end"],"properties":{"section_end":{"type":"boolean","description":"true: 구역 끝, false: 문서 끝."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.shape", label: "도형", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["shape"],"properties":{"shape":{"type":"string","enum":["rectangle","ellipse","line","arrow","rounded_rectangle","triangle","diamond","right_arrow","left_arrow","rectangle_callout","star5"],"description":"HWPX 문서는 rectangle, ellipse, line, arrow만 넣습니다."},"paragraph_id":{"type":"string"},"offset":{"type":"integer","minimum":0},"width":{"type":"number","exclusiveMinimum":0,"description":"pt, 기본 144"},"height":{"type":"number","minimum":0,"description":"pt, 기본 72"},"left":{"type":"number","description":"단에서 pt"},"top":{"type":"number","description":"단락 위에서 pt"}},"additionalProperties":false}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.watermark", label: "워터마크", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"text":{"type":"string","enum":["기밀","복사 금지","초안","예제","급함","긴급"],"description":"Word 워터마크 갤러리의 글. 없으면 워터마크를 지웁니다."},"horizontal":{"type":"boolean","description":"true: 가로(갤러리의 2번), 아니면 대각선(1번)."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.update_fields", label: "필드 업데이트", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.header_footer", label: "머리글/바닥글 편집", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["part","text"],"properties":{"part":{"type":"string","enum":["header","footer"]},"text":{"type":"string"},"unlink":{"type":"boolean"},"fields":{"type":"boolean","description":"true: {PAGE}와 {NUMPAGES}를 쪽 번호와 쪽 수 필드로 씁니다."},"pages":{"type":"string","enum":["default","odd","even","first"],"description":"default는 모든 쪽(짝수 쪽을 따로 지정하면 홀수 쪽), even은 짝수 쪽, first는 구역 첫 쪽입니다. 한글에서 첫 쪽에 다른 글을 넣으려면 둘째 쪽에 시작하는 문단이 필요합니다."},"paragraph_id":{"type":"string"}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.paragraph_style", label: "스타일 적용", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["style"],"properties":{"paragraph_id":{"type":"string"},"style":{"type":"string","minLength":1,"description":"단락 스타일의 styleId 또는 이름(예: Heading1, heading 1)."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.track_changes", label: "변경 내용 추적", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["on"],"properties":{"on":{"type":"boolean"}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.comment", label: "새 메모", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["text"],"properties":{"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0},"text":{"type":"string","minLength":1,"description":"메모 내용. 범위가 비면 커서가 놓인 낱말에 답니다."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.comment_delete", label: "메모 삭제", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["comment_id"],"properties":{"comment_id":{"type":"string","minLength":1,"description":"native.preserved[\"docx.comments\"]의 id."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.comment_reply", label: "메모 회신", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["comment_id","text"],"properties":{"comment_id":{"type":"string","minLength":1,"description":"native.preserved[\"docx.comments\"]의 id. 회신의 id를 주면 그 스레드의 첫 메모에 답니다."},"text":{"type":"string","minLength":1,"description":"회신 내용."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.comment_done", label: "메모 완료", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["comment_id","done"],"properties":{"comment_id":{"type":"string","minLength":1,"description":"native.preserved[\"docx.comments\"]의 id."},"done":{"type":"boolean","description":"true: 완료로 표시, false: 다시 열기."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.toc", label: "목차 삽입", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"paragraph_id":{"type":"string","description":"이 문단이 든 블록 앞에 넣습니다. 없으면 커서의 블록, 그것도 없으면 문서 처음."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.revisions", label: "변경 내용 모두 적용/거절", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["accept"],"properties":{"accept":{"type":"boolean","description":"true: 모두 적용, false: 모두 거절."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.revision", label: "변경 내용 하나 적용/적용 안 함", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["accept"],"properties":{"accept":{"type":"boolean","description":"true: 적용, false: 적용 안 함."},"revision_id":{"type":"string","minLength":1,"description":"native.preserved[\"docx.revisions\"]의 id. 없으면 고른 글자의 변경이나 커서 바로 뒤 글자의 변경을 처리하고 다음 변경을 고릅니다."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.revision_previous", label: "이전 변경 내용", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.revision_next", label: "다음 변경 내용", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.borders", label: "테두리", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["sides"],"properties":{"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0},"sides":{"type":"array","items":{"type":"string","enum":["top","bottom","left","right"]},"description":"빈 배열은 테두리 없음."},"mode":{"type":"string","enum":["toggle","add","replace"],"description":"기본 toggle(Word의 테두리 단추). 단락 일부를 고르면 글자에 상자 테두리를 씁니다."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.shading", label: "음영", permission: Permission::Design, shortcut: "", args: r##"{"type":"object","required":["color"],"properties":{"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0},"color":{"type":"string","description":"#RRGGBB 또는 none(색 없음). 단락 일부를 고르면 그 글자에, 아니면 단락에 칠합니다."}}}"##, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.hyperlink", label: "링크", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["url"],"properties":{"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0},"url":{"type":"string","minLength":1},"tooltip":{"type":"string","description":"화면 설명(ScreenTip)."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.list_template", label: "다단계 목록", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"paragraph_id":{"type":"string"},"template":{"type":"integer","minimum":1,"maximum":4,"description":"Word 다단계 목록 갤러리 항목: 1 (1, 1.1), 2 (1., 1.1.), 3 (１, １-１), 4 (１, 가)). 없으면 목록 수준 변경."},"level":{"type":"integer","minimum":0,"maximum":8}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.list_indent", label: "들여쓰기 늘림/줄임", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["step"],"properties":{"paragraph_id":{"type":"string"},"step":{"type":"integer","enum":[1,-1],"description":"1: 들여쓰기 늘림(Tab), -1: 줄임(Shift+Tab). 목록의 둘째 항목부터는 목록 수준을 바꿉니다(Word와 같음)."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.change_case", label: "대/소문자 바꾸기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["case"],"properties":{"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0},"case":{"type":"string","enum":["sentence","lower","upper","title","toggle"],"description":"범위가 비면 커서가 놓인 낱말을 바꿉니다."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.format_painter", label: "서식 복사", permission: Permission::Read, shortcut: "", args: PAINTER_ARGS, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.copy", label: "복사", permission: Permission::Read, shortcut: "", args: TEXT_RANGE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.cut", label: "잘라내기", permission: Permission::Content, shortcut: "", args: TEXT_RANGE, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.paste", label: "붙여넣기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0},"text_only":{"type":"boolean","description":"true: 서식 없이 텍스트만 붙여넣습니다."}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "doc.theme_fonts", label: "테마 글꼴", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","required":["heading","body"],"properties":{"heading":{"type":"string","minLength":1},"body":{"type":"string","minLength":1}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    // Text.
    CommandSpec { id: "text.set", label: "글 바꾸기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["node_id","text"],"properties":{"node_id":{"type":"string"},"text":{"type":"string"}}}"#, scope: CommandScope::TextSetSupported, awaits_reply: false },
    CommandSpec { id: "text.replace_all", label: "모두 바꾸기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["find","text"],"properties":{"find":{"type":"string","minLength":1},"text":{"type":"string"}}}"#, scope: CommandScope::OfficeText, awaits_reply: false },
    CommandSpec { id: "text.replace", label: "문단 글 바꾸기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["text"],"properties":{"text":{"type":"string"},"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "text.style_range", label: "고른 글자 모양", permission: Permission::Design, shortcut: "", args: r#"{"type":"object","properties":{"paragraph_id":{"type":"string"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0},"bold":{"type":"boolean"},"italic":{"type":"boolean"},"underline":{"type":"boolean"},"strikethrough":{"type":"boolean"},"font_size":{"type":"number","minimum":1},"font_family":{"type":"string","description":"글꼴 상자: 한글·한자 글꼴이면 한글 글꼴로도 씁니다(Word와 같음)."},"east_asia_family":{"type":"string","description":"한글 글꼴만 따로 정합니다(Word 문서)."},"color":{"type":"string"},"highlight":{"type":"string","description":"텍스트 강조 색: Word 강조 색의 #RRGGBB, 또는 none(색 없음)."},"baseline":{"type":"string","enum":["superscript","subscript","none"]},"clear_formatting":{"type":"boolean"},"char_ratio":{"type":"integer","minimum":50,"maximum":200,"description":"한글 문서 장평(%)"},"char_rel_size":{"type":"integer","minimum":10,"maximum":250,"description":"한글 문서 상대 크기(%)"},"char_offset":{"type":"integer","minimum":-100,"maximum":100,"description":"한글 문서 글자 위치(%)"},"letter_spacing_percent":{"type":"integer","minimum":-50,"maximum":50,"description":"한글 문서 자간(%)"}}}"#, scope: CommandScope::Flow, awaits_reply: false },
    CommandSpec { id: "text.list", label: "목록", permission: Permission::Content, shortcut: "", args: TEXT_LIST, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "web.replace_source", label: "소스 바꾸기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["content"],"properties":{"path":{"type":"string"},"content":{"type":"string"},"expected_hash":{"type":"string"}}}"#, scope: CommandScope::Web, awaits_reply: false },
    CommandSpec { id: "web.mapped_edit", label: "매핑 값 바꾸기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["mapping_id","property","value"],"properties":{"path":{"type":"string"},"mapping_id":{"type":"string","minLength":1},"property":{"type":"string","minLength":1},"value":{"type":"string"},"expected_hash":{"type":"string"}}}"#, scope: CommandScope::Web, awaits_reply: false },
    CommandSpec { id: "web.edit_mode", label: "편집 모드", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","properties":{"on":{"type":"boolean"}}}"#, scope: CommandScope::Web, awaits_reply: false },
    CommandSpec { id: "web.open_file", label: "파일 열기", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","required":["path"],"properties":{"path":{"type":"string","minLength":1}}}"#, scope: CommandScope::Web, awaits_reply: false },
    // AI requests.
    CommandSpec { id: "ai.request", label: "요청 보내기", permission: Permission::Content, shortcut: "Ctrl+Enter", args: PROMPT, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "ai.cancel", label: "취소", permission: Permission::Content, shortcut: "", args: AI_CANCEL, scope: CommandScope::Editor, awaits_reply: true },
    CommandSpec { id: "ai.retry", label: "다시 요청", permission: Permission::Content, shortcut: "", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "ai.undo_change", label: "되돌리기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["change_id"],"properties":{"change_id":{"type":"string"}}}"#, scope: CommandScope::Editor, awaits_reply: true },
    CommandSpec { id: "layer.move", label: "레이어 옮기기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["node_id","index"],"properties":{"node_id":{"type":"string"},"index":{"type":"integer","minimum":0}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "ai.toggle_intent", label: "의도 고르기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","anyOf":[{"type":"object","required":["intent"]},{"type":"object","required":["mode"]}],"properties":{"intent":{"type":"string","enum":["content","design","data"]},"mode":{"type":"string","enum":["both","design_only","content_only"]}}}"#, scope: CommandScope::Editor, awaits_reply: false },
    // Files and export.
    CommandSpec { id: "file.save", label: "저장", permission: Permission::FileWrite, shortcut: "Ctrl+S", args: FILE_SAVE, scope: CommandScope::Editor, awaits_reply: true },
    CommandSpec { id: "file.save_as", label: "다른 이름으로 저장", permission: Permission::FileWrite, shortcut: "Ctrl+Shift+S", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "file.export", label: "내보내기", permission: Permission::FileWrite, shortcut: "Ctrl+E", args: FILE_EXPORT, scope: CommandScope::Editor, awaits_reply: true },
    CommandSpec { id: "file.export_selection", label: "선택 내보내기", permission: Permission::FileWrite, shortcut: "", args: r#"{"type":"object","description":"선택한 캔버스 항목만 내보냅니다.","required":["format","target_path"],"properties":{"format":{"type":"string","enum":["png","svg"]},"target_path":{"type":"string"},"overwrite":{"type":"boolean"},"expected_target_hash":{"type":"string"},"allowed_losses":{"type":"array","items":{"type":"string"}},"scale":{"type":"integer","enum":[1,2,3]},"background":{"type":"string","enum":["page","transparent"]}}}"#, scope: CommandScope::Canvas, awaits_reply: false },
    CommandSpec { id: "file.overwrite", label: "원본에 덮어쓰기", permission: Permission::FileWrite, shortcut: "", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "file.dismiss_loss", label: "손실 허용하고 내보내기", permission: Permission::FileWrite, shortcut: "", args: NONE, scope: CommandScope::Editor, awaits_reply: false },
    // Figures and web.
    CommandSpec { id: "figure.update_link", label: "그림 갱신", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","properties":{"node_id":{"type":"string"}}}"#, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "figure.open_source", label: "원본 열기", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","properties":{"node_id":{"type":"string"}}}"#, scope: CommandScope::Editor, awaits_reply: false },
    CommandSpec { id: "web.refresh", label: "새로 고침", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Web, awaits_reply: false },
    // Home.
    CommandSpec { id: "home.create", label: "만들기", permission: Permission::Content, shortcut: "Enter", args: CREATE, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.attach", label: "첨부", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","required":["path"],"properties":{"path":{"type":"string"}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.view", label: "목록 또는 격자", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","required":["view"],"properties":{"view":{"type":"string","enum":["list","grid"]}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.starred_only", label: "별표만", permission: Permission::Read, shortcut: "", args: BOOL, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.star", label: "별표", permission: Permission::Read, shortcut: "", args: ARTIFACT, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.mode", label: "디자인 또는 코드", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","required":["mode"],"properties":{"mode":{"type":"string","enum":["design","code"]}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.design_system", label: "디자인 시스템 고르기", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","properties":{"design_system":{"type":"string","enum":[""]}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.tile", label: "타일 고르기", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","required":["tile"],"properties":{"tile":{"type":"string","enum":["blank","mobile","ui","wireframe","slides","document","workbook","resume","poster","social","figure","diagram","web","animation"]}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.tab", label: "홈 탭", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","required":["tab"],"properties":{"tab":{"type":"string","enum":["projects","templates"]}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.preset", label: "크기 고르기", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","properties":{"preset":{"type":"string"},"width":{"type":"number","minimum":1},"height":{"type":"number","minimum":1}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.runner", label: "실행기 고르기", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","properties":{"runtime":{"type":"string","enum":["claude","agy","codex"]},"model":{"type":"string"},"effort":{"type":"string","enum":["minimal","low","medium","high","xhigh","max"]}}}"#, scope: CommandScope::Always, awaits_reply: false },
    CommandSpec { id: "home.search", label: "프로젝트 찾기", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","required":["text"],"properties":{"text":{"type":"string"}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.use_template", label: "템플릿으로 만들기", permission: Permission::Content, shortcut: "", args: r#"{"type":"object","required":["template"],"properties":{"template":{"type":"string","minLength":1},"title":{"type":"string"},"kind":{"type":"string","enum":["canvas","web_code"]}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "home.workspace", label: "작업공간 열기", permission: Permission::Read, shortcut: "", args: r#"{"type":"object","properties":{"path":{"type":"string"}}}"#, scope: CommandScope::Home, awaits_reply: false },
    CommandSpec { id: "workbook.format_painter", label: "서식 복사", permission: Permission::Read, shortcut: "", args: PAINTER_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cell_style_apply", label: "셀 스타일 적용", permission: Permission::Design, shortcut: "", args: NAME_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cell_style_new", label: "새 셀 스타일", permission: Permission::Design, shortcut: "", args: NAME_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cell_style_modify", label: "셀 스타일 수정", permission: Permission::Design, shortcut: "", args: NAME_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cell_style_delete", label: "셀 스타일 삭제", permission: Permission::Design, shortcut: "", args: NAME_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_style", label: "표로 서식 지정", permission: Permission::Design, shortcut: "", args: TABLE_STYLE_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_totals", label: "요약 행", permission: Permission::Data, shortcut: "", args: ON_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_total_function", label: "요약 행 계산", permission: Permission::Data, shortcut: "", args: TABLE_TOTAL_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_banded_rows", label: "가로 띠 행", permission: Permission::Design, shortcut: "", args: ON_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_banded_columns", label: "세로 띠 열", permission: Permission::Design, shortcut: "", args: ON_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_first_column", label: "첫 열", permission: Permission::Design, shortcut: "", args: ON_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_last_column", label: "마지막 열", permission: Permission::Design, shortcut: "", args: ON_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.find", label: "찾기", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.replace", label: "바꾸기", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.goto", label: "이동", permission: Permission::Read, shortcut: "", args: GOTO_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.view_gridlines", label: "눈금선", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.view_headings", label: "머리글", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.view_formula_bar", label: "수식 입력줄", permission: Permission::Read, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.zoom_100", label: "100%", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.zoom_selection", label: "선택 영역 확대/축소", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.split", label: "나누기", permission: Permission::Design, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cell_style_dialog", label: "셀 스타일 대화상자", permission: Permission::Read, shortcut: "", args: OPTIONAL_NAME_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.cell_style_duplicate", label: "셀 스타일 복제", permission: Permission::Design, shortcut: "", args: NAME_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_header", label: "머리글 행", permission: Permission::Design, shortcut: "", args: ON_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_filter", label: "필터 단추", permission: Permission::Design, shortcut: "", args: ON_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_resize", label: "표 크기 조정", permission: Permission::Data, shortcut: "", args: RANGE_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_to_range", label: "범위로 변환", permission: Permission::Data, shortcut: "", args: NONE, scope: CommandScope::Workbook, awaits_reply: false },
    CommandSpec { id: "workbook.table_rename", label: "표 이름 바꾸기", permission: Permission::Data, shortcut: "", args: TABLE_NAME_ARGS, scope: CommandScope::Workbook, awaits_reply: false },
];

/// Commands whose engine path or control is not built yet. They stay in the registry, agents see
/// them as `enabled: false`, and no control on screen shows them (no control that does not work).
pub const NOT_WIRED: &[&str] = &[
    "add.pen", "add.pencil", "add.memo", "add.arrow",
    // A window serves one workspace host; opening another workspace needs the host to restart on it.
    "file.overwrite", "home.workspace",
];

/// Whether the command has a built engine path and control.
pub fn available(id: &str) -> bool {
    !NOT_WIRED.contains(&id)
}

/// The permission class the UI channel reports: starting an AI job is `agent_start`, design and
/// content changes are `change`, a file write is `file_write`, and the rest is `read`.
pub fn ui_permission(spec: &CommandSpec) -> UiPermission {
    match (spec.id, spec.permission) {
        ("ai.request" | "ai.retry" | "home.create", _) => UiPermission::AgentStart,
        (_, Permission::Read) => UiPermission::Read,
        (_, Permission::Design | Permission::Content | Permission::Data) => UiPermission::Change,
        (_, Permission::FileWrite) => UiPermission::FileWrite,
    }
}

/// The intents a shared design-system link changes in a document of `kind`. A WebCode project's link also writes the entry file's
/// stylesheet link, so it changes content too. The UI listing, the run check and the GUI dispatch all read this one definition.
pub fn design_system_link_intents(kind: ArtifactKind) -> BTreeSet<Intent> {
    match kind {
        ArtifactKind::WebCode => [Intent::Design, Intent::Content].into_iter().collect(),
        _ => [Intent::Design].into_iter().collect(),
    }
}

/// The intents a command changes in a document of `kind`; a run must allow every one of them. Starting a job changes nothing by
/// itself.
pub fn ui_intents_for(spec: &CommandSpec, kind: ArtifactKind) -> BTreeSet<Intent> {
    // The AI intent switch names all of them.
    if spec.id == "ai.toggle_intent" {
        return [Intent::Design, Intent::Content, Intent::Data].into_iter().collect();
    }
    if spec.id == "canvas.design_system.set" {
        return design_system_link_intents(kind);
    }
    if spec.id == "workbook.filter_sort" {
        return [Intent::Content, Intent::Design, Intent::Data].into_iter().collect();
    }
    if spec.id == "add.figure_image" || spec.id == "workbook.merge_center" || spec.id == "workbook.clear_all" || matches!(spec.id, "workbook.sum" | "workbook.average" | "workbook.count" | "workbook.max" | "workbook.min" | "workbook.sort_ascending" | "workbook.sort_descending" | "workbook.paste" | "workbook.paste_values" | "workbook.paste_formats" | "doc.paste" | "doc.page_break") {
        return [Intent::Content, Intent::Design].into_iter().collect();
    }
    // An output profile restyles the panels (design) and, when the figure has a common legend whose swatches show the
    // recoloured series, recolours the legend too (SetCommonLegend, content). The registry names both; the window's published
    // list names content only while the open figure has a common legend (`DesktopApp::command_intents`).
    if spec.id == "figure.output_profile" {
        return [Intent::Design, Intent::Content].into_iter().collect();
    }
    match (ui_permission(spec), spec.permission) {
        (UiPermission::Change, Permission::Design) => [Intent::Design].into_iter().collect(),
        (UiPermission::Change, Permission::Data) => [Intent::Data].into_iter().collect(),
        (UiPermission::Change, _) => [Intent::Content].into_iter().collect(),
        _ => BTreeSet::new(),
    }
}

/// `ui_intents_for` a Canvas document: the intents the registry snapshot describes.
#[cfg(test)]
pub fn ui_intents(spec: &CommandSpec) -> BTreeSet<Intent> {
    ui_intents_for(spec, ArtifactKind::Canvas)
}

/// The command with this id.
pub fn find(id: &str) -> Option<&'static CommandSpec> {
    // The window looks up every command's scope each frame (`DesktopApp::command_enabled_for_current_kind`), so the table is
    // indexed once. The first entry of an id wins, as a scan of the table finds it.
    static INDEX: std::sync::OnceLock<std::collections::HashMap<&'static str, usize>> = std::sync::OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let mut index = std::collections::HashMap::with_capacity(COMMANDS.len());
        for (at, spec) in COMMANDS.iter().enumerate() {
            index.entry(spec.id).or_insert(at);
        }
        index
    });
    index.get(id).map(|&at| &COMMANDS[at])
}

/// Checks `args` against the command's schema. Supports the subset the table uses: an object with
/// `required`, typed properties (string, number, integer, boolean), `enum`, `minimum`, `maximum`
/// and `pattern` for strings. Extra keys are allowed. A null for an optional property is the same as
/// an absent one, unless the property's own schema lists null (see `absent_nulls`).
pub fn validate(spec: &CommandSpec, args: &Value) -> Result<(), String> {
    let schema: Value = serde_json::from_str(spec.args).map_err(|error| format!("schema of {}: {error}", spec.id))?;
    check(&schema, args, spec.id, &[])
}

/// The arguments with the nulls that `validate` treats as absent removed, down through the declared object properties,
/// their `oneOf`/`anyOf` alternatives and the array items. A handler then sees such a property absent, as `validate`
/// already does. A null for a required property stays, and `validate` refuses it unless the property's schema lists null.
pub fn without_absent_nulls(spec: &CommandSpec, mut args: Value) -> Value {
    if let Ok(schema) = serde_json::from_str::<Value>(spec.args) {
        remove_absent_nulls(&schema, &mut args);
    }
    args
}

/// `inherited` names the keys that are absent from the object `value` at the level above: alternatives are
/// checked against that same object, so they must see the same absent keys.
fn check(schema: &Value, value: &Value, path: &str, inherited: &[&str]) -> Result<(), String> {
    let mut absent: Vec<&str> = inherited.to_vec();
    if let Some(map) = value.as_object() {
        absent.extend(absent_nulls(schema, map));
    }
    if let Some(alternatives) = schema.get("oneOf").and_then(Value::as_array) {
        let matches = alternatives.iter().filter(|alternative| check(alternative, value, path, &absent).is_ok()).count();
        return if matches == 1 { Ok(()) } else { Err(format!("{path}: expected exactly one allowed value shape")) };
    }
    if let Some(alternatives) = schema.get("anyOf").and_then(Value::as_array) {
        if !alternatives.iter().any(|alternative| check(alternative, value, path, &absent).is_ok()) {
            return Err(format!("{path}: none of the allowed argument sets is given"));
        }
    }
    // A type is one name or a list of names (`["array", "null"]`); a schema without one accepts any value.
    let kinds: Vec<&str> = match schema.get("type") {
        Some(Value::String(kind)) => vec![kind.as_str()],
        Some(Value::Array(kinds)) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => return Ok(()),
    };
    if !kinds.iter().any(|kind| type_matches(kind, value)) {
        return Err(format!("{path}: expected {}", kinds.join(" or ")));
    }
    if value.is_null() {
        return Ok(());
    }
    if let Some(map) = value.as_object() {
        for key in schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if !map.contains_key(key) || absent.contains(&key) {
                return Err(format!("{path}: missing `{key}`"));
            }
        }
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            for (key, property) in properties {
                if absent.contains(&key.as_str()) {
                    continue;
                }
                if let Some(child) = map.get(key) {
                    check(property, child, &format!("{path}.{key}"), &[])?;
                }
            }
        }
        return Ok(());
    }
    if let Some(items) = value.as_array() {
        if let Some(item_schema) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                check(item_schema, item, &format!("{path}[{index}]"), &[])?;
            }
        }
        return Ok(());
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if !options.contains(value) {
            return Err(format!("{path}: `{value}` is not one of the allowed values"));
        }
    }
    if let Some(number) = value.as_f64() {
        if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64) {
            if number < minimum {
                return Err(format!("{path}: must be at least {minimum}"));
            }
        }
        if let Some(maximum) = schema.get("maximum").and_then(Value::as_f64) {
            if number > maximum {
                return Err(format!("{path}: must be at most {maximum}"));
            }
        }
    }
    if let (Some(text), Some(pattern)) = (value.as_str(), schema.get("pattern").and_then(Value::as_str)) {
        if !matches_hex_colour(pattern, text) {
            return Err(format!("{path}: does not match {pattern}"));
        }
    }
    if let (Some(text), Some(minimum)) = (value.as_str(), schema.get("minLength").and_then(Value::as_u64)) {
        if text.chars().count() < minimum as usize {
            return Err(format!("{path}: must contain at least {minimum} characters"));
        }
    }
    Ok(())
}

/// The keys of `map` that count as absent under `schema`: a null for a declared property that the schema does not
/// require and that refuses null. A property whose schema lists null keeps its null as a value of its own: a
/// figure's axis limit is cleared by null, and absence would keep it.
fn absent_nulls<'a>(schema: &Value, map: &'a serde_json::Map<String, Value>) -> Vec<&'a str> {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    map.iter()
        .filter(|(key, value)| {
            value.is_null()
                && !is_required(schema, key.as_str())
                && properties.get(key.as_str()).is_some_and(|property| check(property, value, "", &[]).is_err())
        })
        .map(|(key, _)| key.as_str())
        .collect()
}

fn is_required(schema: &Value, key: &str) -> bool {
    schema.get("required").and_then(Value::as_array).is_some_and(|names| names.iter().any(|name| name.as_str() == Some(key)))
}

/// The schema and each `oneOf`/`anyOf` alternative below it: `check` applies every one of them to the same value.
fn schema_levels<'a>(schema: &'a Value, levels: &mut Vec<&'a Value>) {
    levels.push(schema);
    for keyword in ["oneOf", "anyOf"] {
        for alternative in schema.get(keyword).and_then(Value::as_array).into_iter().flatten() {
            schema_levels(alternative, levels);
        }
    }
}

/// Whether a level declares `key` with a type that takes null: then its null is a value, not an absence.
fn declares_null(levels: &[&Value], key: &str) -> bool {
    levels.iter().any(|level| {
        level
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|properties| properties.get(key))
            .is_some_and(|property| check(property, &Value::Null, "", &[]).is_ok())
    })
}

/// Removes the nulls that `check` reads as absent, at every level it checks: the value's schema and its `oneOf`/`anyOf`
/// alternatives, down through the declared object properties and the array items. A key that the value's own schema
/// requires keeps its null, and so does a key that some level declares as taking null.
fn remove_absent_nulls(schema: &Value, value: &mut Value) {
    let mut levels = Vec::new();
    schema_levels(schema, &mut levels);
    if let Some(items) = value.as_array_mut() {
        for item_schema in levels.iter().filter_map(|&level| level.get("items")) {
            for item in items.iter_mut() {
                remove_absent_nulls(item_schema, item);
            }
        }
        return;
    }
    let Some(map) = value.as_object_mut() else {
        return;
    };
    let mut absent: Vec<String> = Vec::new();
    for &level in &levels {
        for key in absent_nulls(level, map) {
            if !is_required(schema, key) && !declares_null(&levels, key) && !absent.iter().any(|known| known.as_str() == key) {
                absent.push(key.to_owned());
            }
        }
    }
    for key in &absent {
        map.remove(key);
    }
    for &level in &levels {
        for (key, property) in level.get("properties").and_then(Value::as_object).into_iter().flatten() {
            if let Some(child) = map.get_mut(key) {
                remove_absent_nulls(property, child);
            }
        }
    }
}

/// Whether a value has the JSON type a schema names. A name the checker does not know accepts any value.
fn type_matches(kind: &str, value: &Value) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.is_u64() || value.is_i64(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => true,
    }
}

/// The only pattern the table uses: a `#RRGGBB` colour. Other patterns are accepted unchecked.
fn matches_hex_colour(pattern: &str, text: &str) -> bool {
    if pattern != "^#[0-9A-Fa-f]{6}$" {
        return true;
    }
    text.len() == 7 && text.starts_with('#') && text[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// The keyboard shortcut for a command as egui sees it, when the table names one. Parsing covers
/// the names the table uses: Ctrl/Shift/Alt, letters, digits, and the keys listed below.
pub fn keyboard_shortcut(spec: &CommandSpec) -> Option<KeyboardShortcut> {
    if spec.shortcut.is_empty() {
        return None;
    }
    parse_shortcut(spec.shortcut)
}

pub(crate) fn parse_shortcut(binding: &str) -> Option<KeyboardShortcut> {
    let mut modifiers = Modifiers::NONE;
    let mut key = None;
    for part in binding.split('+') {
        match part {
            "Ctrl" => modifiers = modifiers | Modifiers::COMMAND,
            "Shift" => modifiers = modifiers | Modifiers::SHIFT,
            "Alt" => modifiers = modifiers | Modifiers::ALT,
            other => key = key_named(other),
        }
    }
    key.map(|key| KeyboardShortcut::new(modifiers, key))
}

/// egui's consume_shortcut also consumes keys with extra Shift or Alt.
pub(crate) fn consume_exact(input: &mut eframe::egui::InputState, shortcut: &KeyboardShortcut) -> bool {
    let before = input.events.len();
    input.events.retain(|event| !matches!(event,
        eframe::egui::Event::Key { key, modifiers, pressed: true, .. }
            if *key == shortcut.logical_key && modifiers.matches_exact(shortcut.modifiers)
    ));
    input.events.len() != before
}

fn key_named(name: &str) -> Option<Key> {
    Some(match name {
        "Delete" | "Del" => Key::Delete,
        "Enter" => Key::Enter,
        "Esc" => Key::Escape,
        "Tab" => Key::Tab,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        "\\" => Key::Backslash,
        "]" => Key::CloseBracket,
        "[" => Key::OpenBracket,
        "=" => Key::Equals,
        "-" => Key::Minus,
        "0" => Key::Num0,
        "1" => Key::Num1,
        "2" => Key::Num2,
        "8" => Key::Num8,
        "A" => Key::A,
        "B" => Key::B,
        "C" => Key::C,
        "D" => Key::D,
        "E" => Key::E,
        "F" => Key::F,
        "G" => Key::G,
        "H" => Key::H,
        "I" => Key::I,
        "J" => Key::J,
        "K" => Key::K,
        "L" => Key::L,
        "M" => Key::M,
        "N" => Key::N,
        "O" => Key::O,
        "P" => Key::P,
        "R" => Key::R,
        "S" => Key::S,
        "T" => Key::T,
        "V" => Key::V,
        "W" => Key::W,
        "Y" => Key::Y,
        "Z" => Key::Z,
        _ => return None,
    })
}

/// True for commands whose shortcut is a bare letter or symbol. Those must not fire while a text
/// field has the keyboard (typing `T` in a label must not select the text tool).
pub fn is_bare_key(spec: &CommandSpec) -> bool {
    let key = spec.shortcut.strip_prefix("Shift+").unwrap_or(spec.shortcut);
    let is_function_key = key.len() > 1 && key.starts_with('F') && key[1..].chars().all(|c| c.is_ascii_digit());
    !key.is_empty() && !key.contains('+') && !is_function_key
}

/// The core calls a command's arm sends, as the arm states them: `method`, or `method:operation` for a change set.
/// The UI channel uses this declaration to expose only commands whose document change can be tracked to one reply.
/// `None` where the arm is not stated here; the registry snapshot records `null` for that command.
pub(crate) fn core_calls(id: &str) -> Option<&'static [&'static str]> {
    Some(match id {
        // Views and home state: no core call.
        "nav.home" | "nav.new" | "nav.toggle_ribbon" | "nav.ribbon_tab" | "nav.toggle_left" | "nav.toggle_right" | "nav.toggle_panels" | "nav.ai" | "nav.tab" | "view.left_tab" | "view.right_tab" | "nav.page"
        | "nav.focus_request" | "view.zoom_in" | "view.zoom_out" | "view.zoom_100" | "view.zoom_fit" | "view.zoom_selection"
        | "view.zoom_set" | "view.zoom_page" | "ai.toggle_intent" | "home.view" | "home.starred_only" | "home.mode" | "home.attach" | "add.chart"
        | "add.csv" | "add.evidence" | "home.star" | "home.design_system" | "home.tile" | "home.tab" | "home.preset" | "home.runner"
        | "layer.find" | "edit.copy" | "edit.copy_properties" | "workbook.copy" | "workbook.cut" | "doc.copy"
        | "home.search" | "view.toggle_guides" | "view.formatting_marks" | "view.ruler" | "view.navigation_pane" | "view.toggle_snap" | "view.live_view" | "edit.find" | "edit.replace" => &[] as &[&str],
        "layer.find.next" | "layer.find.previous" => &["selection.set"][..],
        "nav.open_project" => &["view.transform.set"][..],
        "nav.open_file" => &["artifact.open", "view.transform.set"][..],
        "workbook.paste" | "workbook.paste_values" | "workbook.paste_formats" => &["changes.apply:edit_office_object"][..],
        "workbook.add_sheet" => &["changes.apply:insert_page"][..],
        "workbook.rename_sheet" => &["changes.apply:rename_page"][..],
        "workbook.delete_sheet" => &["changes.apply:remove_page"][..],
        "workbook.hide_sheet" | "workbook.unhide_sheet" => &["changes.apply:edit_office_object"][..],
        "workbook.sum" | "workbook.average" | "workbook.count" | "workbook.max" | "workbook.min" => &["changes.apply:set_text", "changes.apply:edit_office_object"][..],
        "workbook.clear_contents" | "workbook.clear_all" | "workbook.clear_formats" | "workbook.sort_ascending" | "workbook.sort_descending" => &["changes.apply:edit_office_object"][..],
        "workbook.border_all" | "workbook.border_outside" | "workbook.border_none" | "workbook.border_bottom" | "workbook.border_top" | "workbook.border_left" | "workbook.border_right" | "workbook.border_thick_outside" => &["changes.apply:edit_office_object"][..],
        "workbook.number_format" | "workbook.percent_style" | "workbook.comma_style" | "workbook.decimal_increase" | "workbook.decimal_decrease" => &["changes.apply:edit_office_object"][..],
        "workbook.font_family" | "workbook.font_size" | "workbook.font_grow" | "workbook.font_shrink"
        | "workbook.bold" | "workbook.italic" | "workbook.underline" | "workbook.strikethrough"
        | "workbook.fill_color" | "workbook.font_color" => &["changes.apply:set_style"][..],
        "workbook.align_top" | "workbook.align_middle" | "workbook.align_bottom" | "workbook.align_left" | "workbook.align_center" | "workbook.align_right" => &["changes.apply:set_style"][..],
        "workbook.wrap_text" | "workbook.merge_across" | "workbook.merge_cells" | "workbook.unmerge" => &["changes.apply:edit_office_object"][..],
        "workbook.merge_center" => &["changes.apply:edit_office_object", "changes.apply:set_style"][..],
        "workbook.insert_rows" | "workbook.insert_columns" | "workbook.delete_rows" | "workbook.delete_columns"
        | "workbook.row_height" | "workbook.column_width" | "workbook.hide_rows" | "workbook.unhide_rows" | "workbook.hide_columns" | "workbook.unhide_columns" => &["changes.apply:edit_office_object"][..],
        "workbook.underline_double" | "workbook.indent_increase" | "workbook.indent_decrease" | "workbook.insert_cells_right" | "workbook.insert_cells_down" | "workbook.delete_cells_left" | "workbook.delete_cells_up" => &["changes.apply:edit_office_object"][..],
        "workbook.freeze_panes" | "workbook.freeze_top_row" | "workbook.freeze_first_column" | "workbook.unfreeze" | "workbook.filter_toggle" | "workbook.filter_apply" | "workbook.filter_clear" | "workbook.filter_reapply" | "workbook.filter_sort" | "workbook.calc_mode_automatic" | "workbook.calc_mode_auto_except_tables" | "workbook.calc_mode_manual" | "workbook.calc_now" | "workbook.calc_sheet" => &["changes.apply:edit_office_object"][..],
        "workbook.page_margins" | "workbook.page_orientation" | "workbook.page_size" | "workbook.page_print_area" | "workbook.page_print_area_clear"
        | "workbook.page_print_titles" | "workbook.page_print_titles_clear" | "workbook.page_break_insert" | "workbook.page_break_remove" | "workbook.page_break_reset"
        | "workbook.page_scale" | "workbook.page_fit" | "workbook.page_print_gridlines" | "workbook.page_print_headings" => &["changes.apply:edit_office_object"][..],
        "workbook.page_preview" => &["render.get"][..],
        "workbook.format_painter" | "doc.format_painter" | "workbook.find" | "workbook.replace" | "workbook.goto" | "workbook.view_formula_bar" | "workbook.cell_style_dialog" => &[] as &[&str],
        "workbook.cell_style_apply" | "workbook.cell_style_new" | "workbook.cell_style_modify" | "workbook.cell_style_delete" | "workbook.table_style"
        | "workbook.table_totals" | "workbook.table_total_function" | "workbook.table_banded_rows" | "workbook.table_banded_columns"
        | "workbook.table_first_column" | "workbook.table_last_column" | "workbook.view_gridlines" | "workbook.view_headings"
        | "workbook.zoom_100" | "workbook.zoom_selection" | "workbook.split"
        | "workbook.cell_style_duplicate" | "workbook.table_header" | "workbook.table_filter" | "workbook.table_resize" | "workbook.table_to_range" | "workbook.table_rename" => &["changes.apply:edit_office_object"][..],
        "workbook.dedupe_run" | "workbook.sort_run" | "workbook.subtotal_run" | "workbook.text_to_columns_run" | "workbook.outline_group" | "workbook.outline_levels" | "workbook.protect_sheet_run" | "workbook.unprotect_sheet_run" | "workbook.protect_workbook_run" | "workbook.unprotect_workbook_run" => &["changes.apply:edit_office_object"][..],
        "workbook.data_dialog_open" => &[] as &[&str],
        "workbook.page_break_preview" => &[] as &[&str],
        "workbook.cf_add" | "workbook.cf_edit" | "workbook.cf_delete" | "workbook.cf_move" | "workbook.cf_clear" | "workbook.dv_set" | "workbook.dv_clear" => &["changes.apply:edit_office_object"][..],
        "workbook.cf_manage" | "workbook.cf_new" | "workbook.dv_open" | "workbook.dv_circles" => &[] as &[&str],
        "workbook.name_add" | "workbook.name_edit" | "workbook.name_delete" | "workbook.name_create" => &["changes.apply:edit_office_object"][..],
        "workbook.name_manage" | "workbook.name_new" | "workbook.name_from_selection" => &[] as &[&str],
        "workbook.evaluate_formula_dialog" => &["artifact.inspect"][..],
        "workbook.name_use" => &[] as &[&str],
        "workbook.function_insert_dialog" | "workbook.function_insert" | "workbook.error_check_options" | "workbook.audit_precedents" | "workbook.audit_dependents" | "workbook.audit_remove_precedents" | "workbook.audit_remove_dependents" | "workbook.audit_remove_all" => &[] as &[&str],
        "workbook.pivot_create" | "workbook.pivot_refresh" | "workbook.pivot_refresh_all" | "workbook.pivot_set_spec" | "workbook.pivot_set_source" | "workbook.pivot_delete" => {
            &["changes.apply:edit_office_object"][..]
        }
        "workbook.pivot_new" | "workbook.pivot_fields" => &[] as &[&str],
        "select.node" | "select.many" | "select.clear" | "select.next" | "select.previous" | "edit.select_all" => &["selection.set"][..],
        "edit.undo" => &["history.undo", "selection.set"][..],
        "edit.redo" => &["history.redo", "selection.set"][..],
        "edit.delete" => &["selection.set", "changes.apply:remove_node"][..],
        "edit.duplicate" | "edit.paste" => &["changes.apply:add_node", "changes.apply:update_figure_link", "selection.set"][..],
        "edit.paste_properties" => &["changes.apply:set_style", "selection.set"][..],
        "edit.group" | "edit.stack" => {
            &["changes.apply:add_node", "changes.apply:move_node", "changes.apply:set_geometry", "selection.set"][..]
        }
        "edit.ungroup" => &["selection.set", "changes.apply:move_node", "changes.apply:set_geometry", "changes.apply:remove_node"][..],
        "edit.order_forward" | "edit.order_backward" | "edit.order_front" | "edit.order_back" | "layer.move" => {
            &["changes.apply:set_z_order", "selection.set"][..]
        }
        "edit.lock" | "edit.unlock" => &["changes.apply:set_node_appearance", "selection.set"][..],
        "props.rotate_right" | "props.rotate_left" | "props.flip_horizontal" | "props.flip_vertical" => {
            &["changes.apply:set_node_transform", "selection.set"][..]
        }
        "edit.hide" | "edit.show" | "edit.rename" => &["changes.apply:set_node_info", "selection.set"][..],
        "edit.nudge" => &["changes.apply:set_geometry", "selection.set"][..],
        "add.text" | "add.rect" | "add.frame" | "add.oval" | "add.line" => &["changes.apply:add_node", "selection.set"][..],
        "add.image" => &["asset.import", "changes.apply:add_node"][..],
        "add.icon" => &["changes.apply:add_node", "selection.set"][..],
        "add.path" => &["changes.apply:add_node", "selection.set"][..],
        "add.shape" => &["changes.apply:add_node", "selection.set"][..],
        "add.figure_image" => &["asset.import", "changes.apply:add_panel", "changes.apply:arrange_panels"][..],
        "data.edit_cell" | "data.add_column" | "data.add_row" | "data.remove_row" | "data.remove_column" => &["figure.dataset.edit"][..],
        "add.table" => &["changes.apply:insert_flow_block", "selection.set"][..],
        "add.page_break" => &["changes.apply:insert_flow_block", "selection.set"][..],
        "canvas.table.add" => &["changes.apply:add_node", "selection.set"][..],
        "canvas.table.add_row" | "canvas.table.add_column" => &["changes.apply:add_node", "changes.apply:set_canvas_table_structure", "selection.set"][..],
        "canvas.table.remove_row" | "canvas.table.remove_column" => &["changes.apply:remove_node", "changes.apply:set_canvas_table_structure", "selection.set"][..],
        "canvas.table.set_header" => &["changes.apply:set_canvas_table_structure", "selection.set"][..],
        "canvas.table.set_column_widths" => &["changes.apply:set_canvas_table_column_widths", "selection.set"][..],
        "table.merge_cells" | "table.unmerge_cell" => &["changes.apply:set_canvas_table_structure", "selection.set"][..],
        "figure.style" => &["changes.apply:set_style"][..],
        "figure.toggle_sheet" => &[][..],
        // A dry run for the losses, then the HTML into a scratch file that the preview window shows.
        "view.play" => &["artifact.export"][..],
        "add.paragraph" => &["changes.apply:insert_flow_block"][..],
        // A page document takes the picture as a node, a text document as a flow block; the link follows in the same change.
        "add.figure_link" => &["figure.render_link", "changes.apply:add_node", "changes.apply:insert_flow_block", "changes.apply:update_figure_link", "selection.set"][..],
        "figure.update_link" => &["figure.render_link", "changes.apply:update_figure_link", "selection.set"][..],
        "figure.open_source" => &["view.transform.set"][..],
        "add.figure_panel" => &["changes.apply:add_panel", "changes.apply:arrange_panels"][..],
        "add.diagram_node" => &["changes.apply:add_diagram_node"][..],
        "figure.add_equation" => &["changes.apply:add_diagram_node"][..],
        "add.connector" => &["changes.apply:connect_diagram"][..],
        "figure.arrange_panels" => &["changes.apply:arrange_panels"][..],
        "figure.remove_panel" => &["selection.set", "changes.apply:remove_panel"][..],
        "figure.reorder_panels" => &["changes.apply:reorder_panels"][..],
        "figure.caption" => &["changes.apply:set_caption"][..],
        "figure.panel_label" => &["changes.apply:set_panel_label"][..],
        "figure.plot" => &["changes.apply:set_plot"][..],
        "figure.axis_label" => &["changes.apply:set_axis_label"][..],
        "figure.axis_ticks" => &["changes.apply:set_axis_ticks"][..],
        "figure.put_dataset" => &["changes.apply:put_dataset"][..],
        "figure.put_evidence" => &["changes.apply:put_evidence"][..],
        "figure.diagram_provenance" => &["changes.apply:set_diagram_provenance"][..],
        "figure.common_legend" => &["changes.apply:set_common_legend"][..],
        "figure.output_profile" => &["changes.apply:set_style", "changes.apply:set_common_legend"][..],
        "figure.visual_review" => &["changes.apply:set_figure_visual_review"][..],
        "figure.image_transform" => &["changes.apply:set_figure_image_transform"][..],
        "figure.image_calibration" => &["changes.apply:set_figure_image_calibration"][..],
        "page.remove" => &["selection.set", "changes.apply:remove_page"][..],
        "page.reorder" => &["changes.apply:reorder_pages"][..],
        "page.notes" => &["changes.apply:set_page_notes"][..],
        "slide.set_layout" => &["changes.apply:set_page_layout"][..],
        "slides.theme" => &["changes.apply:set_theme"][..],
        "design_theme.apply" => &["design_themes.apply"][..],
        // A change made while something is selected is followed by the window's selection refresh (see props.variant_style).
        "canvas.guides.set" | "canvas.guides.clear" => &["changes.apply:set_canvas_page_guides", "selection.set"][..],
        "page.component" => &["changes.apply:set_page_role"][..],
        "component.instantiate" => &["changes.apply:instantiate_component"][..],
        "component.detach" => &["changes.apply:detach_instance"][..],
        // Repeat and conditional groups: each command's change set, in the order its operations are first sent.
        "repeat.create" => {
            &["changes.apply:insert_page", "changes.apply:set_page_role", "changes.apply:move_node", "changes.apply:add_node", "changes.apply:set_group_repeat"][..]
        }
        "repeat.bind" | "repeat.clear" => &["changes.apply:set_group_repeat"][..],
        "repeat.condition_set" | "repeat.condition_clear" => &["changes.apply:set_group_condition"][..],
        // A change made while something is selected is followed by the window's selection refresh (measured by
        // command_calls_tests).
        "props.variant_style" => &["changes.apply:set_variant_style", "selection.set"][..],
        "props.letter_spacing" | "props.vertical_align" | "props.line_height" | "props.stroke_style" | "props.gradient"
        | "props.gradient_remove" => &["changes.apply:set_style", "selection.set"][..],
        "props.grid" | "props.grid_span" | "props.padding_sides" | "props.align_self" => &["changes.apply:set_layout", "selection.set"][..],
        "fix.grow_to_min" | "fix.grow_box" | "fix.grow_parent" | "fix.move_into_page" => &["changes.apply:set_geometry", "selection.set"][..],
        "fix.darken_text" | "fix.shrink_text" => &["changes.apply:set_style", "selection.set"][..],
        "layer.move_to" => &["changes.apply:move_node", "changes.apply:set_geometry", "selection.set"][..],
        "text.replace_all" | "text.replace" => &["changes.apply:replace_text", "selection.set"][..],
        "text.style_range" => &["changes.apply:set_text_style_range", "selection.set"][..],
        "text.list" => &["changes.apply:set_node_list", "selection.set"][..],
        "doc.paragraph_format" => &["changes.apply:set_paragraph_format", "selection.set"][..],
        "doc.page_setup" => &["changes.apply:set_page_setup", "selection.set"][..],
        "doc.named_style" => &["changes.apply:set_named_style", "selection.set"][..],
        "doc.table.delete_table" => &["changes.apply:remove_node"][..],
        "doc.table.insert_rows_above" | "doc.table.insert_rows_below" | "doc.table.insert_columns_left" | "doc.table.insert_columns_right"
        | "doc.table.merge_cells" | "doc.table.split_cell" | "doc.table.unmerge_cell" | "doc.table.row_height" => &["changes.apply:edit_office_object", "selection.set"][..],
        "doc.table.align_cells" => &["changes.apply:set_style", "selection.set"][..],
        "doc.table.cell_borders" | "doc.table.cell_shading" => &["changes.apply:set_borders_shading", "selection.set"][..],
        // The engine splits the paragraph at the character U+000E, as Word's column break does.
        "doc.column_break" => &["changes.apply:replace_text"][..],
        // The caret goes to the cell that takes the deleted place.
        "doc.table.delete_rows" | "doc.table.delete_columns" => &["changes.apply:edit_office_object", "selection.set"][..],
        "doc.picture_size" => &["changes.apply:set_geometry", "selection.set"][..],
        // The caret's paragraph is split and the new one starts a page: one change set.
        "doc.page_break" => &["changes.apply:split_paragraph", "changes.apply:set_paragraph_format", "selection.set"][..],
        "doc.table_columns" => &["changes.apply:set_table_dimensions", "selection.set"][..],
        // A start other than the next page is set on the section before the break, which the new section copies, and the old
        // section's setup is put back: one change set.
        "doc.section_break" => &["changes.apply:set_page_setup", "changes.apply:insert_section_break", "selection.set"][..],
        "doc.footnote" => &["changes.apply:insert_footnote", "selection.set"][..],
        "doc.endnote" => &["changes.apply:insert_endnote", "selection.set"][..],
        "doc.bookmark" => &["changes.apply:insert_bookmark", "selection.set"][..],
        "doc.cross_reference" => &["changes.apply:insert_cross_reference", "selection.set"][..],
        "doc.caption" => &["changes.apply:insert_caption", "selection.set"][..],
        "doc.text_box" => &["changes.apply:insert_text_box", "selection.set"][..],
        "doc.watermark" => &["changes.apply:set_watermark", "selection.set"][..],
        "doc.shape" => &["changes.apply:insert_shape", "selection.set"][..],
        "doc.endnote_position" => &["changes.apply:set_endnote_position", "selection.set"][..],
        "doc.page_borders" => &["changes.apply:set_page_borders", "selection.set"][..],
        "doc.page_color" => &["changes.apply:set_page_color", "selection.set"][..],
        "doc.update_fields" => &["changes.apply:update_fields", "selection.set"][..],
        "doc.header_footer" => &["changes.apply:set_story_text", "selection.set"][..],
        "doc.theme_fonts" => &["changes.apply:set_named_style", "selection.set"][..],
        "doc.paragraph_style" => &["changes.apply:set_paragraph_style", "selection.set"][..],
        "doc.track_changes" => &["changes.apply:set_track_changes", "selection.set"][..],
        "doc.comment" => &["changes.apply:insert_comment", "selection.set"][..],
        "doc.comment_delete" => &["changes.apply:remove_comment", "selection.set"][..],
        "doc.comment_reply" => &["changes.apply:reply_comment", "selection.set"][..],
        "doc.comment_done" => &["changes.apply:set_comment_done", "selection.set"][..],
        "doc.toc" => &["changes.apply:insert_table_of_contents", "selection.set"][..],
        "doc.revisions" => &["changes.apply:resolve_all_revisions", "selection.set"][..],
        "doc.revision" => &["changes.apply:resolve_revision", "selection.set"][..],
        "doc.revision_previous" | "doc.revision_next" => &["selection.set"][..],
        "doc.borders" | "doc.shading" => &["changes.apply:set_borders_shading", "selection.set"][..],
        "doc.hyperlink" => &["changes.apply:insert_hyperlink", "selection.set"][..],
        "doc.list_template" => &["changes.apply:apply_list_template", "selection.set"][..],
        "doc.list_indent" => &["changes.apply:list_indent", "selection.set"][..],
        "doc.change_case" => &["changes.apply:replace_text", "selection.set"][..],
        // Cut removes the text at once (Word's Cut); paste writes the text, then the copied characters' formatting when it
        // comes from the same document.
        "doc.cut" => &["changes.apply:replace_text", "selection.set"][..],
        "doc.paste" => &["changes.apply:replace_text", "changes.apply:set_text_style_range", "selection.set"][..],
        "web.replace_source" => &["changes.apply:replace_web_source"][..],
        "web.mapped_edit" => &["changes.apply:mapped_web_edit"][..],
        "web.open_file" => &["selection.set"][..],
        "web.edit_mode" | "web.refresh" => &[] as &[&str],
        "add.page" | "add.slide" => &["changes.apply:insert_page", "selection.set"][..],
        "props.position" | "props.size" | "props.align" | "props.distribute" => &["changes.apply:set_geometry", "selection.set"][..],
        "props.image_fit" => &["changes.apply:set_node_appearance", "selection.set"][..],
        "props.image_alt" => &["changes.apply:set_node_info", "selection.set"][..],
        "props.path" => &["changes.apply:set_node_path", "selection.set"][..],
        "props.size_mode" | "props.layout_direction" | "props.layout_justify" | "props.layout_align" | "props.layout_gap" | "props.layout_padding"
        | "props.layout_mode" => &["changes.apply:set_layout", "selection.set"][..],
        "props.opacity" | "props.corner_radius" | "props.stroke_width" | "props.text_style" | "props.text_align" | "props.fill" | "props.stroke" => {
            &["changes.apply:set_style", "selection.set"][..]
        }
        "props.fill_remove" | "props.stroke_remove" => &["changes.apply:set_style", "selection.set"][..],
        "props.shadow" => &["changes.apply:set_style"][..],
        "props.shadow_remove" => &["changes.apply:set_style", "selection.set"][..],
        "props.page_size" => &["changes.apply:set_page_size"][..],
        "props.rename_page" => &["changes.apply:rename_page", "selection.set"][..],
        "canvas.open_url" => &["changes.apply:set_interactions", "selection.set"][..],
        "canvas.interaction.set" | "canvas.interaction.remove" => &["changes.apply:set_interactions", "selection.set"][..],
        "canvas.token.put" => &["changes.apply:put_token"][..],
        "canvas.token.remove" => &["changes.apply:remove_token"][..],
        "canvas.token.mode" => &["changes.apply:set_token_mode"][..],
        "canvas.token.bind" => &["changes.apply:bind_token", "selection.set"][..],
        "canvas.token.unbind" => &["changes.apply:unbind_token", "selection.set"][..],
        "canvas.design_system.list" => &["design_system.list"][..],
        "canvas.design_system.publish" => &["design_system.publish"][..],
        "canvas.design_system.set" => &["design_system.set"][..],
        "text.set" => &["changes.apply:set_text"][..],
        "figure.plot_display" => &["changes.apply:set_plot_display"][..],
        "canvas.image.replace" => &["changes.apply:replace_image_asset"][..],
        "canvas.image.crop" => &["changes.apply:set_canvas_image_crop"][..],
        "canvas.board_memos.set" => &["changes.apply:set_canvas_board_memos"][..],
        "canvas.page_sections.set" => &["changes.apply:set_canvas_page_sections"][..],
        // Dialogs, saving and exporting, jobs and the web preview: declared from the arms (not run by the test).
        "file.save" | "file.save_as" => &["artifact.save"][..],
        "file.export" | "file.dismiss_loss" | "file.export_selection" => &["artifact.export"][..],
        // With evidence files in a Figure's list, each file is imported before the job starts (figure_ai_attach.rs).
        "ai.request" | "ai.retry" => &["asset.import", "job.start"][..],
        "ai.cancel" => &["job.cancel"][..],
        "ai.undo_change" => &["history.undo_change"][..],
        "home.create" => &["artifact.create", "asset.import", "job.start", "view.transform.set"][..],
        "home.use_template" => &["artifact.create", "view.transform.set"][..],
        _ => return None,
    })
}

/// Commands whose several `changes.apply:` entries in `core_calls` are the operation kinds of one change set, sent in one
/// `changes.apply` call. Any other command's entries are one call each (`repeat_groups_tests` counts the calls).
/// A table row or column edit is the cells' nodes and the table's structure in one change set (`apply_canvas_table_structure`).
const ONE_CHANGE_SET: &[&str] =
    &["repeat.create", "canvas.table.add_row", "canvas.table.remove_row", "canvas.table.add_column", "canvas.table.remove_column",
        // The panel styles and, with a common legend, its recolouring: one change set (figure_profile.rs).
        "figure.output_profile", "workbook.merge_center", "doc.section_break", "doc.page_break",
        // AutoSum-family results: the formula and the copied number format go in one change set (workbook.rs).
        "workbook.sum", "workbook.average", "workbook.count", "workbook.max", "workbook.min"];

/// Whether the command changes the document with one `changes.apply` call and sends nothing else but `selection.set`, as
/// `core_calls` and `ONE_CHANGE_SET` declare it. The UI channel follows such a change to its one reply.
pub(crate) fn one_tracked_change(id: &str) -> bool {
    let Some(calls) = core_calls(id) else { return false };
    if calls == &["design_themes.apply"] { return true; }
    let changes = calls.iter().filter(|call| call.starts_with("changes.apply:")).count();
    calls.iter().all(|call| call.starts_with("changes.apply:") || *call == "selection.set")
        && (changes == 1 || (changes > 1 && ONE_CHANGE_SET.contains(&id)))
}

#[cfg(test)]
/// The registry as the checked-in snapshot records it (`crates/desktop/commands.json`), in registry order.
pub fn registry_json() -> Value {
    let commands: Vec<Value> = COMMANDS
        .iter()
        .map(|spec| {
            let ui = match ui_permission(spec) {
                UiPermission::Read => "read",
                UiPermission::Change => "change",
                UiPermission::AgentStart => "agent_start",
                UiPermission::FileWrite => "file_write",
            };
            serde_json::json!({
                "id": spec.id,
                "label": spec.label,
                "permission": format!("{:?}", spec.permission),
                "ui_permission": ui,
                "intents": ui_intents(spec),
                "shortcut": spec.shortcut,
                "wired": available(spec.id),
                "args": serde_json::from_str::<Value>(spec.args).expect("the argument schema is JSON"),
                "core_calls": core_calls(spec.id),
                "scope": format!("{:?}", spec.scope),
                "awaits_reply": spec.awaits_reply,
            })
        })
        .collect();
    serde_json::json!({ "commands": commands })
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    /// The checked-in snapshot of the registry, which the GUI <-> MCP parity test reads. It is rewritten only when
    /// `DESIGNLLM_COMMANDS_WRITE=1` is set; otherwise a difference from the code fails this test.
    #[test]
    fn the_registry_matches_the_checked_in_snapshot() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/commands.json");
        let mut generated = serde_json::to_string_pretty(&registry_json()).expect("the registry serialises");
        generated.push('\n');
        if std::env::var_os("DESIGNLLM_COMMANDS_WRITE").is_some() {
            std::fs::write(path, &generated).expect("the snapshot is written");
            return;
        }
        let checked_in = std::fs::read_to_string(path)
            .expect("commands.json is checked in; regenerate it with DESIGNLLM_COMMANDS_WRITE=1")
            // A Windows checkout with core.autocrlf has CRLF line endings; the registry is compared line by line.
            .replace("\r\n", "\n");
        assert!(
            checked_in == generated,
            "commands.json differs from the registry; regenerate with DESIGNLLM_COMMANDS_WRITE=1 and review the diff"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::figure_rules::{DIAGRAM_ORIGINS, IMAGE_ROTATION_LIMIT_MILLIDEG};
    use serde_json::json;
    use std::collections::{BTreeSet, HashSet};

    #[test]
    fn the_dock_tab_commands_take_the_tabs_of_their_own_side() {
        let left = find("view.left_tab").expect("view.left_tab is registered");
        assert!(validate(left, &serde_json::json!({"tab":"ai"})).is_ok());
        assert!(validate(left, &serde_json::json!({"tab":"activity"})).is_err());
        let right = find("view.right_tab").expect("view.right_tab is registered");
        assert!(validate(right, &serde_json::json!({"tab":"activity"})).is_ok());
        assert!(validate(right, &serde_json::json!({"tab":"ai"})).is_err());
        assert_eq!(ui_permission(right), UiPermission::Read);
        assert!(available("view.left_tab") && available("view.right_tab"));
    }

    /// X5-C: the conditional-format and data-validation commands are registered once, with their Korean label, permission
    /// class, a JSON argument schema, the core call that changes the workbook, and the intents of their edits.
    #[test]
    fn the_x5c_commands_are_registered_with_permissions_arguments_and_core_calls() {
        // The last column is the intent of an edit (None for the commands that only open a dialog or show a view).
        let x5c = [
            ("workbook.cf_manage", Permission::Read, "규칙 관리…", None),
            ("workbook.cf_new", Permission::Read, "새 규칙…", None),
            ("workbook.cf_add", Permission::Design, "조건부 서식 추가", Some(Intent::Design)),
            ("workbook.cf_edit", Permission::Design, "조건부 서식 편집", Some(Intent::Design)),
            ("workbook.cf_delete", Permission::Design, "조건부 서식 삭제", Some(Intent::Design)),
            ("workbook.cf_move", Permission::Design, "조건부 서식 순서 변경", Some(Intent::Design)),
            ("workbook.cf_clear", Permission::Design, "조건부 서식 지우기", Some(Intent::Design)),
            ("workbook.dv_open", Permission::Read, "데이터 유효성 검사…", None),
            ("workbook.dv_set", Permission::Data, "데이터 유효성 설정", Some(Intent::Data)),
            ("workbook.dv_clear", Permission::Data, "데이터 유효성 지우기", Some(Intent::Data)),
            ("workbook.dv_circles", Permission::Read, "잘못된 데이터 표시", None),
            ("workbook.data_dialog_open", Permission::Read, "데이터 도구 대화 상자 열기", None),
            ("workbook.dedupe_run", Permission::Data, "중복 값 제거 실행", Some(Intent::Data)),
            ("workbook.sort_run", Permission::Data, "정렬 실행", Some(Intent::Data)),
            ("workbook.subtotal_run", Permission::Data, "부분합 실행", Some(Intent::Data)),
            ("workbook.text_to_columns_run", Permission::Data, "텍스트 나누기 실행", Some(Intent::Data)),
            ("workbook.outline_group", Permission::Data, "윤곽 그룹 설정", Some(Intent::Data)),
            ("workbook.outline_levels", Permission::Data, "윤곽 레벨 표시", Some(Intent::Data)),
            ("workbook.protect_sheet_run", Permission::Data, "시트 보호 실행", Some(Intent::Data)),
            ("workbook.unprotect_sheet_run", Permission::Data, "시트 보호 해제 실행", Some(Intent::Data)),
            ("workbook.protect_workbook_run", Permission::Data, "통합 문서 보호 실행", Some(Intent::Data)),
            ("workbook.unprotect_workbook_run", Permission::Data, "통합 문서 보호 해제 실행", Some(Intent::Data)),
        ];
        for (id, permission, label, intent) in x5c {
            assert_eq!(COMMANDS.iter().filter(|spec| spec.id == id).count(), 1, "{id} is registered once");
            let spec = find(id).expect("the X5-C command is registered");
            assert_eq!((spec.permission, spec.label), (permission, label), "{id}");
            let args: Value = serde_json::from_str(spec.args).expect("the argument schema is JSON");
            assert_eq!(args["type"], "object", "{id} takes an object");
            let calls = core_calls(id).expect("the X5-C command has a core-call entry");
            match intent {
                Some(intent) => {
                    assert_eq!(calls, &["changes.apply:edit_office_object"], "{id} edits the workbook through the change set");
                    assert!(ui_intents_for(spec, ArtifactKind::Xlsx).contains(&intent), "{id} names its edit intent");
                }
                None => assert!(calls.is_empty(), "{id} changes nothing"),
            }
        }
        let add = find("workbook.cf_add").expect("registered");
        assert!(validate(add, &json!({"rule": {"kind": {"type": "cell_is"}}})).is_ok());
        assert!(validate(add, &json!({})).is_err(), "a rule is required");
        let mv = find("workbook.cf_move").expect("registered");
        assert!(validate(mv, &json!({"priority": 2, "to": 1})).is_ok());
        assert!(validate(mv, &json!({"priority": 2})).is_err(), "the target position is required");
        let dv = find("workbook.dv_set").expect("registered");
        assert!(validate(dv, &json!({"range": "B2:B11", "rule": {"kind": {"type": "whole"}}})).is_ok());
        assert!(validate(dv, &json!({})).is_err(), "a validation is required");
    }

    #[test]
    fn every_command_id_is_unique_and_dotted() {
        let mut seen = HashSet::new();
        for spec in COMMANDS {
            assert!(seen.insert(spec.id), "duplicate id {}", spec.id);
            assert!(spec.id.contains('.'), "{} is not namespaced", spec.id);
            assert!(spec.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_'), "{}", spec.id);
        }
    }

    #[test]
    fn add_path_takes_path_data_and_a_view_box_as_text() {
        let spec = find("add.path").expect("the path command is registered");
        assert!(validate(spec, &json!({ "d": "M 0 0 L 24 24", "view_box": "0 0 24 24" })).is_ok());
        assert!(validate(spec, &json!({ "d": "M 0 0 L 24 24" })).unwrap_err().contains("missing `view_box`"));
        assert!(validate(spec, &json!({ "d": null, "view_box": "0 0 24 24" })).is_err(), "null path data is refused");
        assert!(validate(spec, &json!({ "d": "M 0 0", "view_box": 24 })).is_err(), "a view box must be text");
        assert_eq!(ui_permission(spec), UiPermission::Change);
    }

    #[test]
    fn design_system_set_schema_accepts_a_source_or_null_detach() {
        let spec = find("canvas.design_system.set").expect("the shared source command is registered");
        assert!(validate(spec, &json!({ "design_system": "publisher-id", "expected_system_revision": 4 })).is_ok());
        assert!(validate(spec, &json!({ "design_system": null })).is_ok());
        assert!(validate(spec, &json!({ "design_system": "" })).is_err());
        assert!(validate(spec, &json!({ "design_system": 3 })).is_err());
        assert!(validate(spec, &json!({})).is_err());
        assert!(validate(spec, &json!({ "design_system": "publisher-id", "direct_formatting": "keep" })).is_ok());
        assert!(validate(spec, &json!({ "design_system": "publisher-id", "direct_formatting": "clear" })).is_ok());
        assert!(validate(spec, &json!({ "design_system": "publisher-id", "direct_formatting": "drop" })).is_err());
    }

    #[test]
    fn every_argument_schema_is_a_json_object_schema() {
        for spec in COMMANDS {
            let schema: Value = serde_json::from_str(spec.args).unwrap_or_else(|error| panic!("{}: {error}", spec.id));
            assert_eq!(schema.get("type").and_then(Value::as_str), Some("object"), "{}", spec.id);
        }
    }

    #[test]
    fn every_shortcut_parses_and_no_two_commands_share_one() {
        let mut seen = BTreeSet::new();
        for spec in COMMANDS.iter().filter(|spec| !spec.shortcut.is_empty()) {
            assert!(keyboard_shortcut(spec).is_some(), "{} has an unreadable shortcut {}", spec.id, spec.shortcut);
            let shortcut = keyboard_shortcut(spec).unwrap();
            let duplicate = !seen.insert((shortcut.modifiers.command, shortcut.modifiers.shift, shortcut.modifiers.alt, shortcut.logical_key));
            assert!(!duplicate, "{} repeats the shortcut {}", spec.id, spec.shortcut);
        }
    }

    #[test]
    fn the_registry_has_every_permission_class_and_enough_commands() {
        assert!(COMMANDS.len() >= 100, "found {}", COMMANDS.len());
        for permission in [Permission::Read, Permission::Design, Permission::Content, Permission::FileWrite] {
            assert!(COMMANDS.iter().any(|spec| spec.permission == permission), "no {permission:?} command");
        }
    }

    #[test]
    fn required_arguments_and_enums_are_checked_before_anything_runs() {
        let set = find("props.fill").unwrap();
        assert!(validate(set, &json!({"color": "#1E7F4F"})).is_ok());
        assert!(validate(set, &json!({})).unwrap_err().contains("missing `color`"));
        assert!(validate(set, &json!({"color": "green"})).is_err());
        let align = find("props.align").unwrap();
        assert!(validate(align, &json!({"edge": "diagonal"})).is_err());
        assert!(validate(find("view.zoom_set").unwrap(), &json!({"percent": 140})).is_err());
        assert!(validate(find("nav.page").unwrap(), &json!({"page_index": 1.5})).is_err());
        assert!(validate(find("nav.page").unwrap(), &json!({"page_index": 2})).is_ok());
    }

    #[test]
    fn the_channel_classes_follow_the_registry_classes() {
        assert_eq!(ui_permission(find("view.zoom_in").unwrap()), UiPermission::Read);
        assert_eq!(ui_permission(find("props.fill").unwrap()), UiPermission::Change);
        assert_eq!(ui_permission(find("file.save").unwrap()), UiPermission::FileWrite);
        assert_eq!(ui_permission(find("ai.request").unwrap()), UiPermission::AgentStart);
        assert!(ui_intents(find("edit.delete").unwrap()).contains(&Intent::Content));
        assert!(ui_intents(find("props.fill").unwrap()).contains(&Intent::Design));
        assert!(ui_intents(find("view.zoom_in").unwrap()).is_empty());
        assert!(ui_intents(find("ai.request").unwrap()).is_empty(), "starting a job changes nothing by itself");
        assert!(available("web.refresh"));
        assert!(available("edit.undo"));
        // The AI intent switch turns on any intent, so an agent run needs a change class and every intent.
        let toggle = find("ai.toggle_intent").unwrap();
        assert_eq!(ui_permission(toggle), UiPermission::Change);
        let all: BTreeSet<Intent> = [Intent::Design, Intent::Content, Intent::Data].into_iter().collect();
        assert_eq!(ui_intents(toggle), all);
    }

    #[test]
    fn every_unwired_command_is_a_registered_command() {
        for id in NOT_WIRED {
            assert!(find(id).is_some(), "{id} is not in the registry");
        }
    }

    #[test]
    fn figure_plot_scales_are_the_engine_names() {
        let plot = find("figure.plot").unwrap();
        assert!(validate(plot, &json!({ "x_scale": "log10", "y_scale": "linear" })).is_ok());
        assert!(validate(plot, &json!({ "x_scale": "log" })).is_err(), "the engine reads log10, not log");
    }

    #[test]
    fn figure_rule_schema_literals_match_the_contract_constants() {
        // The schema strings are literals, so the contract constants are compared with them here. The rotation bound
        // is exclusive (360 degrees and more is refused), so the schema stops one millidegree short of it.
        let transform: Value = serde_json::from_str(find("figure.image_transform").unwrap().args).unwrap();
        let rotation = &transform["properties"]["rotation_millidegrees"];
        assert_eq!(rotation["minimum"], json!(-(IMAGE_ROTATION_LIMIT_MILLIDEG - 1)));
        assert_eq!(rotation["maximum"], json!(IMAGE_ROTATION_LIMIT_MILLIDEG - 1));
        let provenance: Value = serde_json::from_str(find("figure.diagram_provenance").unwrap().args).unwrap();
        assert_eq!(provenance["properties"]["origin"]["enum"], json!(DIAGRAM_ORIGINS));
    }

    #[test]
    fn array_and_null_types_and_array_items_are_checked() {
        // Regression: a type list (`["array","null"]`) and the items of an array were not checked at all.
        let widths = find("canvas.table.set_column_widths").unwrap();
        assert!(validate(widths, &json!({ "table_id": "t", "column_widths": [1, 2] })).is_ok());
        assert!(validate(widths, &json!({ "table_id": "t", "column_widths": null })).is_ok());
        assert!(validate(widths, &json!({ "table_id": "t", "column_widths": "1,2" })).is_err(), "a string is not a list");
        assert!(validate(widths, &json!({ "table_id": "t", "column_widths": [0] })).is_err(), "an item below its minimum");
        assert!(validate(widths, &json!({ "table_id": "t", "column_widths": [1, "2"] })).is_err(), "an item of another type");
        assert!(validate(widths, &json!({ "table_id": "t", "column_widths": [1.5] })).is_err());
        assert!(validate(widths, &json!({ "table_id": null, "column_widths": [1] })).is_err(), "a plain string does not take null");
        assert!(validate(find("select.many").unwrap(), &json!({ "node_ids": ["a", 3] })).is_err());
        assert!(validate(find("select.many").unwrap(), &json!({ "node_ids": "a" })).is_err());
    }

    #[test]
    fn toggle_intent_takes_a_mode_or_an_intent_and_refuses_unknown_values() {
        let toggle = find("ai.toggle_intent").unwrap();
        assert!(validate(toggle, &json!({ "mode": "design_only" })).is_ok(), "a mode alone is enough");
        assert!(validate(toggle, &json!({ "mode": "both" })).is_ok());
        assert!(validate(toggle, &json!({ "intent": "data" })).is_ok());
        assert!(validate(toggle, &json!({ "intent": "design", "mode": "design_only" })).is_ok(), "the window sends both");
        assert!(validate(toggle, &json!({})).is_err(), "one of the two is required");
        assert!(validate(toggle, &json!({ "mode": "design" })).is_err(), "an unknown mode is refused");
        assert!(validate(toggle, &json!({ "intent": "image" })).is_err());
        // A null is absent: a null mode leaves no argument set, and a null intent leaves the mode alone.
        assert!(validate(toggle, &json!({ "mode": null })).is_err(), "a null mode is absent, so no argument set is given");
        assert!(validate(toggle, &json!({ "mode": null, "intent": "design" })).is_ok(), "the intent alone is given");
        assert!(validate(toggle, &json!({ "intent": null, "mode": "both" })).is_ok(), "the mode alone is given");
    }

    #[test]
    fn a_null_for_an_optional_property_is_absent_for_the_check_and_the_handler() {
        let export = find("file.export").unwrap();
        // The agent channel sends null for each optional field it leaves out.
        let sent: Value = serde_json::from_str(
            r#"{"format":"png","target_path":"out.png","overwrite":null,"expected_target_hash":null,"allowed_losses":null,"scale":null,"background":null,"scope":null}"#,
        )
        .unwrap();
        assert!(validate(export, &sent).is_ok());
        assert!(validate(export, &json!({ "format": "png", "target_path": "out.png", "scale": 4 })).is_err(), "a value that is not null is still checked");
        assert!(validate(find("props.position").unwrap(), &json!({ "x": null, "y": 2 })).is_ok());
        assert_eq!(without_absent_nulls(export, sent), json!({ "format": "png", "target_path": "out.png" }));
    }

    #[test]
    fn a_null_for_a_required_property_is_refused_unless_its_schema_lists_null() {
        let export = find("file.export").unwrap();
        assert!(validate(export, &json!({ "format": null, "target_path": "out.png" })).is_err());
        assert!(validate(export, &json!({ "format": "png", "target_path": null })).is_err());
        let kept = without_absent_nulls(export, json!({ "format": null, "target_path": "out.png" }));
        assert!(kept.get("format").is_some(), "a required null is not removed");
        assert!(validate(export, &kept).is_err());
        // The design system detach is a required null whose schema lists null.
        let set = find("canvas.design_system.set").unwrap();
        assert!(validate(set, &json!({ "design_system": null })).is_ok());
        assert_eq!(without_absent_nulls(set, json!({ "design_system": null })), json!({ "design_system": null }));
    }

    #[test]
    fn a_null_axis_limit_keeps_its_value_because_null_clears_the_limit() {
        // figure.plot reads a present null as "clear the limit"; an absent key would keep the old limit.
        let plot = find("figure.plot").unwrap();
        assert!(validate(plot, &json!({ "y_minimum": null, "y_maximum": null })).is_ok());
        assert_eq!(
            without_absent_nulls(plot, json!({ "panel_id": "p", "y_minimum": null, "y_scale": null })),
            json!({ "panel_id": "p", "y_minimum": null })
        );
        let widths = find("canvas.table.set_column_widths").unwrap();
        assert_eq!(
            without_absent_nulls(widths, json!({ "table_id": "t", "column_widths": null })),
            json!({ "table_id": "t", "column_widths": null }),
            "the reset to equal widths is a required null that the schema lists"
        );
    }

    #[test]
    fn a_figure_value_that_null_clears_is_required_and_its_null_reaches_the_handler() {
        // 49zf: the operations behind these commands refuse an omitted value, so the commands do too, and a null is sent on.
        let ticks = find("figure.axis_ticks").unwrap();
        assert!(validate(ticks, &json!({ "axis": "y" })).is_err(), "an omitted tick step is refused");
        assert!(validate(ticks, &json!({ "axis": "y", "tick_step": 0.5 })).is_ok());
        assert_eq!(without_absent_nulls(ticks, json!({ "axis": "y", "tick_step": null })), json!({ "axis": "y", "tick_step": null }));
        for (id, key) in [
            ("figure.diagram_provenance", "origin"),
            ("figure.common_legend", "legend"),
            ("figure.visual_review", "review"),
            ("figure.image_transform", "crop"),
            ("figure.image_calibration", "calibration"),
        ] {
            let schema: Value = serde_json::from_str(find(id).unwrap().args).unwrap();
            assert!(schema["required"].as_array().unwrap().contains(&json!(key)), "{id}: `{key}` is required");
            let mut sent = json!({ "element_id": "n", "evidence_ids": [], "rotation_millidegrees": 0 });
            sent[key] = Value::Null;
            assert_eq!(without_absent_nulls(find(id).unwrap(), sent.clone())[key], Value::Null, "{id}: the null `{key}` stays");
        }
    }

    #[test]
    fn stripping_reaches_declared_object_properties_and_leaves_undeclared_keys_alone() {
        const NESTED: CommandSpec = CommandSpec {
            id: "test.nested",
            label: "",
            permission: Permission::Content,
            shortcut: "",
            args: r#"{"type":"object","properties":{"outer":{"type":"object","properties":{"inner":{"type":"string"}}}}}"#,
            scope: CommandScope::Editor,
            awaits_reply: false,
        };
        assert_eq!(
            without_absent_nulls(&NESTED, json!({ "outer": { "inner": null, "extra": null }, "other": null })),
            json!({ "outer": { "extra": null }, "other": null })
        );
    }

    #[test]
    fn nulls_of_optional_fields_in_alternatives_and_array_items_are_absent_too() {
        // Regression: only the top-level properties were stripped, so the null `legend.placement` (declared inside a `oneOf`
        // alternative) reached `figure.r07`, which refuses it.
        let legend = find("figure.common_legend").unwrap();
        let sent = json!({ "legend": { "items": [{ "label": "a", "color": "#112233" }], "placement": null, "title": null } });
        assert!(validate(legend, &sent).is_ok());
        assert_eq!(without_absent_nulls(legend, sent), json!({ "legend": { "items": [{ "label": "a", "color": "#112233" }] } }));
        // The legend itself may be cleared by null, and a null for a required property stays for `validate` to refuse.
        let cleared = json!({ "legend": null });
        assert_eq!(without_absent_nulls(legend, cleared.clone()), cleared);
        let required = json!({ "legend": { "items": [{ "label": null, "color": "#112233" }] } });
        assert!(validate(legend, &required).is_err());
        assert_eq!(without_absent_nulls(legend, required.clone()), required);
    }

    #[test]
    fn letters_are_bare_keys_that_must_not_fire_in_a_text_field() {
        assert!(is_bare_key(find("add.text").unwrap()));
        assert!(!is_bare_key(find("edit.undo").unwrap()));
        assert!(!is_bare_key(find("view.play").unwrap()));
    }
}
