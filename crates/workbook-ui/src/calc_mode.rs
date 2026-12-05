//! Calculation options and recalculation of a workbook (X5-D): 계산 옵션 (자동, 수동, 데이터 표만 제외), 지금 계산 (F9), 시트 계산 (Shift+F9).
//! The engine recalculates; the calculation mode itself is written to the file (`calcPr calcMode`).

pub use designllm_contracts::{OfficeEdit, WorkbookCalcMode};
