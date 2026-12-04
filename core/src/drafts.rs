use lazymail_accounts::MailAccess;
use lazymail_smtp::build_unfinished;
use lazymail_store::{Flags, Message, NewMessage};

use crate::error::{invalid, Result};
use crate::mail::summary;
use crate::shared::{AccountRt, Shared};
use crate::types::{DraftInfo, OutgoingMessage, SavedDraft};
use crate::views::{is_gmail, role_view};

/// A draft's Message-ID is `draft.<draft id>.<save>@<domain of the sender>`, so the draft it
/// belongs to can be read back from the server's copy, whatever device saved it.
const ID_PREFIX: &str = "draft.";

fn random_hex(bytes: usize) -> Result<String> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|_| invalid("no randomness"))?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

fn is_draft_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn draft_id_of(message_id: &str) -> Option<String> {
    let rest = message_id.strip_prefix(ID_PREFIX)?;
    let (id, _) = rest.split_once('.')?;
    is_draft_id(id).then(|| id.to_string())
}

/// The id without its brackets. An empty one is refused: on a server it would match every message.
fn bare_id(message_id: &str) -> Result<&str> {
    match message_id.trim().trim_matches(['<', '>']).trim() {
        "" => Err(invalid("not a Message-ID")),
        id => Ok(id),
    }
}

fn not_a_draft() -> crate::error::CoreError {
    invalid("this draft was saved by another program and can't be removed here")
}

/// The value of a header in a block of headers, with its folded lines joined.
fn header_value(headers: &str, name: &str) -> String {
    let mut found: Option<String> = None;
    for line in headers.lines() {
        match &mut found {
            Some(v) if line.starts_with([' ', '\t']) => {
                v.push(' ');
                v.push_str(line.trim());
            }
            Some(_) => break,
            None => {
                if let Some((n, v)) = line.split_once(':') {
                    if n.eq_ignore_ascii_case(name) {
                        found = Some(v.trim().to_string());
                    }
                }
            }
        }
    }
    found.unwrap_or_default()
}

impl Shared {
    /// Saves a message in the account's Drafts, without sending it. `replaces` is the copy an
    /// earlier save made (its `message_id`), which is removed once the new one is there; leave it
    /// out for the first save. Another device's copy of the same draft is not touched, so two
    /// devices saving one draft leave two versions.
    pub(crate) async fn draft_save(
        &self,
        account_id: &str,
        draft_id: Option<String>,
        replaces: Option<String>,
        m: OutgoingMessage,
    ) -> Result<SavedDraft> {
        let acc = self.account(account_id)?;
        let draft_id = match draft_id {
            Some(id) if is_draft_id(&id) => id,
            Some(_) => return Err(invalid("not the id of a draft")),
            None => random_hex(16)?,
        };
        let mut draft = self.outgoing(&acc, m);
        let from = draft.from.as_ref().map_or("", |a| a.email.as_str());
        let domain = from.rsplit_once('@').map_or("localhost", |(_, d)| d);
        let message_id = format!("{ID_PREFIX}{draft_id}.{}@{domain}", random_hex(8)?);
        draft.message_id = Some(message_id.clone());
        let built = build_unfinished(&draft)?;
        let replaces = replaces.as_deref().map(bare_id).transpose()?;
        // Whether the replaced copy is gone. When it is not, the save still counts and the old copy
        // shows as an older version.
        let mut removed = true;

        match acc.mode() {
            MailAccess::Imap => {
                let imap = acc.imap().ok_or_else(|| invalid("no mail server"))?;
                let mut conn = imap.connect().await?;
                let done = conn.save_draft(&built.raw, replaces).await;
                conn.logout().await;
                removed = done?;
            }
            MailAccess::Graph => {
                self.graph_call(&acc, acc.graph.create_draft(&built.raw))
                    .await?;
                if let Some(old) = replaces {
                    removed = matches!(
                        self.graph_call(&acc, acc.graph.delete_draft(old)).await,
                        Ok(true)
                    );
                }
            }
            MailAccess::None => self.keep_draft(&acc, &built.raw, &message_id, &draft)?,
        }
        if let Some(old) = replaces.filter(|_| removed) {
            // The new copy is on the server; a failure here only leaves the old row for the next
            // sync to tidy, and must not lose the new id.
            let _ = self.forget_draft(&acc, old);
        }
        Ok(SavedDraft {
            draft_id,
            message_id,
        })
    }

