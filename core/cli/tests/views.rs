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

fn out(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

#[test]
fn clean_html_cleans_what_is_piped_in() {
    let dir = tempfile::tempdir().unwrap();
    let html = "<style>p{color:red}</style><p onclick=x>a</p><script>alert(1)</script>\
                <img src=\"http://t.example/p.gif\">";
    let o = lazymail(dir.path(), &["clean-html"], html);
    assert!(o.status.success());
    let text = out(&o);
    assert!(text.starts_with("remote images left out: 1\n"), "{text}");
    assert!(text.contains("<p>a</p>"), "{text}");
    assert!(
        !text.contains("script") && !text.contains("style"),
        "{text}"
    );
}

#[test]
fn an_account_lists_its_views_threads_and_html() {
    let dir = tempfile::tempdir().unwrap();
    let o = lazymail(
        dir.path(),
        &["account", "add", "me@example.test", "--provider", "local"],
        "",
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let id = out(&o).lines().next().unwrap().to_string();

    let views = out(&lazymail(dir.path(), &["ls", &id], ""));
    assert!(views.contains("Inbox"), "{views}");
    assert!(views.contains("inbox"), "{views}");
    for args in [
        vec!["ls", id.as_str(), "inbox"],
        vec!["ls", id.as_str(), "label:Receipts"],
        vec!["threads", id.as_str()],
        vec!["all-threads"],
        vec!["all-threads", "sent", "--limit", "5", "--offset", "1"],
        vec!["thread", id.as_str(), "1"],
        vec!["thread", id.as_str(), "1", "inbox"],
        vec!["thread-copies", id.as_str(), "1", "inbox"],
    ] {
        let o = lazymail(dir.path(), &args, "");
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert_eq!(out(&o), "", "{args:?}");
    }
    let o = lazymail(dir.path(), &["html", &id, "1"], "");
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("message"));
    let o = lazymail(dir.path(), &["html", &id, "1", "--images"], "");
    assert!(!o.status.success());
    let o = lazymail(dir.path(), &["image-addresses", &id, "1"], "");
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("message"));
    let o = lazymail(dir.path(), &["quote-html", &id, "1"], "");
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("message"));
}

#[cfg(feature = "dev-fixture")]
#[test]
fn a_seeded_message_lists_its_images_and_not_its_pixel() {
    let dir = tempfile::tempdir().unwrap();
    let o = lazymail(
        dir.path(),
        &["account", "add", "me@demo.test", "--provider", "local"],
        "",
    );
    let id = out(&o).lines().next().unwrap().to_string();
    let o = lazymail(dir.path(), &["automation", "seed", &id, "10"], "");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    // The second message the demo makes is HTML with a banner, a background and a 1x1 pixel.
    let o = lazymail(dir.path(), &["image-addresses", &id, "2"], "");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = out(&o);
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.lines().all(|a| a.starts_with("https://")), "{text}");
    assert!(!text.contains("open-"), "{text}");
    let o = lazymail(dir.path(), &["html", &id, "2", "--images"], "");
    let text = out(&o);
    assert!(text.contains("remote images allowed: 2\n"), "{text}");
    assert!(text.contains("trackers removed: 1\n"), "{text}");
    assert!(!text.contains("open-"), "{text}");
}
