//! Against Dovecot from testdata/servers/start.sh. The tests are ignored without it and run with
//! `cargo test -- --include-ignored`.

mod common;

use std::sync::{Mutex, MutexGuard};

use base64::{engine::general_purpose::STANDARD, Engine};
use common::{open, Time};
use lazymail_core::{
    AccountSetup, ConnectionSecurity, Core, MailAddress, OutgoingMessage, ProviderKind,
    ServerConfig,
};
use tempfile::TempDir;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Server {
    imap: (String, u16),
    smtp: (String, u16),
    cert: Vec<u8>,
    _turn: MutexGuard<'static, ()>,
}

fn addr(var: &str) -> (String, u16) {
    let v = std::env::var(var).unwrap_or_else(|_| panic!("{var} is not set"));
    let (h, p) = v.rsplit_once(':').unwrap();
    (h.to_string(), p.parse().unwrap())
}

fn server() -> Server {
    let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let sink = std::path::PathBuf::from(std::env::var("LAZYMAIL_TEST_SMTP_DIR").unwrap());
    let pem = std::fs::read_to_string(sink.parent().unwrap().join("cert.pem")).unwrap();
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let s = Server {
        imap: addr("LAZYMAIL_TEST_IMAP"),
        smtp: addr("LAZYMAIL_TEST_SMTP"),
        cert: STANDARD.decode(b64).unwrap(),
        _turn: turn,
    };
    s.empty_drafts();
    s
}

// The next test starts from a Drafts folder with nothing in it.
impl Drop for Server {
    fn drop(&mut self) {
        self.empty_drafts();
    }
}

impl Server {
    fn setup(&self) -> AccountSetup {
        AccountSetup {
            address: "alice@example.test".into(),
            name: "Alice".into(),
            provider: Some(ProviderKind::Other),
            password: Some("alice-pass".into()),
            server: Some(ServerConfig {
                imap_host: self.imap.0.clone(),
                imap_port: self.imap.1,
                imap_security: ConnectionSecurity::StartTls,
                smtp_host: self.smtp.0.clone(),
                smtp_port: self.smtp.1,
                smtp_security: ConnectionSecurity::StartTls,
                login_is_local_part: true,
            }),
            pinned_certificate: Some(self.cert.clone()),
            use_graph: false,
        }
    }

    /// Plain IMAP commands as the test user, outside the core.
    fn raw(&self, commands: &[&str]) -> Vec<String> {
        use std::io::{BufRead, BufReader, Write};
        let stream = std::net::TcpStream::connect((self.imap.0.as_str(), self.imap.1)).unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream);
        let mut greeting = String::new();
        lines.read_line(&mut greeting).unwrap();
        let mut got = Vec::new();
        for (i, c) in std::iter::once(&"LOGIN alice alice-pass")
            .chain(commands)
            .enumerate()
        {
            write!(out, "t{i} {c}\r\n").unwrap();
            loop {
                let mut l = String::new();
                assert!(lines.read_line(&mut l).unwrap() > 0, "closed during t{i}");
                let done = l.starts_with(&format!("t{i} "));
                got.push(l.trim_end().to_string());
                if done {
                    break;
                }
            }
        }
        got
    }

    fn empty_drafts(&self) {
        self.raw(&[
            "CREATE Drafts",
            "SELECT Drafts",
            r"STORE 1:* +FLAGS.SILENT (\Deleted)",
            "EXPUNGE",
        ]);
    }

    fn drafts_on_server(&self) -> usize {
        self.raw(&["CREATE Drafts", "SELECT Drafts"])
            .iter()
            .find_map(|l| l.strip_suffix(" EXISTS")?.strip_prefix("* ")?.parse().ok())
            .unwrap()
    }
}

fn message(to: &[&str], bcc: &[&str], subject: &str, text: &str) -> OutgoingMessage {
    let list = |v: &[&str]| {
        v.iter()
            .map(|e| MailAddress {
                name: None,
                email: e.to_string(),
            })
            .collect()
    };
    OutgoingMessage {
        from: None,
        to: list(to),
        cc: Vec::new(),
        bcc: list(bcc),
        subject: subject.into(),
        text: Some(text.into()),
        text_flowed: false,
        html: None,
        attachments: Vec::new(),
        in_reply_to: None,
        references: Vec::new(),
    }
}

fn device(s: &Server, time: &Time, name: &str) -> (TempDir, Core, String) {
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), name, time);
    let id = core.add_account(s.setup()).unwrap().account.id;
    (dir, core, id)
}

