//! Desktop-side state of the workbook dialogs (data tools, data validation, conditional formats, defined names) that the grid
//! state (`designllm-workbook-ui` `GridState`) has no field for: the sheet each dialog was opened on, what an open dialog read
//! from the workbook (cached per revision, so it is not read again on every frame), and a Remove Duplicates run waiting for its
//! change to land. The window draws and runs its commands on one thread, so the state is thread-local and keyed by artifact.

use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// A dialog that acts on one sheet. Its OK applies to the sheet it was opened on, not to whichever sheet is active when OK is
/// pressed.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in crate::app::workbook) enum SheetDialog {
    DataTools,
    Validation,
    Conditional,
}

/// What the data-tool facts were read from: the artifact, its revision, the sheet, the scope and the header switch.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct FactsKey {
    pub artifact: String,
    pub revision: u64,
    pub sheet: usize,
    pub scope: (u32, u32, u32, u32),
    pub header: bool,
}

/// A Remove Duplicates run whose change has been sent: its message is built once the window holds a later revision.
#[derive(Clone, Debug)]
pub(super) struct PendingDedupe {
    pub artifact: String,
    pub revision: u64,
    pub sheet: usize,
    pub scope: (u32, u32, u32, u32),
    pub columns: Vec<u32>,
    pub header: bool,
    /// The rows that held a value before the run.
    pub before: usize,
}

/// The names the name manager lists, and the value it shows for each, of one revision of a workbook.
pub(in crate::app::workbook) type NameList = (Vec<designllm_workbook_ui::defined_names::NameRow>, Vec<String>);

/// One cached value and the key it was read for.
type Memo<K, V> = Option<(K, Rc<V>)>;

#[derive(Default)]
struct DialogState {
    opened_on: HashMap<(String, SheetDialog), usize>,
    facts: Memo<FactsKey, super::Facts>,
    names: Memo<(String, u64), NameList>,
    dedupe: Option<PendingDedupe>,
}

thread_local! {
    static STATE: RefCell<DialogState> = RefCell::default();
}

/// The value in `slot` when it was read for `key`, else `read()`, which then replaces it. `read` runs without the state borrowed.
fn memo<K: PartialEq, V>(slot: fn(&mut DialogState) -> &mut Memo<K, V>, key: K, read: impl FnOnce() -> V) -> Rc<V> {
    let cached = STATE.with(|state| slot(&mut state.borrow_mut()).as_ref().filter(|(cached, _)| *cached == key).map(|(_, value)| Rc::clone(value)));
    if let Some(value) = cached {
        return value;
    }
    let value = Rc::new(read());
    STATE.with(|state| *slot(&mut state.borrow_mut()) = Some((key, Rc::clone(&value))));
    value
}

impl SheetDialog {
    /// Records `sheet` (zero-based) as the sheet of the dialog that opens now on `artifact`.
    pub(in crate::app::workbook) fn opened(self, artifact: &str, sheet: usize) {
        STATE.with(|state| state.borrow_mut().opened_on.insert((artifact.to_owned(), self), sheet));
    }

    /// The sheet the open dialog was opened on, or `active` when none was recorded.
    pub(in crate::app::workbook) fn sheet(self, artifact: &str, active: usize) -> usize {
        STATE.with(|state| state.borrow().opened_on.get(&(artifact.to_owned(), self)).copied()).unwrap_or(active)
    }

    pub(in crate::app::workbook) fn closed(self, artifact: &str) {
        STATE.with(|state| state.borrow_mut().opened_on.remove(&(artifact.to_owned(), self)));
    }
}

/// The arguments of a dialog's run command with the sheet it was opened on (`sheet`, one-based, as the sheet commands take it).
pub(in crate::app::workbook) fn with_sheet(mut args: Value, sheet: usize) -> Value {
    if let Some(object) = args.as_object_mut() {
        object.insert("sheet".into(), json!(sheet + 1));
    }
    args
}

