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
    /// The person archived all the mail from one sender at once.
    ArchiveSender,
}

/// One entry of the Undo list that the person's own actions made.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ActionUndoRow {
    pub entry_id: i64,
    pub action: ActionKind,
    pub message_id: i64,
    /// How many messages this entry puts back; more than one for a sender archive.
    pub count: u32,
    pub created: i64,
    pub expires: i64,
}

/// What a folder or label holds on the server: messages, and for a folder the folders inside.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct FolderHolds {
    pub messages: u32,
    pub folders: u32,
}
