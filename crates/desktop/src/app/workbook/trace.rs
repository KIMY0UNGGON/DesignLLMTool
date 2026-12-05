//! Trace arrows of a worksheet (X5-D): 참조되는 셀 추적, 참조하는 셀 추적 and the arrow removals. Each click adds one level, as
//! Excel draws it: the precedents of the active cell, then the precedents of those, and so on (the dependents the same way).
//! The references come from the formula text. A reference to another worksheet is not drawn, since an arrow cannot cross sheets.
pub use designllm_workbook_ui::trace::*;


use super::*;
use designllm_contracts::{WORKBOOK_NAMES_KEY};

impl DesktopApp {
    /// The five trace commands. They change only the grid's arrows; each level is read from the workbook as it is now.
    pub(in crate::app) fn workbook_audit_command(&mut self, id: &str) -> Result<(), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let (artifact_id, revision) = (active.id.clone(), active.revision);
        let names = super::defined_names::name_refs(self.artifact.as_ref().and_then(|a| a.native.as_ref()).and_then(|n| n.preserved.get(WORKBOOK_NAMES_KEY)));
        let artifact = self.artifact.as_ref().filter(|a| a.id == artifact_id && a.revision == revision).ok_or("작업물을 아직 읽는 중입니다")?;
        let ArtifactBody::Workbook(sheets) = &artifact.body else {
            return Err("통합 문서가 아닙니다".into());
        };
        let grid = self.workbook_grids.get_mut(&artifact_id).ok_or("셀을 선택해 주세요")?;
        let origin = (grid.sheet, (grid.row, grid.col));
        match id {
            "workbook.audit_precedents" => grid.trace.trace_precedents(origin, sheets, &names),
            "workbook.audit_dependents" => grid.trace.trace_dependents(origin, sheets, &names),
            "workbook.audit_remove_precedents" => grid.trace.remove_precedents(),
            "workbook.audit_remove_dependents" => grid.trace.remove_dependents(),
            "workbook.audit_remove_all" => grid.trace.remove_all(),
            _ => return Err(format!("알 수 없는 연결선 명령입니다: {id}")),
        }
        Ok(())
    }
}
