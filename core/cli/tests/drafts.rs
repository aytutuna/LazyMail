use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn lazymail(dir: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lazymail"))
        .arg("--dir")
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

#[test]
fn drafts_save_list_replace_and_remove_on_an_account_with_no_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let added = ok(&lazymail(
        dir.path(),
        &["account", "add", "me@example.test", "--provider", "local"],
        "",
    ));
    let id = added.lines().next().unwrap();

    let saved = ok(&lazymail(
        dir.path(),
        &[
            "drafts",
            "save",
            id,
            "--to",
            "bob@example.test",
            "--subject",
            "Plan",
        ],
        "first words",
    ));
    let (draft, copy) = saved.trim().split_once(' ').unwrap();
    let listed = ok(&lazymail(dir.path(), &["drafts", "list", id], ""));
    assert!(listed.contains(copy) && listed.contains("Plan"), "{listed}");

    let again = ok(&lazymail(
        dir.path(),
        &[
            "drafts",
            "save",
            id,
            "--draft",
            draft,
            "--replaces",
            copy,
            "--to",
            "bob@example.test",
            "--subject",
            "Plan B",
        ],
        "more words",
    ));
    let (same, next) = again.trim().split_once(' ').unwrap();
    assert_eq!(same, draft);
    let listed = ok(&lazymail(dir.path(), &["drafts", "list", id], ""));
    assert_eq!(listed.lines().count(), 1, "{listed}");
    assert!(
        listed.contains(next) && listed.contains("Plan B"),
        "{listed}"
    );

    ok(&lazymail(dir.path(), &["drafts", "remove", id, next], ""));
    let listed = ok(&lazymail(dir.path(), &["drafts", "list", id], ""));
    assert!(listed.is_empty(), "{listed}");
}