    /// The account's drafts, newest first, as the last sync saw them. A draft saved or removed
    /// since shows after the next sync.
    pub(crate) fn drafts(&self, account_id: &str) -> Result<Vec<DraftInfo>> {
        let acc = self.account(account_id)?;
        let mut seen = std::collections::HashSet::new();
        Ok(self
            .draft_rows(&acc)?
            .into_iter()
            .map(|m| {
                let draft_id = m.message_id.as_deref().and_then(draft_id_of);
                let headers = m.headers.as_deref().unwrap_or_default();
                DraftInfo {
                    bcc: header_value(headers, "bcc"),
                    // The rows come newest first, so the first of a draft is its latest version.
                    older_version: draft_id.as_ref().is_some_and(|id| !seen.insert(id.clone())),
                    draft_id,
                    message_id: m.message_id.clone(),
                    to: m.to.clone(),
                    cc: m.cc.clone(),
                    in_reply_to: m.in_reply_to.clone(),
                    summary: summary(&m),
                }
            })
            .collect())
    }

    /// Removes the draft with this Message-ID from the server and the list. One that is gone
    /// already is fine. A message that is no longer marked as a draft stays and the call
    /// fails, so the caller can say why the row is still there.
    pub(crate) async fn draft_remove(&self, account_id: &str, message_id: &str) -> Result<()> {
        let acc = self.account(account_id)?;
        let id = bare_id(message_id)?;
        match acc.mode() {
            MailAccess::Imap => {
                let imap = acc.imap().ok_or_else(|| invalid("no mail server"))?;
                let mut conn = imap.connect().await?;
                let done = conn.remove_draft(id).await;
                conn.logout().await;
                let done = done?;
                if done.kept && !done.removed {
                    return Err(not_a_draft());
                }
            }
            MailAccess::Graph => {
                if !self.graph_call(&acc, acc.graph.delete_draft(id)).await? {
                    return Err(not_a_draft());
                }
            }
            MailAccess::None => {}
        }
        self.forget_draft(&acc, id)
    }

    /// The ids of the messages in the account's Drafts, newest first.
    fn draft_ids(&self, acc: &AccountRt) -> Result<Vec<i64>> {
        let Some(view) = role_view(acc, "drafts")? else {
            return Ok(Vec::new());
        };
        let store = acc.store.lock().unwrap();
        let scope = view.scope(&store, is_gmail(acc))?;
        let mut ids = Vec::new();
        loop {
            let page = store.scope_page(&scope, ids.len(), 200)?;
            let n = page.len();
            ids.extend(page.into_iter().map(|h| h.message_id));
            if n < 200 {
                return Ok(ids);
            }
        }
    }

    /// The messages in the account's Drafts, newest first.
    fn draft_rows(&self, acc: &AccountRt) -> Result<Vec<Message>> {
        let ids = self.draft_ids(acc)?;
        let store = acc.store.lock().unwrap();
        let mut rows = Vec::new();
        for id in ids {
            rows.extend(store.message(id)?);
        }
        Ok(rows)
    }

    /// Takes the draft's row out of the list now, so the list does not wait for the sync that
    /// would find it gone. Only a row still marked as a draft goes, since the server keeps any
    /// other message.
    fn forget_draft(&self, acc: &AccountRt, message_id: &str) -> Result<()> {
        let ids = self.draft_ids(acc)?;
        let store = acc.store.lock().unwrap();
        for id in ids {
            if let Some((Some(m), flags)) = store.message_ref(id)? {
                if m == message_id && flags.draft {
                    store.delete_message(id)?;
                }
            }
        }
        Ok(())
    }