#[test]
#[ignore]
fn a_draft_saves_lists_and_each_autosave_replaces_the_one_before() {
    let s = server();
    let (_dir, core, id) = device(&s, &Time::now(), "laptop");

    // Nothing needs to be filled in yet.
    let empty = message(&[], &[], "", "");
    let first = core.draft_save(id.clone(), None, None, empty).unwrap();
    core.draft_remove(id.clone(), first.message_id).unwrap();
    assert_eq!(s.drafts_on_server(), 0);

    let one = message(
        &["bob@example.test"],
        &["carol@example.test"],
        "Plan",
        "one",
    );
    let saved = core.draft_save(id.clone(), None, None, one).unwrap();
    assert_eq!(s.drafts_on_server(), 1);
    core.sync_now(id.clone()).unwrap();
    let listed = core.drafts(id.clone()).unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    let d = &listed[0];
    assert_eq!(d.summary.subject, "Plan");
    assert!(d.summary.flags.draft && d.summary.flags.seen);
    assert_eq!(d.message_id.as_deref(), Some(saved.message_id.as_str()));
    assert_eq!(d.draft_id.as_deref(), Some(saved.draft_id.as_str()));
    assert!(d.to.contains("bob@example.test"), "{}", d.to);
    assert!(d.bcc.contains("carol@example.test"), "{}", d.bcc);
    assert!(!d.older_version);

    // The next autosave names the copy it replaces; the server never holds two.
    let two = message(&["bob@example.test"], &[], "Plan", "two");
    let again = core
        .draft_save(
            id.clone(),
            Some(saved.draft_id.clone()),
            Some(saved.message_id.clone()),
            two,
        )
        .unwrap();
    assert_eq!(again.draft_id, saved.draft_id);
    assert_ne!(again.message_id, saved.message_id);
    assert_eq!(s.drafts_on_server(), 1);
    core.sync_now(id.clone()).unwrap();
    let listed = core.drafts(id.clone()).unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(
        listed[0].message_id.as_deref(),
        Some(again.message_id.as_str())
    );
    let body = core.message(id.clone(), listed[0].summary.id).unwrap();
    assert!(body.body_text.unwrap().contains("two"));

    core.draft_remove(id.clone(), again.message_id).unwrap();
    assert_eq!(s.drafts_on_server(), 0);
    assert!(core.drafts(id.clone()).unwrap().is_empty());
    core.sync_now(id.clone()).unwrap();
    assert!(core.drafts(id).unwrap().is_empty());
}

#[test]
#[ignore]
fn a_draft_saved_on_two_devices_keeps_both_versions() {
    let s = server();
    let time = Time::now();
    let (_a_dir, a, a_id) = device(&s, &time, "laptop");
    let (_b_dir, b, b_id) = device(&s, &time, "desktop");

    let first = a
        .draft_save(
            a_id.clone(),
            None,
            None,
            message(&["bob@example.test"], &[], "Plan", "from the laptop"),
        )
        .unwrap();
    b.sync_now(b_id.clone()).unwrap();
    let seen = b.drafts(b_id.clone()).unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].draft_id.as_deref(), Some(first.draft_id.as_str()));

    // The desktop opens it and saves; the laptop, which has not heard of that, saves too.
    time.advance_secs(5);
    let on_b = b
        .draft_save(
            b_id.clone(),
            Some(first.draft_id.clone()),
            Some(first.message_id.clone()),
            message(&["bob@example.test"], &[], "Plan", "from the desktop"),
        )
        .unwrap();
    assert_eq!(s.drafts_on_server(), 1);
    time.advance_secs(5);
    let on_a = a
        .draft_save(
            a_id.clone(),
            Some(first.draft_id.clone()),
            Some(first.message_id.clone()),
            message(&["bob@example.test"], &[], "Plan", "laptop again"),
        )
        .unwrap();
    assert_eq!(s.drafts_on_server(), 2);

    for (core, id) in [(&a, &a_id), (&b, &b_id)] {
        core.sync_now(id.clone()).unwrap();
        let listed = core.drafts(id.clone()).unwrap();
        assert_eq!(listed.len(), 2, "{listed:?}");
        // The later save wins; the other version stays beside it, marked.
        assert_eq!(
            listed[0].message_id.as_deref(),
            Some(on_a.message_id.as_str())
        );
        assert!(!listed[0].older_version);
        assert_eq!(
            listed[1].message_id.as_deref(),
            Some(on_b.message_id.as_str())
        );
        assert!(listed[1].older_version);
        assert_eq!(listed[1].draft_id, listed[0].draft_id);
    }

    // Throwing the second version away leaves the winner.
    a.draft_remove(a_id.clone(), on_b.message_id).unwrap();
    assert_eq!(s.drafts_on_server(), 1);
    a.sync_now(a_id.clone()).unwrap();
    assert_eq!(a.drafts(a_id).unwrap().len(), 1);
}

#[test]
#[ignore]
fn removing_a_draft_needs_its_whole_id_and_a_message_that_is_not_marked_stays() {
    let s = server();
    let (_dir, core, id) = device(&s, &Time::now(), "laptop");
    let saved = core
        .draft_save(
            id.clone(),
            None,
            None,
            message(&["bob@example.test"], &[], "Plan", "one"),
        )
        .unwrap();
    // Another program's copy, without the \Draft flag, and one whose id holds the first one's.
    let plain = "Message-ID: <plain@x.test>\r\nSubject: plain\r\n\r\nhi";
    let longer = format!(
        "Message-ID: <x{}>\r\nSubject: longer\r\n\r\nhi",
        saved.message_id
    );
    for (raw, flags) in [(plain, ""), (longer.as_str(), r"(\Draft) ")] {
        let append = format!("APPEND Drafts {flags}{{{}+}}\r\n{raw}", raw.len());
        s.raw(&[append.as_str()]);
    }
    core.sync_now(id.clone()).unwrap();
    assert_eq!(s.drafts_on_server(), 3);
    assert_eq!(core.drafts(id.clone()).unwrap().len(), 3);

    for empty in ["", "<>", "  "] {
        assert!(core.draft_remove(id.clone(), empty.into()).is_err());
        let two = message(&[], &[], "Plan", "two");
        assert!(core
            .draft_save(id.clone(), None, Some(empty.into()), two)
            .is_err());
    }
    assert_eq!(s.drafts_on_server(), 3);

    core.draft_remove(id.clone(), saved.message_id).unwrap();
    assert_eq!(s.drafts_on_server(), 2);
    // Another program's message is not removed, and the caller is told.
    let err = core
        .draft_remove(id.clone(), "plain@x.test".into())
        .unwrap_err();
    assert!(err.to_string().contains("another program"), "{err}");
    assert_eq!(s.drafts_on_server(), 2);
    assert_eq!(core.drafts(id).unwrap().len(), 2);
}