/// The zero-based sheet a command acts on: its one-based `sheet` argument, or the `active` sheet.
pub(in crate::app::workbook) fn sheet_arg(args: &Value, active: usize) -> usize {
    args.get("sheet")
        .and_then(Value::as_u64)
        .and_then(|sheet| sheet.checked_sub(1))
        .and_then(|sheet| usize::try_from(sheet).ok())
        .unwrap_or(active)
}

/// The data-tool facts for `key`: the cached ones when they were read for the same key, else `read()`.
pub(super) fn facts(key: FactsKey, read: impl FnOnce() -> super::Facts) -> Rc<super::Facts> {
    memo(|state| &mut state.facts, key, read)
}

/// The name list of revision `revision` of `artifact`: the cached one when it was read for the same revision, else `read()`.
pub(in crate::app::workbook) fn names(artifact: &str, revision: u64, read: impl FnOnce() -> NameList) -> Rc<NameList> {
    memo(|state| &mut state.names, (artifact.to_owned(), revision), read)
}

/// Drops what the closed dialogs read.
pub(in crate::app::workbook) fn forget_reads() {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.facts = None;
        state.names = None;
    });
}

pub(super) fn set_pending_dedupe(pending: Option<PendingDedupe>) {
    STATE.with(|state| state.borrow_mut().dedupe = pending);
}

/// The pending Remove Duplicates run of `artifact` once the window holds a revision after the one it was sent against.
pub(super) fn take_landed_dedupe(artifact: &str, revision: u64) -> Option<PendingDedupe> {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let landed = state.dedupe.as_ref().is_some_and(|pending| pending.artifact == artifact && revision > pending.revision);
        if landed { state.dedupe.take() } else { None }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_keeps_the_sheet_it_was_opened_on_until_it_closes() {
        let artifact = "dialog-state-test";
        assert_eq!(SheetDialog::DataTools.sheet(artifact, 3), 3, "no dialog open: the active sheet");
        SheetDialog::DataTools.opened(artifact, 0);
        assert_eq!(SheetDialog::DataTools.sheet(artifact, 1), 0, "the user switched to sheet 2: the dialog still acts on sheet 1");
        assert_eq!(SheetDialog::Validation.sheet(artifact, 1), 1, "each dialog has its own sheet");
        SheetDialog::DataTools.closed(artifact);
        assert_eq!(SheetDialog::DataTools.sheet(artifact, 1), 1);
    }

    #[test]
    fn the_sheet_argument_is_one_based_and_falls_back_to_the_active_sheet() {
        assert_eq!(sheet_arg(&with_sheet(json!({"range": "A1"}), 0), 4), 0);
        assert_eq!(sheet_arg(&json!({}), 4), 4);
        assert_eq!(sheet_arg(&json!({"sheet": 0}), 4), 4, "sheet 0 is not a sheet");
    }

    #[test]
    fn facts_are_read_once_per_key() {
        let key = FactsKey { artifact: "facts-test".into(), revision: 1, sheet: 0, scope: (1, 1, 5, 2), header: true };
        let mut reads = 0;
        for _ in 0..3 {
            facts(key.clone(), || {
                reads += 1;
                super::super::Facts::default()
            });
        }
        assert_eq!(reads, 1);
        facts(FactsKey { revision: 2, ..key }, || {
            reads += 1;
            super::super::Facts::default()
        });
        assert_eq!(reads, 2, "a new revision reads again");
    }

    #[test]
    fn a_dedupe_message_waits_for_a_later_revision_of_its_artifact() {
        let pending = PendingDedupe { artifact: "dedupe-test".into(), revision: 4, sheet: 0, scope: (1, 1, 5, 2), columns: vec![1], header: true, before: 4 };
        set_pending_dedupe(Some(pending));
        assert!(take_landed_dedupe("dedupe-test", 4).is_none(), "the change has not landed yet");
        assert!(take_landed_dedupe("other", 5).is_none(), "another artifact");
        assert_eq!(take_landed_dedupe("dedupe-test", 5).map(|pending| pending.before), Some(4));
        assert!(take_landed_dedupe("dedupe-test", 6).is_none(), "taken once");
    }
}