    /// An account with no mailbox keeps its drafts in its own store, in a Drafts folder.
    fn keep_draft(
        &self,
        acc: &AccountRt,
        raw: &[u8],
        message_id: &str,
        draft: &lazymail_smtp::Draft,
    ) -> Result<()> {
        let from = draft.from.as_ref();
        let line = |v: &[lazymail_smtp::Address]| {
            v.iter()
                .map(|a| match &a.name {
                    Some(n) => format!("{n} <{}>", a.email),
                    None => a.email.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let text = String::from_utf8_lossy(raw);
        let head = text.split("\r\n\r\n").next().unwrap_or_default();
        let store = acc.store.lock().unwrap();
        let folder = store.upsert_folder("Drafts", Some("drafts"))?;
        store.insert_message(&NewMessage {
            folder_id: folder.id,
            message_id: Some(message_id.to_string()),
            in_reply_to: draft.in_reply_to.clone(),
            references: draft.references.clone(),
            subject: draft.subject.clone(),
            from_name: from.and_then(|a| a.name.clone()).unwrap_or_default(),
            from_addr: from.map(|a| a.email.clone()).unwrap_or_default(),
            to: line(&draft.to),
            cc: line(&draft.cc),
            date: draft.date,
            size: raw.len() as u32,
            flags: Flags {
                seen: true,
                draft: true,
                ..Flags::default()
            },
            headers: Some(head.to_string()),
            body_text: draft.text.clone(),
            body_html: draft.html.clone(),
            ..NewMessage::default()
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_draft_is_read_back_from_its_message_id() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            draft_id_of(&format!("draft.{id}.0011223344556677@x.test")),
            Some(id.to_string())
        );
        assert_eq!(draft_id_of("draft.short.1@x.test"), None);
        assert_eq!(draft_id_of("abc@x.test"), None);
        assert!(is_draft_id(id) && !is_draft_id(&id.to_uppercase()));
    }

    #[test]
    fn a_gmail_draft_is_the_mail_under_the_draft_label_and_a_second_version_is_marked() {
        use lazymail_accounts::{Account, Provider};
        use lazymail_sync::system_clock;

        use crate::callbacks::{TokenFailure, TokenProvider, TokenResource};
        use crate::{Core, DevKey};

        struct NoTokens;

        impl TokenProvider for NoTokens {
            fn access_token(
                &self,
                _: String,
                _: String,
                _: TokenResource,
            ) -> Result<String, TokenFailure> {
                Err(TokenFailure::InteractionRequired)
            }
        }

        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        let core = Core::with_clock(
            &dir.path().join("data"),
            "test",
            Box::new(DevKey::open(dir.path().join("dev.key")).unwrap()),
            Box::new(NoTokens),
            system_clock(),
        )
        .unwrap();
        let account_dir = core.shared.dir.join("accounts").join("a1");
        std::fs::create_dir_all(&account_dir).unwrap();
        let acc = core
            .shared
            .make_account(
                &account_dir,
                Account::new("a1", Provider::Gmail, "me@example.com", "Me"),
                None,
                None,
            )
            .unwrap();
        core.shared.accounts.lock().unwrap().push(acc.clone());

        let id = "0123456789abcdef0123456789abcdef";
        {
            let store = acc.store.lock().unwrap();
            let all = store
                .upsert_folder("[Gmail]/All Mail", Some("all"))
                .unwrap();
            let put = |message_id: String, date: i64, labels: &[&str]| {
                store
                    .insert_message(&NewMessage {
                        folder_id: all.id,
                        gm_msgid: Some(date),
                        message_id: Some(message_id),
                        subject: "Plan".into(),
                        date,
                        labels: labels.iter().map(|l| l.to_string()).collect(),
                        headers: Some("Bcc: <c@example.com>".into()),
                        ..NewMessage::default()
                    })
                    .unwrap();
            };
            put(
                format!("draft.{id}.1111111111111111@example.com"),
                100,
                &[r"\Draft"],
            );
            put(
                format!("draft.{id}.2222222222222222@example.com"),
                200,
                &[r"\Draft"],
            );
            put("sent-mail@example.com".into(), 300, &[r"\Sent"]);
        }

        let drafts = core.drafts("a1".into()).unwrap();
        assert_eq!(drafts.len(), 2, "{drafts:?}");
        assert_eq!(drafts[0].draft_id.as_deref(), Some(id));
        assert!(!drafts[0].older_version && drafts[1].older_version);
        assert_eq!(drafts[0].summary.date, 200);
        assert_eq!(drafts[0].bcc, "<c@example.com>");

        // More than one page of drafts: all are listed, and the one named goes.
        {
            let store = acc.store.lock().unwrap();
            let all = store
                .upsert_folder("[Gmail]/All Mail", Some("all"))
                .unwrap();
            for n in 0..450 {
                store
                    .insert_message(&NewMessage {
                        folder_id: all.id,
                        gm_msgid: Some(1000 + n),
                        message_id: Some(format!("many.{n}@example.com")),
                        date: 1000 + n,
                        labels: vec![r"\Draft".into()],
                        flags: Flags {
                            draft: true,
                            ..Flags::default()
                        },
                        ..NewMessage::default()
                    })
                    .unwrap();
            }
        }
        assert_eq!(core.drafts("a1".into()).unwrap().len(), 452);
        core.shared
            .forget_draft(&acc, "many.3@example.com")
            .unwrap();
        assert_eq!(core.drafts("a1".into()).unwrap().len(), 451);
    }

    #[test]
    fn a_folded_header_is_read_whole() {
        let h = "Subject: a\r\nBcc: <a@x.test>,\r\n <b@x.test>\r\nTo: c@x.test";
        assert_eq!(header_value(h, "bcc"), "<a@x.test>, <b@x.test>");
        assert_eq!(header_value(h, "cc"), "");
    }

    /// A Graph account whose calls go to a local mock server.
    fn graph_account() -> (
        crate::Core,
        std::sync::Arc<AccountRt>,
        tempfile::TempDir,
        tokio::runtime::Runtime,
        wiremock::MockServer,
    ) {
        use lazymail_accounts::{Account, MailAccess, Provider};
        use lazymail_graph::Graph;
        use lazymail_sync::system_clock;

        use crate::callbacks::{TokenFailure, TokenProvider, TokenResource};
        use crate::{Core, DevKey};

        struct Fixed;

        impl TokenProvider for Fixed {
            fn access_token(
                &self,
                _: String,
                _: String,
                _: TokenResource,
            ) -> Result<String, TokenFailure> {
                Ok("tok".into())
            }
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(wiremock::MockServer::start());
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        let core = Core::with_clock(
            &dir.path().join("data"),
            "test",
            Box::new(DevKey::open(dir.path().join("dev.key")).unwrap()),
            Box::new(Fixed),
            system_clock(),
        )
        .unwrap();
        let account_dir = core.shared.dir.join("accounts").join("g1");
        std::fs::create_dir_all(&account_dir).unwrap();
        let mut account = Account::new("g1", Provider::Microsoft365, "me@example.com", "Me");
        account.mail = MailAccess::Graph;
        let acc = core
            .shared
            .make_account(&account_dir, account, None, None)
            .unwrap();
        let mut acc = std::sync::Arc::try_unwrap(acc).ok().unwrap();
        acc.graph = std::sync::Arc::new(Graph::with_base_url(
            "g1",
            core.shared.tokens.clone(),
            &server.uri(),
        ));
        let acc = std::sync::Arc::new(acc);
        core.shared.accounts.lock().unwrap().push(acc.clone());
        (core, acc, dir, rt, server)
    }

    fn message() -> crate::types::OutgoingMessage {
        crate::types::OutgoingMessage {
            from: None,
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: "Plan".into(),
            text: Some("hi".into()),
            text_flowed: false,
            html: None,
            attachments: Vec::new(),
            in_reply_to: None,
            references: Vec::new(),
        }
    }

    async fn old_copy(server: &wiremock::MockServer, is_draft: bool) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};

        Mock::given(method("GET"))
            .and(path("/me/mailFolders/drafts/messages"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(
                    serde_json::json!({ "value": [{
                        "id": "d1",
                        "lastModifiedDateTime": "2026-11-29T10:00:00Z",
                        "parentFolderId": "drafts-id",
                        "isDraft": is_draft
                    }]})
                    .to_string(),
                    "application/json",
                ),
            )
            .mount(server)
            .await;
    }

    #[test]
    fn removing_a_graph_message_that_is_no_longer_a_draft_is_refused() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};

        let (core, _acc, _dir, rt, server) = graph_account();
        rt.block_on(async {
            old_copy(&server, false).await;
            Mock::given(method("POST"))
                .and(path("/me/messages/d1/permanentDelete"))
                .respond_with(ResponseTemplate::new(204))
                .expect(0)
                .mount(&server)
                .await;
            let err = core
                .shared
                .draft_remove("g1", "draft.1.a@example.com")
                .await
                .unwrap_err();
            assert!(err.to_string().contains("another program"), "{err}");
        });
    }

    #[test]
    fn a_graph_save_is_kept_when_the_earlier_copy_cannot_be_deleted() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};

        let (core, _acc, _dir, rt, server) = graph_account();
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/me/messages"))
                .respond_with(
                    ResponseTemplate::new(201).set_body_raw(
                        serde_json::json!({
                            "id": "n1",
                            "lastModifiedDateTime": "2026-11-29T11:00:00Z",
                            "parentFolderId": "drafts-id"
                        })
                        .to_string(),
                        "application/json",
                    ),
                )
                .mount(&server)
                .await;
            old_copy(&server, true).await;
            Mock::given(method("POST"))
                .and(path("/me/messages/d1/permanentDelete"))
                .respond_with(ResponseTemplate::new(400))
                .mount(&server)
                .await;
            let saved = core
                .shared
                .draft_save("g1", None, Some("draft.1.a@example.com".into()), message())
                .await
                .unwrap();
            assert!(saved.message_id.starts_with("draft."));

            // The same when the earlier copy is no longer a draft: kept, and the save still counts.
            server.reset().await;
            Mock::given(method("POST"))
                .and(path("/me/messages"))
                .respond_with(
                    ResponseTemplate::new(201).set_body_raw(
                        serde_json::json!({
                            "id": "n2",
                            "lastModifiedDateTime": "2026-11-29T11:00:00Z",
                            "parentFolderId": "drafts-id"
                        })
                        .to_string(),
                        "application/json",
                    ),
                )
                .mount(&server)
                .await;
            old_copy(&server, false).await;
            core.shared
                .draft_save("g1", None, Some("draft.1.a@example.com".into()), message())
                .await
                .unwrap();
        });
    }
}
