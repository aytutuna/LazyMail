use std::process::{Command, Output};

fn lazymail(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lazymail"))
        .arg("--dir")
        .arg(dir)
        .args(args)
        .output()
        .unwrap()
}

fn say(out: &Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[test]
fn the_power_state_and_an_empty_log_print() {
    let dir = tempfile::tempdir().unwrap();
    let power = say(&lazymail(dir.path(), &["automation", "power"]));
    assert!(
        ["Battery", "Mains", "Unknown"].contains(&power.trim()),
        "{power}"
    );
    assert_eq!(
        say(&lazymail(dir.path(), &["automation", "log"])).trim(),
        ""
    );
}

#[cfg(feature = "dev-fixture")]
#[test]
fn a_demo_account_goes_through_a_pass_and_an_estimate() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    say(&lazymail(
        d,
        &[
            "account",
            "add",
            "me@demo.test",
            "--provider",
            "local",
            "--name",
            "Me",
        ],
    ));
    let list = say(&lazymail(d, &["account", "list"]));
    let id = list.split_whitespace().next().unwrap().to_string();
    assert!(say(&lazymail(d, &["automation", "seed", &id, "60"])).contains("60 message(s)"));
    say(&lazymail(d, &["ai", "task", "organize", "fixture-local"]));
    say(&lazymail(d, &["organize", &id, "look"]));
    let pass = say(&lazymail(d, &["automation", "pass", &id]));
    assert!(
        pass.contains("rules:") && pass.contains("proposals:"),
        "{pass}"
    );
    let estimate = say(&lazymail(d, &["organize", &id, "estimate"]));
    assert!(estimate.contains("this computer"), "{estimate}");
    say(&lazymail(d, &["automation", "proposals", "off"]));
    assert_eq!(
        say(&lazymail(d, &["automation", "proposals"])).trim(),
        "false"
    );
}
