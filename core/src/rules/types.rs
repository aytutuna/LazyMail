use lazymail_rules as rules;

/// What a message has to have for a rule to apply: every condition that is set. A list matches
/// when any of its entries is found, ignoring case.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct RuleConditions {
    /// In the sender's name or address.
    pub from: Vec<String>,
    /// In a To or Cc name or address.
    pub to: Vec<String>,
    pub subject: Vec<String>,
    /// In the text of the message.
    pub words: Vec<String>,
    /// With or without an attachment.
    pub attachment: Option<bool>,
    /// Only mail of the account with this address. An address, not an account id: the rules
    /// sync, and every device makes its own ids.
    pub account_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RuleAction {
    Label {
        name: String,
    },
    /// By the folder's name as the account lists it.
    Move {
        folder: String,
    },
    Flag,
    MarkRead,
    Notify,
    /// Saves a draft that forwards the message. Nothing is ever sent.
    ForwardDraft {
        to: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RuleInfo {
    /// Empty for a rule that is new; saving it gives it an id.
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// The mail server runs it, after the person confirmed writing it there.
    pub on_server: bool,
    pub conditions: RuleConditions,
    pub actions: Vec<RuleAction>,
}

impl From<&rules::Rule> for RuleInfo {
    fn from(r: &rules::Rule) -> Self {
        let c = &r.conditions;
        RuleInfo {
            id: r.id.clone(),
            name: r.name.clone(),
            enabled: r.enabled,
            on_server: r.on == rules::RunOn::Server,
            conditions: RuleConditions {
                from: c.from.clone(),
                to: c.to.clone(),
                subject: c.subject.clone(),
                words: c.words.clone(),
                attachment: c.attachment,
                account_address: c.account.clone(),
            },
            actions: r
                .actions
                .iter()
                .map(|a| match a {
                    rules::Action::Label { name } => RuleAction::Label { name: name.clone() },
                    rules::Action::Move { folder } => RuleAction::Move {
                        folder: folder.clone(),
                    },
                    rules::Action::Flag => RuleAction::Flag,
                    rules::Action::MarkRead => RuleAction::MarkRead,
                    rules::Action::Notify => RuleAction::Notify,
                    rules::Action::ForwardDraft { to } => {
                        RuleAction::ForwardDraft { to: to.clone() }
                    }
                })
                .collect(),
        }
    }
}

impl From<RuleInfo> for rules::Rule {
    fn from(i: RuleInfo) -> Self {
        let c = i.conditions;
        let mut rule = rules::Rule::new(
            &i.name,
            rules::Conditions {
                from: c.from,
                to: c.to,
                subject: c.subject,
                words: c.words,
                attachment: c.attachment,
                account: c.account_address.map(|a| a.trim().to_lowercase()),
            },
            i.actions
                .into_iter()
                .map(|a| match a {
                    RuleAction::Label { name } => rules::Action::Label { name },
                    RuleAction::Move { folder } => rules::Action::Move { folder },
                    RuleAction::Flag => rules::Action::Flag,
                    RuleAction::MarkRead => rules::Action::MarkRead,
                    RuleAction::Notify => rules::Action::Notify,
                    RuleAction::ForwardDraft { to } => rules::Action::ForwardDraft { to },
                })
                .collect(),
        );
        if !i.id.is_empty() {
            rule.id = i.id;
        }
        rule.enabled = i.enabled;
        rule.on = if i.on_server {
            rules::RunOn::Server
        } else {
            rules::RunOn::Computer
        };
        rule
    }
}

/// A rule the AI wrote for the person's description. It does not run until saved with
/// `rule_save`, as it is or edited first.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RuleProposal {
    pub rule: RuleInfo,
    /// What the AI could not do, in a sentence.
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RulesStopped {
    /// Another device runs the rules.
    NotMainComputer,
    /// The lease went to another device in the middle of the run.
    LeaseLost,
    /// A message waits for its text; the next run looks again.
    WaitingForBody,
}

/// An action that failed. It is not tried again, so a rule never runs twice on one message.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RuleFailure {
    pub rule_id: String,
    pub message_id: i64,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RulesRunReport {
    /// Messages the rules went through.
    pub processed: u32,
    /// Actions that changed something.
    pub changed: u32,
    pub failed: Vec<RuleFailure>,
    pub stopped: Option<RulesStopped>,
    /// The first run only marks where the Inbox stands; mail already there is left alone.
    pub first_run: bool,
    /// More new mail is waiting than one run takes; run again.
    pub more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ServerRulesKind {
    /// ManageSieve, on Fastmail, Dovecot and similar servers.
    Sieve,
    /// Inbox rules of Microsoft 365 and Outlook.com.
    Graph,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RuleStays {
    pub rule_id: String,
    pub reason: String,
}

/// What would be written to the mail server, for the person to read and confirm.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerRulesPlan {
    pub kind: ServerRulesKind,
    /// The rules that will run on the server, in order.
    pub rules: Vec<String>,
    /// Rules that were on the server and cannot be any more.
    pub back_to_computer: Vec<String>,
    /// For Sieve, the script that will be written.
    pub script: Option<String>,
    /// For Graph, the names of the rules that will be created.
    pub graph_rules: Vec<String>,
    /// Chosen rules that stay on the computer.
    pub stays: Vec<RuleStays>,
}

/// A filter already on the server. Shown as it is, never changed from here.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerFilterInfo {
    pub name: String,
    pub enabled: bool,
    /// Written by Alazy.
    pub ours: bool,
    pub detail: String,
}

impl From<rules::ServerFilter> for ServerFilterInfo {
    fn from(f: rules::ServerFilter) -> Self {
        ServerFilterInfo {
            name: f.name,
            enabled: f.enabled,
            ours: f.ours,
            detail: f.detail,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum UnsubscribeMethod {
    /// A POST to an https address, with no page for the person to see.
    OneClick { url: String },
    /// A message the sender's mailbox reads. It goes into the Outbox.
    Mailto {
        to: String,
        subject: String,
        body: String,
    },
    /// A page the person opens and finishes there.
    Link { url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UnsubscribeOffer {
    pub message_id: i64,
    /// Name and address, for the question.
    pub sender: String,
    /// What the message offers, the one to try first at the front.
    pub methods: Vec<UnsubscribeMethod>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum UnsubscribeDone {
    /// The sender answered the request with success.
    Posted,
    /// The message is in the Outbox, which sends it with the rest.
    Queued { outbox_id: i64 },
    /// The page for the app to open.
    Open { url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ArchiveOffer {
    pub sender: String,
    pub folder: String,
    pub count: u32,
    /// Flagged mail from the sender, which stays.
    pub kept_flagged: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FailedMessage {
    pub message_id: i64,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ArchiveResult {
    pub moved: u32,
    pub failed: Vec<FailedMessage>,
}

/// An entry of the Undo list that a rule made.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RuleUndoRow {
    pub entry_id: i64,
    /// What it put back: flags, a label, a draft or a move.
    pub kind: String,
    /// The message it changed, 0 when the entry does not say.
    pub message_id: i64,
    pub created: i64,
    pub expires: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PowerState {
    Battery,
    Mains,
    Unknown,
}

impl From<PowerState> for lazymail_ai::PowerSource {
    fn from(p: PowerState) -> Self {
        match p {
            PowerState::Battery => lazymail_ai::PowerSource::Battery,
            PowerState::Mains => lazymail_ai::PowerSource::Mains,
            PowerState::Unknown => lazymail_ai::PowerSource::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DigestEntryInfo {
    pub message_id: i64,
    pub sender: String,
    pub subject: String,
    /// None when the engine did not read the newsletter, or the account does not allow it.
    pub summary: Option<String>,
}

/// The day's newsletters of one account.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DigestInfo {
    pub account_id: String,
    pub day: String,
    pub created: i64,
    pub entries: Vec<DigestEntryInfo>,
    /// Newsletters of the day beyond the ones listed.
    pub omitted: u32,
    pub written_by: Option<String>,
}

impl From<rules::Digest> for DigestInfo {
    fn from(d: rules::Digest) -> Self {
        DigestInfo {
            account_id: d.account,
            day: d.day,
            created: d.created,
            entries: d
                .entries
                .into_iter()
                .map(|e| DigestEntryInfo {
                    message_id: e.message_id,
                    sender: e.sender,
                    subject: e.subject,
                    summary: e.summary,
                })
                .collect(),
            omitted: d.omitted as u32,
            written_by: d.written_by,
        }
    }
}

/// An estimate with the arrival number it counted through. Passing `through` to `digest_build`
/// keeps the digest to the newsletters the estimate showed. For a day that already has its digest
/// the estimate counts only the newsletters that came after it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DigestEstimate {
    pub estimate: crate::AiEstimate,
    pub through: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DigestResult {
    Built {
        digest: DigestInfo,
    },
    /// The day has its digest and no newsletter has come since.
    Exists,
    NotMainComputer,
    /// Model work waits for the charger.
    OnBattery,
}
