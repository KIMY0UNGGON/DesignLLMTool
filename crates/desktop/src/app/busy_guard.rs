//! While a video insertion, an image replacement or an image crop is applied to an artifact, the other changes to it wait:
//! only the edit's own commit goes through. `apply.rs` holds a direct edit that meets one; `DesktopApp::call` refuses a request.

use super::*;

/// The kind of edit an artifact is busy with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BusyKind {
    VideoInsert,
    ImageReplacement,
    ImageCrop,
}

/// An edit being applied to an artifact, which the other changes to it wait for.
#[derive(Clone, Debug)]
pub(super) struct Busy {
    pub(super) kind: BusyKind,
    /// The node the edit replaces or crops: a reservation of it waits too. A video insertion adds a node and names none.
    pub(super) node_id: Option<String>,
}

impl Busy {
    /// The refusal an agent's run gets.
    pub(super) fn error(&self) -> DltError {
        let message = match self.kind {
            BusyKind::VideoInsert => "a video insertion is being applied to this artifact",
            BusyKind::ImageReplacement => "an image replacement is being applied to this artifact",
            BusyKind::ImageCrop => "an image crop is being applied to this artifact",
        };
        DltError::new(ErrorCode::TargetBusy, message)
    }

    /// What the window says when it does not send a request of its own (`DesktopApp::call`).
    pub(super) fn request_refusal(&self) -> &'static str {
        match self.kind {
            BusyKind::VideoInsert => "동영상 노드를 추가하는 동안 같은 작업물의 다른 변경을 잠시 보류합니다",
            BusyKind::ImageReplacement => "이미지 교체를 적용하는 동안 같은 작업물의 다른 변경을 잠시 보류합니다",
            BusyKind::ImageCrop => "이미지 자르기를 적용하는 동안 같은 작업물의 다른 변경은 보내지 않습니다",
        }
    }

    /// What a held direct edit says, and the window's notice about it (`apply.rs`).
    pub(super) fn held_edit_messages(&self) -> (&'static str, &'static str) {
        match self.kind {
            BusyKind::VideoInsert => (
                "동영상 노드를 적용 중입니다. 입력은 보존했으며 적용이 끝난 뒤 최신 상태를 확인하세요",
                "동영상 노드를 적용하는 동안 다른 변경을 보내지 않았습니다. 입력은 보류 항목에 보존했습니다",
            ),
            BusyKind::ImageReplacement => (
                "이미지 교체를 적용 중입니다. 변경을 보존했습니다. 교체가 끝난 뒤 최신 작업물에서 다시 입력하세요",
                "이미지 교체 적용 중에는 같은 작업물의 변경을 보내지 않습니다. 입력은 보류 항목에 보존했습니다",
            ),
            BusyKind::ImageCrop => (
                "이미지 자르기를 적용 중입니다. 변경을 보존했습니다. 끝난 뒤 최신 작업물에서 다시 입력하세요",
                "이미지 자르기 적용 중에는 같은 작업물의 변경을 보내지 않습니다. 입력은 보류 항목에 보존했습니다",
            ),
        }
    }

    /// The window's notice when an automatic change waits (`apply.rs`): only an image replacement tells it.
    pub(super) fn automatic_change_notice(&self) -> Option<&'static str> {
        (self.kind == BusyKind::ImageReplacement).then_some("이미지 교체 적용 중에는 같은 작업물의 자동 변경을 보류합니다")
    }

    /// Whether `targets.reserve` with `params` reserves the edit's node.
    pub(super) fn reserved_by(&self, params: &Value) -> bool {
        self.node_id.as_deref().is_some_and(|node_id| reserves_node(params, node_id))
    }
}

/// Whether the `node_ids` of a `targets.reserve` request name `node_id`.
pub(super) fn reserves_node(params: &Value, node_id: &str) -> bool {
    params.get("node_ids").and_then(Value::as_array).is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(node_id)))
}

impl DesktopApp {
    /// The edit being applied to `artifact_id` that `action` is not part of. A change to the artifact waits for it; the edit's
    /// own commit (`action` carries its token) does not.
    pub(super) fn competing_target(&self, artifact_id: &str, action: &PendingAction) -> Option<Busy> {
        let video = self.video_insert.as_ref()
            .filter(|pending| pending.stage == VideoInsertStage::Applying && pending.intent.artifact_id == artifact_id)
            .filter(|pending| !matches!(action, PendingAction::VideoInsertApply { token } if *token == pending.intent.token))
            .map(|_| Busy { kind: BusyKind::VideoInsert, node_id: None });
        let replacement = || self.pending_image_replacement.as_ref()
            .filter(|pending| pending.stage == ImageReplacementStage::Applying && pending.intent.artifact_id == artifact_id)
            .filter(|pending| !matches!(action, PendingAction::ImageReplacementApply { token } if *token == pending.intent.token))
            .map(|pending| Busy { kind: BusyKind::ImageReplacement, node_id: Some(pending.intent.node_id.clone()) });
        let crop = || self.image_crop_editor.as_ref()
            .filter(|editor| editor.stage == ImageCropStage::Applying && editor.intent.artifact_id == artifact_id)
            .filter(|editor| !matches!(action, PendingAction::ImageCropApply { token } if *token == editor.intent.token))
            .map(|editor| Busy { kind: BusyKind::ImageCrop, node_id: Some(editor.intent.node_id.clone()) });
        video.or_else(replacement).or_else(crop)
    }
}
