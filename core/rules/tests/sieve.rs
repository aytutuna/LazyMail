//! Against Dovecot with Pigeonhole from testdata/servers/start.sh. The tests are ignored without
//! it and run with `cargo test -- --include-ignored`.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};

use lazymail_rules::{
    apply_sieve, plan_server, sieve_filters, Action, Conditions, Error, ManageSieve, Rule, RuleSet,
    ServerKind, Transport, Written, SCRIPT_NAME,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};

// Every test uses bob's one active script, so they take turns.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Env {
    host: String,
    port: u16,
    user: String,
    pass: String,
    lda: Vec<String>,
    lda_libs: String,
    mail: PathBuf,
    _turn: MutexGuard<'static, ()>,
}

fn env() -> Option<Env> {
    let addr = std::env::var("LAZYMAIL_TEST_SIEVE").ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    let sink = PathBuf::from(std::env::var("LAZYMAIL_TEST_SMTP_DIR").ok()?);
    let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    Some(Env {
        host: host.to_string(),
        port: port.parse().ok()?,
        user: std::env::var("LAZYMAIL_TEST_USER2").ok()?,
        pass: std::env::var("LAZYMAIL_TEST_PASS2").ok()?,
        lda: std::env::var("LAZYMAIL_TEST_LDA")
            .ok()?
            .split_whitespace()
            .map(str::to_string)
            .collect(),
        lda_libs: std::env::var("LAZYMAIL_TEST_LDA_LIBS").ok()?,
        mail: sink.parent()?.join("mail"),
        _turn: turn,
    })
}

#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

// The test servers use a certificate made a minute ago.
fn trust_anything() -> Arc<ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Arc::new(
        ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCert(provider)))
            .with_no_client_auth(),
    )
}

impl Env {
    async fn open(&self, transport: Transport) -> ManageSieve {
        ManageSieve::connect(
            &self.host,
            self.port,
            transport,
            &trust_anything(),
            &self.user,
            &self.pass,
        )
        .await
        .unwrap()
    }

