use serde::{Deserialize, Serialize};

/// What the person did that can be undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum ActionKind {
    Move,
    Archive,
    Trash,
    /// The person put a label on a message.
    LabelAdd,
    /// The person took a label off a message.
    LabelRemove,
}

/// One entry of the Undo list that the person's own actions made.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ActionUndoRow {
    pub entry_id: i64,
    pub action: ActionKind,
    pub message_id: i64,
    pub created: i64,
    pub expires: i64,
}
