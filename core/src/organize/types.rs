use lazymail_organize as org;

/// The person's organizer settings for one account. The folder set always ends with Unsure.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeSettings {
    pub folders: Vec<String>,
    /// Addresses and domains the person added to the protected list.
    pub protected_add: Vec<String>,
    /// Default entries the person took off it.
    pub protected_remove: Vec<String>,
    /// Domains of the person's own school, protected like any other.
    pub school_domains: Vec<String>,
}

impl From<&org::Config> for OrganizeSettings {
    fn from(c: &org::Config) -> Self {
        OrganizeSettings {
            folders: c.folders.clone(),
            protected_add: c.protected_add.clone(),
            protected_remove: c.protected_remove.clone(),
            school_domains: c.school_domains.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OrganizePhase {
    /// One answer per sender.
    Senders,
    /// Single emails of senders that send mixed mail.
    Emails,
    Labels,
    Moves,
    Undo,
    /// New mail.
    Propose,
}

impl From<org::Phase> for OrganizePhase {
    fn from(p: org::Phase) -> Self {
        match p {
            org::Phase::Senders => OrganizePhase::Senders,
            org::Phase::Emails => OrganizePhase::Emails,
            org::Phase::Labels => OrganizePhase::Labels,
            org::Phase::Moves => OrganizePhase::Moves,
            org::Phase::Undo => OrganizePhase::Undo,
            org::Phase::Propose => OrganizePhase::Propose,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct OrganizeLookReport {
    pub asked: u32,
    pub decided: u32,
    pub mixed: u32,
    pub emails: u32,
    /// Senders left out because their mail never moves.
    pub protected: u32,
    /// Senders the model did not answer for; looking again asks them again.
    pub unanswered: u32,
    pub requests: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
    pub stopped: bool,
}

impl From<org::LookReport> for OrganizeLookReport {
    fn from(r: org::LookReport) -> Self {
        OrganizeLookReport {
            asked: r.asked as u32,
            decided: r.decided as u32,
            mixed: r.mixed as u32,
            emails: r.emails as u32,
            protected: r.protected as u32,
            unanswered: r.unanswered as u32,
            requests: r.requests,
            input_tokens: r.usage.input_tokens,
            output_tokens: r.usage.output_tokens,
            cost_usd: r.cost_usd,
            stopped: r.stopped,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeFolderPlan {
    pub name: String,
    /// The folder's row, when the account already has it.
    pub folder_id: Option<i64>,
    pub senders: u32,
    pub messages: u32,
    /// Messages that are in the folder already.
    pub in_place: u32,
    /// False for Unsure, whose mail is labelled and stays where it is.
    pub moves: bool,
}

/// What a sorting would do, counted per folder. Nothing has been changed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizePlan {
    pub folders: Vec<OrganizeFolderPlan>,
    /// Messages of protected senders, which never move.
    pub protected: u32,
    /// Flagged messages, which never move either.
    pub flagged: u32,
    /// Messages not decided yet; a look decides them.
    pub undecided: u32,
    /// Hand this to `organize_queue_moves` to move what this plan shows and nothing that
    /// arrived after it: new mail gets proposals.
    pub through: i64,
}

impl From<org::Plan> for OrganizePlan {
    fn from(p: org::Plan) -> Self {
        OrganizePlan {
            folders: p
                .folders
                .into_iter()
                .map(|f| OrganizeFolderPlan {
                    name: f.name,
                    folder_id: f.existing,
                    senders: f.senders,
                    messages: f.messages,
                    in_place: f.in_place,
                    moves: f.moves,
                })
                .collect(),
            protected: p.protected,
            flagged: p.flagged,
            undecided: p.undecided,
            through: p.through,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ProtectedReason {
    Bank,
    Payments,
    Government,
    School,
    /// The person has written to this address.
    WrittenTo,
    /// The person put it on the list.
    Added,
}

impl From<org::Why> for ProtectedReason {
    fn from(w: org::Why) -> Self {
        match w {
            org::Why::Bank => ProtectedReason::Bank,
            org::Why::Payments => ProtectedReason::Payments,
            org::Why::Government => ProtectedReason::Government,
            org::Why::School => ProtectedReason::School,
            org::Why::WrittenTo => ProtectedReason::WrittenTo,
            org::Why::Added => ProtectedReason::Added,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProtectedSenderInfo {
    pub address: String,
    pub name: String,
    pub count: u32,
    pub reason: ProtectedReason,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UnsureSenderInfo {
    pub address: String,
    pub name: String,
    pub count: u32,
    pub subjects: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeLabelReport {
    pub labelled: u32,
    /// Messages that already carried the label.
    pub already: u32,
    /// Messages that were gone, or that the server refused.
    pub skipped: u32,
    /// The server keeps no such labels, so Alazy keeps them and syncs them with the settings.
    pub local: bool,
    pub stopped: bool,
}

impl From<org::LabelReport> for OrganizeLabelReport {
    fn from(r: org::LabelReport) -> Self {
        OrganizeLabelReport {
            labelled: r.labelled,
            already: r.already,
            skipped: r.skipped,
            local: r.local,
            stopped: r.stopped,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeSample {
    pub message_id: i64,
    pub address: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeRun {
    pub run: i64,
    pub pending: u32,
    pub done: u32,
    pub skipped: u32,
    pub failed: u32,
}

impl From<lazymail_store::BatchCounts> for OrganizeRun {
    fn from(b: lazymail_store::BatchCounts) -> Self {
        OrganizeRun {
            run: b.batch,
            pending: b.pending,
            done: b.done,
            skipped: b.skipped,
            failed: b.failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeMoveReport {
    pub moved: u32,
    /// Left alone because the mail was flagged, protected or gone by the time it was reached.
    pub skipped: u32,
    /// Refused by the server.
    pub failed: u32,
    /// Still waiting; running the same run again continues it.
    pub pending: u32,
    pub stopped: bool,
}

impl From<org::MoveReport> for OrganizeMoveReport {
    fn from(r: org::MoveReport) -> Self {
        OrganizeMoveReport {
            moved: r.moved,
            skipped: r.skipped,
            failed: r.failed,
            pending: r.pending,
            stopped: r.stopped,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OrganizeStage {
    Labels,
    Moves,
}

impl From<org::UndoStage> for OrganizeStage {
    fn from(s: org::UndoStage) -> Self {
        match s {
            org::UndoStage::Labels => OrganizeStage::Labels,
            org::UndoStage::Moves => OrganizeStage::Moves,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeUndoRow {
    pub entry_id: i64,
    /// None for a plain move made elsewhere in the app.
    pub run: Option<i64>,
    pub stage: OrganizeStage,
    pub message_id: i64,
    pub created: i64,
    pub expires: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeUndoBatch {
    pub run: i64,
    pub stage: OrganizeStage,
    pub count: u32,
    pub created: i64,
}

/// What putting one change back came to. A skipped change was made elsewhere since and is left
/// as it is.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum UndoResult {
    Restored,
    Skipped { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeSkipped {
    pub message_id: i64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeUndoReport {
    pub restored: u32,
    pub skipped: Vec<OrganizeSkipped>,
    pub stopped: bool,
}

/// Where one new email would go. Nothing moves until the person confirms.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrganizeProposal {
    pub message_id: i64,
    pub address: String,
    pub subject: String,
    pub category: String,
    /// The sender was sorted before, so the model was not asked.
    pub known_sender: bool,
}

impl From<org::Proposal> for OrganizeProposal {
    fn from(p: org::Proposal) -> Self {
        OrganizeProposal {
            message_id: p.message_id,
            address: p.addr,
            subject: p.subject,
            category: p.category,
            known_sender: p.known_sender,
        }
    }
}

/// An estimate with the arrival number it counted through. Passing `through` to
/// `organize_look` or `organize_propose` keeps the request to the mail the estimate showed.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct OrganizeEstimate {
    pub estimate: crate::AiEstimate,
    pub through: i64,
}