    /// Hands a message to the server's own delivery agent, which runs the active script.
    fn deliver(&self, raw: &str) {
        let mut child = Command::new(&self.lda[0])
            .args(&self.lda[1..])
            .args(["-d", &self.user, "-e", "-f", "someone@example.test"])
            .env("LD_LIBRARY_PATH", &self.lda_libs)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(raw.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "delivery failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The file names in a folder of the user's maildir (flags are in the names).
    fn files(&self, folder: &str) -> Vec<String> {
        let root = self.mail.join(&self.user).join(format!(".{folder}"));
        ["new", "cur"]
            .iter()
            .flat_map(|d| std::fs::read_dir(root.join(d)).into_iter().flatten())
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}

fn mail(subject: &str, body: &str) -> String {
    format!(
        "From: Shop <shop@example.com>\r\nTo: bob@example.test\r\nSubject: {subject}\r\n\
         Message-ID: <{subject}-1@example.com>\r\nDate: Tue, 03 Jan 2023 10:00:00 +0000\r\n\r\n{body}\r\n"
    )
}

fn unique(prefix: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    format!("{prefix}{t}")
}

async fn reset(env: &Env) {
    let mut c = env.open(Transport::Plain).await;
    let _ = c.set_active("").await;
    for s in c.list().await.unwrap() {
        c.delete(&s.name).await.unwrap();
    }
    c.logout().await;
}

fn shop_rule(folder: &str) -> Rule {
    let mut r = Rule::new(
        "shop",
        Conditions {
            from: vec!["shop@example.com".into()],
            subject: vec!["Order".into(), "Invoice".into()],
            account: Some("acct".into()),
            ..Conditions::default()
        },
        vec![
            Action::Label {
                name: "Bills 2026".into(),
            },
            Action::Flag,
            Action::MarkRead,
            Action::Move {
                folder: folder.into(),
            },
        ],
    );
    r.id = "shop1".into();
    r
}

#[tokio::test]
#[ignore]
async fn scripts_are_listed_stored_checked_and_activated() {
    let Some(env) = env() else { return };
    reset(&env).await;
    let mut c = env.open(Transport::Plain).await;
    let caps = c.capabilities().clone();
    assert!(caps.implementation.contains("Pigeonhole"), "{caps:?}");
    for ext in ["fileinto", "imap4flags", "body", "mailbox"] {
        assert!(caps.sieve.iter().any(|e| e == ext), "{ext} in {caps:?}");
    }

    assert!(c.list().await.unwrap().is_empty());
    let script = "require [\"fileinto\"];\r\nif header :contains \"subject\" \"x\" { fileinto \"Junk\"; }\r\n";
    c.check(script).await.unwrap();
    c.put("one", script).await.unwrap();
    c.put("OK", script).await.unwrap();
    c.set_active("one").await.unwrap();
    let list = c.list().await.unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().any(|s| s.name == "one" && s.active));
    assert!(list.iter().any(|s| s.name == "OK" && !s.active));
    assert_eq!(c.get("one").await.unwrap().trim_end(), script.trim_end());

    let bad = c.check("if nonsense {").await.unwrap_err();
    assert!(matches!(bad, Error::Sieve(ref m) if !m.is_empty()), "{bad}");
    assert!(c.get("missing").await.is_err());
    c.set_active("").await.unwrap();
    c.delete("one").await.unwrap();
    c.delete("OK").await.unwrap();
    assert!(c.list().await.unwrap().is_empty());
    c.logout().await;
}

#[tokio::test]
#[ignore]
async fn the_password_goes_only_over_tls_and_a_wrong_one_is_refused() {
    let Some(env) = env() else { return };
    reset(&env).await;
    let c = env.open(Transport::StartTls).await;
    assert!(c.capabilities().sieve.iter().any(|e| e == "fileinto"));
    c.logout().await;

    let wrong = ManageSieve::connect(
        &env.host,
        env.port,
        Transport::StartTls,
        &trust_anything(),
        &env.user,
        "not-the-password",
    )
    .await;
    assert!(matches!(wrong, Err(Error::Sieve(_))));

    // The system's own certificate check refuses the test server's certificate before any
    // password is sent.
    let strict = Arc::new(lazymail_accounts::tls_config());
    let refused = ManageSieve::connect(
        &env.host,
        env.port,
        Transport::StartTls,
        &strict,
        &env.user,
        &env.pass,
    )
    .await;
    assert!(refused.is_err());
}

#[tokio::test]
#[ignore]
async fn a_planned_rule_runs_on_the_server() {
    let Some(env) = env() else { return };
    reset(&env).await;
    let folder = unique("Shop");
    let mut set = RuleSet::default();
    set.save(shop_rule(&folder)).unwrap();

    let p = plan_server(ServerKind::Sieve, "acct", &set, &["shop1".to_string()], &[]);
    assert_eq!(p.rules, ["shop1"]);
    assert!(p.stays.is_empty());
    let script = p.script.clone().unwrap();
    assert!(script.contains("fileinto :create"), "{script}");

    // Planning writes nothing.
    let mut c = env.open(Transport::StartTls).await;
    assert!(c.list().await.unwrap().is_empty());
    let mut written = Written::default();
    apply_sieve(&p, &mut c, &mut written).await.unwrap();
    assert_eq!(written.sieve.as_deref(), Some(script.as_str()));
    let on_server = c.get(SCRIPT_NAME).await.unwrap();
    assert_eq!(
        on_server.replace("\r\n", "\n"),
        script.replace("\r\n", "\n")
    );
    assert!(c
        .list()
        .await
        .unwrap()
        .iter()
        .any(|s| s.active && s.name == SCRIPT_NAME));
    p.commit(&mut set);
    assert_eq!(set.get("shop1").unwrap().on, lazymail_rules::RunOn::Server);

    // The server itself files a matching message, flagged and read, and leaves another alone.
    env.deliver(&mail("Order 1042", "Thanks for your order"));
    let files = env.files(&folder);
    assert_eq!(files.len(), 1, "{files:?}");
    // Flagged, seen, and a letter for the label's keyword.
    let flags = files[0].split(":2,").nth(1).unwrap();
    assert!(
        flags.contains('F') && flags.contains('S') && flags.len() == 3,
        "{files:?}"
    );
    let before = std::fs::read_dir(env.mail.join(&env.user).join("new"))
        .map(|d| d.count())
        .unwrap_or(0);
    env.deliver(&mail("Hello", "Nothing about orders"));
    let after = std::fs::read_dir(env.mail.join(&env.user).join("new"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(after, before + 1);
    assert_eq!(env.files(&folder).len(), 1);

    // The filters on the server are listed as they are.
    let filters = sieve_filters(&mut c).await.unwrap();
    assert_eq!(filters.len(), 1);
    assert!(filters[0].ours && filters[0].enabled);
    assert!(filters[0].detail.contains("shop@example.com"));

    // Taking the rule off the server removes the script.
    set.mark_on_computer(&["shop1".to_string()]);
    let none = plan_server(ServerKind::Sieve, "acct", &set, &[], &[]);
    assert!(none.rules.is_empty());
    apply_sieve(&none, &mut c, &mut written).await.unwrap();
    assert!(c.list().await.unwrap().is_empty());
    assert_eq!(written.sieve, None);
    c.logout().await;
    reset(&env).await;
}

#[tokio::test]
#[ignore]
async fn a_script_that_is_not_alazys_is_never_replaced() {
    let Some(env) = env() else { return };
    reset(&env).await;
    let mut c = env.open(Transport::Plain).await;
    let theirs = "require [\"fileinto\"];\r\nfileinto \"Archive\";\r\n";
    c.put("mine", theirs).await.unwrap();
    c.set_active("mine").await.unwrap();

    let mut set = RuleSet::default();
    set.save(shop_rule("Receipts")).unwrap();
    let p = plan_server(ServerKind::Sieve, "acct", &set, &["shop1".to_string()], &[]);
    let err = apply_sieve(&p, &mut c, &mut Written::default())
        .await
        .unwrap_err();
    assert!(
        matches!(err, Error::OtherScriptActive(ref n) if n == "mine"),
        "{err}"
    );
    assert_eq!(c.get("mine").await.unwrap(), theirs);
    assert!(c
        .list()
        .await
        .unwrap()
        .iter()
        .all(|s| s.name != SCRIPT_NAME));

    // Their filters can be read, and are not Alazy's.
    let filters = sieve_filters(&mut c).await.unwrap();
    assert_eq!(filters.len(), 1);
    assert!(!filters[0].ours && filters[0].enabled);
    c.logout().await;
    reset(&env).await;
}

#[tokio::test]
#[ignore]
async fn alazys_script_is_not_replaced_after_it_was_edited_on_the_server() {
    let Some(env) = env() else { return };
    reset(&env).await;
    let mut c = env.open(Transport::StartTls).await;
    let mut set = RuleSet::default();
    set.save(shop_rule("Receipts")).unwrap();
    let p = plan_server(ServerKind::Sieve, "acct", &set, &["shop1".to_string()], &[]);
    let mut written = Written::default();
    apply_sieve(&p, &mut c, &mut written).await.unwrap();

    // The person adds a line of their own in the provider's editor.
    let edited = format!("{}# my own note\r\n", c.get(SCRIPT_NAME).await.unwrap());
    c.put(SCRIPT_NAME, &edited).await.unwrap();
    let err = apply_sieve(&p, &mut c, &mut written).await.unwrap_err();
    assert!(matches!(err, Error::ScriptChanged(_)), "{err}");
    assert_eq!(c.get(SCRIPT_NAME).await.unwrap(), edited);

    c.logout().await;
    reset(&env).await;
}

#[tokio::test]
#[ignore]
async fn a_server_that_offers_managesieve_is_told_from_one_that_does_not() {
    let Some(env) = env() else { return };
    let caps = ManageSieve::probe(&env.host, env.port).await.unwrap();
    assert!(caps.sieve.iter().any(|e| e == "fileinto"));
    assert!(caps.starttls);

    // The IMAP port answers, but not like ManageSieve.
    let imap = std::env::var("LAZYMAIL_TEST_IMAP").unwrap();
    let port: u16 = imap.rsplit_once(':').unwrap().1.parse().unwrap();
    assert!(ManageSieve::probe(&env.host, port).await.is_none());
    // And nothing at all answers on a closed port.
    assert!(ManageSieve::probe("127.0.0.1", 9).await.is_none());
}
