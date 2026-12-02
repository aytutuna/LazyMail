use std::path::Path;
use std::process::{Command, Output};

fn lazymail(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lazymail"))
        .arg("--dir")
        .arg(dir)
        .args(args)
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

#[test]
fn every_action_answers_on_an_account_with_no_mail_server() {
    let dir = tempfile::tempdir().unwrap();
    let o = lazymail(
        dir.path(),
        &["account", "add", "me@example.test", "--provider", "local"],
    );
    assert!(o.status.success(), "{}", err(&o));
    let id = out(&o).lines().next().unwrap().to_string();
    let act = |args: &[&str]| {
        let mut all = vec!["act"];
        all.extend_from_slice(args);
        all.insert(2, &id);
        lazymail(dir.path(), &all)
    };

    let o = act(&["undo-last"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(out(&o), "nothing to undo\n");
    let o = act(&["undo-list"]);
    assert!(o.status.success() && out(&o).is_empty(), "{}", err(&o));

    for (args, said) in [
        (vec!["trash", "1"], "Trash"),
        (vec!["folder-rename", "inbox", "Mail"], "Inbox"),
        (vec!["folder-delete", "label:Receipts"], "label"),
        (vec!["empty", "Trash"], "no folder"),
        (vec!["undo", "7"], "undo entry"),
    ] {
        let o = act(&args);
        assert!(!o.status.success(), "{args:?}: {}", out(&o));
        assert!(err(&o).contains(said), "{args:?}: {}", err(&o));
    }

    // A build with the test fixture treats this account as the demo account and handles these
    // itself; either way each call answers instead of failing in the core. The fixture shows in
    // the engine list, since a workspace test run gives the binary the fixture without giving it
    // to this crate.
    let fixture = out(&lazymail(dir.path(), &["ai", "engines"])).contains("fixture-local");
    for args in [
        vec!["delete-forever", "1"],
        vec!["archive", "1"],
        vec!["label", "1", "Receipts"],
        vec!["folder-new", "Receipts"],
    ] {
        let o = act(&args);
        assert_ne!(o.status.code(), Some(101), "{args:?}");
        if !fixture && args[0] != "delete-forever" {
            assert!(err(&o).contains("no mail server"), "{args:?}: {}", err(&o));
        }
    }
}
