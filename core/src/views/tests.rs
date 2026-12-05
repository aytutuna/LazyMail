use lazymail_accounts::{Account, Provider};
use lazymail_store::{Flags, NewMessage, SyncState};
use lazymail_sync::system_clock;

use super::*;
use crate::callbacks::{TokenFailure, TokenProvider, TokenResource};
use crate::{Core, CoreEvent, DevKey};

struct NoTokens;

impl TokenProvider for NoTokens {
    fn access_token(&self, _: String, _: String, _: TokenResource) -> Result<String, TokenFailure> {
        Err(TokenFailure::InteractionRequired)
    }
}

/// A core with one account of this provider and no mail server behind it.
fn core_with(provider: Provider) -> (tempfile::TempDir, Core) {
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
    add_account(&core, "a1", "me@example.com", provider);
    (dir, core)
}

fn add_account(core: &Core, id: &str, address: &str, provider: Provider) {
    let account_dir = core.shared.dir.join("accounts").join(id);
    std::fs::create_dir_all(&account_dir).unwrap();
    let acc = core
        .shared
        .make_account(
            &account_dir,
            Account::new(id, provider, address, "Me"),
            None,
            None,
        )
        .unwrap();
    core.shared.accounts.lock().unwrap().push(acc);
}

struct Mail {
    id: &'static str,
    reply_to: Option<&'static str>,
    from: (&'static str, &'static str),
    date: i64,
    seen: bool,
    labels: &'static [&'static str],
}

fn mail(id: &'static str, date: i64, seen: bool) -> Mail {
    Mail {
        id,
        reply_to: None,
        from: ("Ann", "ann@example.com"),
        date,
        seen,
        labels: &[],
    }
}

fn put(core: &Core, folder: i64, m: Mail) -> i64 {
    put_in(core, "a1", folder, m)
}

fn put_in(core: &Core, account: &str, folder: i64, m: Mail) -> i64 {
    let acc = core.shared.account(account).unwrap();
    let store = acc.store.lock().unwrap();
    store
        .insert_message(&NewMessage {
            folder_id: folder,
            message_id: Some(m.id.into()),
            in_reply_to: m.reply_to.map(Into::into),
            subject: format!("about {}", m.id),
            from_name: m.from.0.into(),
            from_addr: m.from.1.into(),
            date: m.date,
            flags: Flags {
                seen: m.seen,
                ..Flags::default()
            },
            labels: m.labels.iter().map(|l| l.to_string()).collect(),
            body_text: Some("text".into()),
            ..NewMessage::default()
        })
        .unwrap()
}

fn folder(core: &Core, name: &str, role: &str) -> i64 {
    folder_in(core, "a1", name, role)
}

fn folder_in(core: &Core, account: &str, name: &str, role: &str) -> i64 {
    let acc = core.shared.account(account).unwrap();
    let store = acc.store.lock().unwrap();
    store.upsert_folder(name, Some(role)).unwrap().id
}

fn read(core: &Core, id: i64) {
    let acc = core.shared.account("a1").unwrap();
    let store = acc.store.lock().unwrap();
    let seen = Flags {
        seen: true,
        ..Flags::default()
    };
    store.set_flags(id, seen).unwrap();
}

fn row<'a>(views: &'a [ViewInfo], name: &str) -> &'a ViewInfo {
    views.iter().find(|v| v.name == name).unwrap()
}

fn counts(v: &ViewInfo) -> (u32, u32) {
    (v.total, v.unread)
}

#[test]
fn a_gmail_account_lists_its_inbox_and_labels_though_it_has_no_folder_for_them() {
    let (_dir, core) = core_with(Provider::Gmail);
    let all = folder(&core, "[Gmail]/All Mail", "all");
    let spam = folder(&core, "[Gmail]/Spam", "junk");
    let trash = folder(&core, "[Gmail]/Trash", "trash");
    let first = put(
        &core,
        all,
        Mail {
            labels: &["\\Inbox", "Receipts"],
            ..mail("<1>", 10, false)
        },
    );
    put(
        &core,
        all,
        Mail {
            labels: &["\\Inbox"],
            ..mail("<2>", 20, true)
        },
    );
    // My reply to the first one carries only \Sent.
    put(
        &core,
        all,
        Mail {
            reply_to: Some("<1>"),
            from: ("Me", "me@example.com"),
            labels: &["\\Sent"],
            ..mail("<3>", 30, true)
        },
    );
    put(
        &core,
        all,
        Mail {
            labels: &["Receipts"],
            ..mail("<4>", 40, false)
        },
    );
    put(&core, spam, mail("<5>", 50, false));
    put(
        &core,
        trash,
        Mail {
            labels: &["Receipts"],
            ..mail("<6>", 60, false)
        },
    );

    let views = core.views("a1".into()).unwrap();
    let names: Vec<_> = views.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(
        names,
        ["Inbox", "Sent", "Receipts", "All Mail", "Spam", "Trash"]
    );
    assert_eq!(views[0].view, MailView::Inbox);
    assert_eq!(counts(&views[0]), (2, 1));
    assert_eq!(row(&views, "Sent").role.as_deref(), Some("sent"));
    // Mail in Trash is not under a label.
    let receipts = row(&views, "Receipts");
    assert_eq!(
        receipts.view,
        MailView::Label {
            name: "Receipts".into()
        }
    );
    assert_eq!(counts(receipts), (2, 2));
    assert_eq!(counts(row(&views, "All Mail")), (4, 2));
    assert_eq!(row(&views, "Trash").total, 1);

    let inbox = core.messages("a1".into(), MailView::Inbox, 0, 0).unwrap();
    let subjects: Vec<_> = inbox.iter().map(|m| m.subject.as_str()).collect();
    assert_eq!(subjects, ["about <2>", "about <1>"]);
    let label = MailView::Label {
        name: "Receipts".into(),
    };
    assert_eq!(core.messages("a1".into(), label, 0, 0).unwrap().len(), 2);

    // A conversation is counted over its messages in the view, and opens whole.
    let in_all = core
        .threads("a1".into(), MailView::Folder { id: all }, 0, 0)
        .unwrap();
    let reply = in_all
        .iter()
        .find(|t| t.newest.subject == "about <3>")
        .unwrap();
    assert_eq!((reply.messages, reply.unread), (2, 1));
    let who: Vec<_> = reply.participants.iter().map(|p| p.addr.as_str()).collect();
    assert_eq!(who, ["ann@example.com", "me@example.com"]);
    assert_eq!(
        core.threads("a1".into(), MailView::Inbox, 0, 0)
            .unwrap()
            .len(),
        2
    );
    let opened = core.thread_messages("a1".into(), reply.thread_id).unwrap();
    assert_eq!(opened.len(), 2);
    assert_eq!(opened[0].id, first);

    // Reading the unread one changes the counts at once.
    read(&core, first);
    let views = core.views("a1".into()).unwrap();
    assert_eq!(counts(&views[0]), (2, 0));
    assert_eq!(row(&views, "Receipts").unread, 1);
}

#[test]
fn folders_of_other_servers_and_their_conversations() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let inbox = folder(&core, "INBOX", "inbox");
    let sent = folder(&core, "Sent", "sent");
    let archive = folder(&core, "Archive", "archive");
    put(&core, inbox, mail("<a>", 10, true));
    put(
        &core,
        inbox,
        Mail {
            reply_to: Some("<a>"),
            ..mail("<b>", 20, false)
        },
    );
    put(
        &core,
        sent,
        Mail {
            reply_to: Some("<b>"),
            from: ("Me", "me@example.com"),
            ..mail("<c>", 30, true)
        },
    );
    put(&core, archive, mail("<d>", 5, false));
    put(&core, inbox, mail("<e>", 40, false));

    let views = core.views("a1".into()).unwrap();
    let names: Vec<_> = views.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["Inbox", "Sent", "Archive"]);
    assert_eq!(counts(&views[0]), (3, 2));

    let folders = core.folders("a1".into()).unwrap();
    let shown: Vec<_> = folders
        .iter()
        .map(|f| (f.name.as_str(), f.total, f.unread))
        .collect();
    assert_eq!(shown, [("Archive", 1, 1), ("INBOX", 3, 2), ("Sent", 1, 0)]);

    let threads = core.threads("a1".into(), MailView::Inbox, 0, 0).unwrap();
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].newest.subject, "about <e>");
    assert_eq!((threads[1].messages, threads[1].unread), (2, 1));
    // The reply in Sent belongs to the conversation but not to the Inbox's count.
    let whole = core
        .thread_messages("a1".into(), threads[1].thread_id)
        .unwrap();
    assert_eq!(whole.len(), 3);
    // What the Inbox list holds of it is two; the reading pane shows all three.
    let held = core
        .view_thread_messages("a1".into(), MailView::Inbox, threads[1].thread_id)
        .unwrap();
    assert_eq!(held.len(), 2);

    let page = core.threads("a1".into(), MailView::Inbox, 1, 1).unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].thread_id, threads[1].thread_id);
    assert!(core
        .threads("a1".into(), MailView::Inbox, 2, 5)
        .unwrap()
        .is_empty());

    let in_sent = core
        .messages("a1".into(), MailView::Folder { id: sent }, 0, 10)
        .unwrap();
    assert_eq!(in_sent.len(), 1);
    assert_eq!(in_sent[0].folder_id, sent);
}

#[test]
fn a_message_without_html_has_only_its_text() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let inbox = folder(&core, "INBOX", "inbox");
    let id = put(&core, inbox, mail("<a>", 10, true));
    let m = core.message_html("a1".into(), id, false, false).unwrap();
    assert_eq!(m.text, "text");
    assert_eq!(m.remote_images, 0);
    assert!(m.html.unwrap().contains("white-space:pre-wrap"));
    assert!(m.links.is_empty());
}

#[test]
fn a_conversation_opens_without_its_deleted_and_spam_mail_and_without_second_copies() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let inbox = folder(&core, "INBOX", "inbox");
    let sent = folder(&core, "Sent", "sent");
    let trash = folder(&core, "Trash", "trash");
    let junk = folder(&core, "Junk", "junk");
    let root = put(&core, inbox, mail("<a>", 10, true));
    // A copy to myself sits in both folders.
    put(
        &core,
        sent,
        Mail {
            reply_to: Some("<a>"),
            from: ("Me", "me@example.com"),
            ..mail("<b>", 20, true)
        },
    );
    put(
        &core,
        inbox,
        Mail {
            reply_to: Some("<a>"),
            from: ("Me", "me@example.com"),
            ..mail("<b>", 20, true)
        },
    );
    put(
        &core,
        trash,
        Mail {
            reply_to: Some("<a>"),
            ..mail("<c>", 30, true)
        },
    );
    put(
        &core,
        junk,
        Mail {
            reply_to: Some("<a>"),
            ..mail("<d>", 40, true)
        },
    );
    let thread = core.threads("a1".into(), MailView::Inbox, 0, 0).unwrap()[0].thread_id;
    let opened = core.thread_messages("a1".into(), thread).unwrap();
    let subjects: Vec<_> = opened.iter().map(|m| m.subject.as_str()).collect();
    assert_eq!(subjects, ["about <a>", "about <b>"]);
    assert_eq!(opened[0].id, root);

    // A conversation that is only deleted mail still opens.
    put(&core, trash, mail("<e>", 50, true));
    let only = core
        .threads("a1".into(), MailView::Folder { id: trash }, 0, 0)
        .unwrap();
    let lone = only
        .iter()
        .find(|t| t.newest.subject == "about <e>")
        .unwrap();
    assert_eq!(
        core.thread_messages("a1".into(), lone.thread_id)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn an_action_reaches_every_copy_a_view_holds_while_the_display_lists_one() {
    let (_dir, core) = core_with(Provider::Other);
    let inbox = folder(&core, "INBOX", "inbox");
    let one = put(&core, inbox, mail("<a>", 10, true));
    let two = put(&core, inbox, mail("<a>", 10, true));
    let thread = core.threads("a1".into(), MailView::Inbox, 0, 0).unwrap()[0].thread_id;
    let shown = core
        .view_thread_messages("a1".into(), MailView::Inbox, thread)
        .unwrap();
    assert_eq!(shown.len(), 1);
    let copies: Vec<i64> = core
        .view_thread_copies("a1".into(), MailView::Inbox, thread)
        .unwrap()
        .iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(copies, [one, two]);
}

#[test]
fn a_view_holds_the_messages_of_a_conversation_that_are_in_it() {
    let (_dir, core) = core_with(Provider::Other);
    let inbox = folder(&core, "INBOX", "inbox");
    let trash = folder(&core, "Trash", "trash");
    let junk = folder(&core, "Junk", "junk");
    let first = put(&core, inbox, mail("<a>", 10, true));
    let kept = |id| MailView::Folder { id };
    let reply = |id, date| Mail {
        reply_to: Some("<a>"),
        ..mail(id, date, true)
    };
    let second = put(&core, trash, reply("<b>", 20));
    let third = put(&core, junk, reply("<c>", 30));
    let thread = core.threads("a1".into(), MailView::Inbox, 0, 0).unwrap()[0].thread_id;
    let ids = |view: MailView| -> Vec<i64> {
        core.view_thread_messages("a1".into(), view, thread)
            .unwrap()
            .iter()
            .map(|m| m.id)
            .collect()
    };

    // The conversation opened from the Trash is the deleted message, not the one kept.
    assert_eq!(ids(MailView::Inbox), [first]);
    assert_eq!(ids(kept(trash)), [second]);
    assert_eq!(ids(kept(junk)), [third]);
    let shown = core.thread_messages("a1".into(), thread).unwrap();
    assert_eq!(shown.iter().map(|m| m.id).collect::<Vec<_>>(), [first]);

    // A copy kept in two folders of the view is listed once, and another conversation is not.
    let again = put(&core, trash, reply("<b>", 20));
    put(&core, trash, mail("<z>", 40, true));
    assert_eq!(ids(kept(trash)), [second]);
    assert_ne!(second, again);
}

#[test]
fn an_email_with_only_html_gets_its_text_from_it() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let inbox = folder(&core, "INBOX", "inbox");
    let id = {
        let acc = core.shared.account("a1").unwrap();
        let store = acc.store.lock().unwrap();
        store
            .insert_message(&NewMessage {
                folder_id: inbox,
                message_id: Some("<h>".into()),
                subject: "news".into(),
                from_addr: "ann@example.com".into(),
                date: 10,
                body_html: Some(
                    "<style>p{color:red}</style><h1>Hello &amp; welcome</h1><p>First<br>second</p>\
                     <script>alert(1)</script><p>Last</p>"
                        .into(),
                ),
                ..NewMessage::default()
            })
            .unwrap()
    };
    let m = core.message_html("a1".into(), id, false, false).unwrap();
    assert_eq!(m.text, "Hello & welcome\nFirst\nsecond\nLast");
    assert!(m.html.is_some());

    // A text part that came with the email is shown as it is.
    let both = {
        let acc = core.shared.account("a1").unwrap();
        let store = acc.store.lock().unwrap();
        store
            .insert_message(&NewMessage {
                folder_id: inbox,
                message_id: Some("<i>".into()),
                subject: "both".into(),
                from_addr: "ann@example.com".into(),
                date: 20,
                body_text: Some("plain words".into()),
                body_html: Some("<p>html words</p>".into()),
                ..NewMessage::default()
            })
            .unwrap()
    };
    assert_eq!(
        core.message_html("a1".into(), both, false, false)
            .unwrap()
            .text,
        "plain words"
    );
}

fn body(core: &Core, account: &str, folder: i64, id: &str, html: &str) -> i64 {
    let acc = core.shared.account(account).unwrap();
    let store = acc.store.lock().unwrap();
    store
        .insert_message(&NewMessage {
            folder_id: folder,
            message_id: Some(id.into()),
            subject: id.into(),
            from_addr: "ann@example.com".into(),
            date: 10,
            body_html: Some(html.into()),
            ..NewMessage::default()
        })
        .unwrap()
}

#[test]
fn links_leave_the_shown_html_and_stay_in_the_list() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let inbox = folder(&core, "INBOX", "inbox");
    let id = body(
        &core,
        "a1",
        inbox,
        "<l>",
        "<p style=\"color:#222\"><a href=\"http://evil.example/x\">https://bank.example</a> \
         <a href=\"https://news.example/\">news</a></p>",
    );
    let m = core.message_html("a1".into(), id, false, false).unwrap();
    let html = m.html.unwrap();
    assert!(
        !html.contains("evil.example") && !html.contains("news.example"),
        "{html}"
    );
    assert!(
        html.contains("href=\"https://mail.alazy.invalid/l/0\""),
        "{html}"
    );
    assert!(
        html.contains("href=\"https://mail.alazy.invalid/l/1\""),
        "{html}"
    );
    assert!(m.own_colours);
    assert_eq!(m.links.len(), 2);
    assert_eq!(m.links[0].url, "http://evil.example/x");
    assert!(m.links[0].mismatch);
    assert!(!m.links[1].mismatch);
}

#[test]
fn a_quote_keeps_the_real_links_and_cannot_cover_the_page() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let inbox = folder(&core, "INBOX", "inbox");
    let id = body(
        &core,
        "a1",
        inbox,
        "<q>",
        "<style>p { color: red }</style><div style=\"position:fixed;z-index:9;margin-left:-50px;transform:scale(3)\">\
         <a href=\"https://a.example/x\">a</a></div><img src=\"http://t.example/p.gif\">",
    );
    let q = core.quote_html("a1".into(), id).unwrap().unwrap();
    assert!(q.contains("href=\"https://a.example/x\""), "{q}");
    for bad in [
        "<style",
        "fixed",
        "z-index",
        "margin-left",
        "transform",
        "t.example",
    ] {
        assert!(!q.contains(bad), "{bad} in {q}");
    }
    let text_only = put(&core, inbox, mail("<t>", 5, true));
    assert_eq!(core.quote_html("a1".into(), text_only).unwrap(), None);
}

#[test]
fn the_unified_list_merges_accounts_by_date_with_one_offset_and_limit() {
    let (_dir, core) = core_with(Provider::Fastmail);
    add_account(&core, "a2", "you@example.com", Provider::Fastmail);
    let (in1, in2) = (
        folder(&core, "INBOX", "inbox"),
        folder_in(&core, "a2", "INBOX", "inbox"),
    );
    // Dates 1 to 12: the second account holds the even ones and the three newest.
    let ids = [
        "<m1>", "<m2>", "<m3>", "<m4>", "<m5>", "<m6>", "<m7>", "<m8>", "<m9>", "<m10>", "<m11>",
        "<m12>",
    ];
    for (n, id) in ids.iter().enumerate() {
        let date = n as i64 + 1;
        let second = date % 2 == 0 || date > 9;
        if second {
            put_in(&core, "a2", in2, mail(id, date, false));
        } else {
            put(&core, in1, mail(id, date, false));
        }
    }
    // A conversation counts at its newest message.
    put(
        &core,
        in1,
        Mail {
            reply_to: Some("<m1>"),
            ..mail("<m1b>", 8, true)
        },
    );

    let subjects = |offset, limit| -> Vec<(String, String)> {
        core.all_threads("inbox".into(), offset, limit)
            .unwrap()
            .into_iter()
            .map(|t| (t.account_id, t.thread.newest.subject))
            .collect()
    };
    let all = subjects(0, 50);
    let dates: Vec<_> = core
        .all_threads("inbox".into(), 0, 50)
        .unwrap()
        .iter()
        .map(|t| t.thread.newest.date)
        .collect();
    assert_eq!(dates, [12, 11, 10, 9, 8, 8, 7, 6, 5, 4, 3, 2], "{all:?}");
    assert_eq!(all.iter().filter(|(a, _)| a == "a2").count(), 7);
    for (offset, limit) in [(0, 5), (5, 5), (10, 5), (3, 4), (11, 5), (12, 5)] {
        let page = subjects(offset, limit);
        let want: Vec<_> = all
            .iter()
            .skip(offset as usize)
            .take(limit as usize)
            .cloned()
            .collect();
        assert_eq!(page, want, "offset {offset} limit {limit}");
    }
    assert_eq!(subjects(5, 5).len(), 5);
    assert!(subjects(12, 5).is_empty());
    // An account without a view of the role adds nothing.
    assert!(core.all_threads("sent".into(), 0, 10).unwrap().is_empty());
}

#[test]
fn web_images_come_back_only_when_allowed() {
    let (_dir, core) = core_with(Provider::Other);
    let inbox = folder(&core, "INBOX", "inbox");
    let id = body(
        &core,
        "a1",
        inbox,
        "<w>",
        "<p>hi</p><img src=\"https://cdn.example/a.png\"><script src=\"https://cdn.example/s.js\"></script>\
         <table><tr><td background=\"https://img.example:8080/b.png\">x</td></tr></table>\
         <img src=\"https://t.example/o.gif\" width=\"1\" height=\"1\"><img src=\"http://printer/p.png\">",
    );
    let shut = core.message_html("a1".into(), id, false, false).unwrap();
    let open = core.message_html("a1".into(), id, true, false).unwrap();
    assert!(!shut.html.as_deref().unwrap().contains("example"));
    let html = open.html.unwrap();
    assert!(html.contains("src=\"https://cdn.example/a.png\""), "{html}");
    assert!(
        html.contains("background=\"https://img.example:8080/b.png\""),
        "{html}"
    );
    assert!(!html.contains("script"), "{html}");
    assert_eq!((shut.remote_images, open.remote_images), (2, 2));
    assert_eq!((shut.trackers, open.trackers), (1, 1));
    let listed = [
        "https://cdn.example/a.png",
        "https://img.example:8080/b.png",
    ];
    assert_eq!(shut.image_addresses, listed);
    assert_eq!(open.image_addresses, listed);
    assert_eq!(
        core.message_image_addresses("a1".into(), id, false)
            .unwrap(),
        listed
    );
    let plain = body(&core, "a1", inbox, "<x>", "<p>no pictures</p>");
    assert!(core
        .message_image_addresses("a1".into(), plain, false)
        .unwrap()
        .is_empty());
    assert!(core
        .message_image_addresses("a1".into(), 9999, false)
        .is_err());
}

#[test]
fn a_persons_own_trash_folder_does_not_stand_in_for_the_real_one() {
    let (_dir, core) = core_with(Provider::Other);
    let own = folder(&core, "Clients/Trash", "trash");
    let real = folder(&core, "Trash", "trash");
    let acc = core.shared.account("a1").unwrap();
    assert_eq!(
        acc.store
            .lock()
            .unwrap()
            .role_folder("trash")
            .unwrap()
            .unwrap()
            .id,
        real
    );
    let view = core.role_view("a1".into(), "trash".into()).unwrap();
    assert!(matches!(view, Some(MailView::Folder { id }) if id == real));
    assert_ne!(own, real);
}

#[test]
fn one_view_counts_its_unread_mail_alone() {
    let (_dir, core) = core_with(Provider::Other);
    let trash = folder(&core, "Trash", "trash");
    let inbox = folder(&core, "INBOX", "inbox");
    let a = put(&core, trash, mail("a", 10, false));
    put(&core, trash, mail("b", 20, false));
    put(&core, trash, mail("c", 30, true));
    put(&core, inbox, mail("d", 40, false));
    let unread = |view| core.view_unread("a1".into(), view).unwrap();
    assert_eq!(unread(MailView::Folder { id: trash }), 2);
    assert_eq!(unread(MailView::Inbox), 1);
    read(&core, a);
    assert_eq!(unread(MailView::Folder { id: trash }), 1);
    let listed = core.views("a1".into()).unwrap();
    assert_eq!(row(&listed, "Trash").unread, 1);
}

#[test]
fn the_folder_list_is_ordered_like_the_views_and_counts_nothing() {
    let (_dir, core) = core_with(Provider::Gmail);
    let inbox = folder(&core, "INBOX", "inbox");
    folder(&core, "[Gmail]/Trash", "trash");
    folder(&core, "[Gmail]/Sent Mail", "sent");
    folder(&core, "Clients", "");
    put(&core, inbox, mail("a", 10, false));
    let list = core.folder_list("a1".into()).unwrap();
    let names: Vec<_> = list.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["INBOX", "Sent Mail", "Clients", "Trash"]);
    assert!(list.iter().all(|f| f.unread == 0 && f.total == 0));
    let views = core.views("a1".into()).unwrap();
    let in_views: Vec<_> = views
        .iter()
        .filter(|v| matches!(v.view, MailView::Folder { .. }))
        .map(|v| v.name.as_str())
        .collect();
    assert_eq!(&names[1..], in_views);
}

#[test]
fn a_folder_the_server_flagged_comes_before_one_only_named_like_it() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let acc = core.shared.account("a1").unwrap();
    {
        let store = acc.store.lock().unwrap();
        store
            .upsert_folder("Archive/Drafts", Some("drafts"))
            .unwrap();
        let real = store.upsert_folder("Zeta", Some("drafts")).unwrap();
        store.set_special_use(real.id, true).unwrap();
    }
    let Some(MailView::Folder { id }) = role_view(&acc, "drafts").unwrap() else {
        panic!("no Drafts view");
    };
    let name = acc.store.lock().unwrap().folder(id).unwrap().unwrap().name;
    assert_eq!(name, "Zeta");
}

struct Tap(std::sync::mpsc::Sender<CoreEvent>);

impl crate::callbacks::EventListener for Tap {
    fn on_event(&self, event: CoreEvent) {
        let _ = self.0.send(event);
    }
}

fn new_mail_counts(core: &Core) -> std::sync::mpsc::Receiver<CoreEvent> {
    let (tx, rx) = std::sync::mpsc::channel();
    core.set_listener(Some(Box::new(Tap(tx))));
    rx
}

fn announced(rx: &std::sync::mpsc::Receiver<CoreEvent>) -> Option<u32> {
    match rx.recv_timeout(std::time::Duration::from_millis(300)) {
        Ok(CoreEvent::NewMail { count, .. }) => Some(count),
        _ => None,
    }
}

/// What the sync does when a folder's first download is complete.
fn finish_download(core: &Core, folder: i64) {
    let acc = core.shared.account("a1").unwrap();
    acc.store
        .lock()
        .unwrap()
        .set_sync_state(
            folder,
            &SyncState {
                uidvalidity: Some(1),
                uidnext: Some(1),
                ..SyncState::default()
            },
        )
        .unwrap();
    core.shared.announce_inbox(&acc);
}

#[test]
fn a_gmail_inbox_arrival_is_announced_though_no_folder_is_the_inbox() {
    let (_dir, core) = core_with(Provider::Gmail);
    let rx = new_mail_counts(&core);
    let all = folder(&core, "[Gmail]/All Mail", "all");
    let acc = core.shared.account("a1").unwrap();
    finish_download(&core, all);
    put(
        &core,
        all,
        Mail {
            labels: &["\\Inbox"],
            ..mail("<1>", 10, false)
        },
    );
    put(
        &core,
        all,
        Mail {
            labels: &["\\Inbox"],
            ..mail("<2>", 20, false)
        },
    );
    // My own sent mail lands in the same folder and is not new mail.
    put(
        &core,
        all,
        Mail {
            labels: &["\\Sent"],
            ..mail("<3>", 30, true)
        },
    );
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), Some(2));
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), None);
    put(
        &core,
        all,
        Mail {
            labels: &["\\Inbox"],
            ..mail("<4>", 40, false)
        },
    );
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), Some(1));
}

#[test]
fn only_the_inbox_folder_counts_as_new_mail_on_other_accounts() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let rx = new_mail_counts(&core);
    let inbox = folder(&core, "INBOX", "inbox");
    let archive = folder(&core, "Archive", "archive");
    let acc = core.shared.account("a1").unwrap();
    finish_download(&core, inbox);
    put(&core, inbox, mail("<1>", 10, false));
    put(&core, archive, mail("<2>", 20, false));
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), Some(1));
}

#[test]
fn the_first_mail_after_an_empty_first_download_is_announced() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let rx = new_mail_counts(&core);
    let inbox = folder(&core, "INBOX", "inbox");
    let acc = core.shared.account("a1").unwrap();
    finish_download(&core, inbox);
    assert_eq!(announced(&rx), None);
    put(&core, inbox, mail("<1>", 10, false));
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), Some(1));
}

#[test]
fn mail_that_comes_with_the_first_download_is_not_announced() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let rx = new_mail_counts(&core);
    let inbox = folder(&core, "INBOX", "inbox");
    let acc = core.shared.account("a1").unwrap();
    put(&core, inbox, mail("<1>", 10, false));
    core.shared.announce_inbox(&acc);
    put(&core, inbox, mail("<2>", 20, false));
    finish_download(&core, inbox);
    assert_eq!(announced(&rx), None);
    put(&core, inbox, mail("<3>", 30, false));
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), Some(1));
}

#[test]
fn mail_already_read_elsewhere_is_not_announced() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let rx = new_mail_counts(&core);
    let inbox = folder(&core, "INBOX", "inbox");
    let acc = core.shared.account("a1").unwrap();
    finish_download(&core, inbox);
    put(&core, inbox, mail("<1>", 10, true));
    put(&core, inbox, mail("<2>", 20, false));
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), Some(1));
    put(&core, inbox, mail("<3>", 30, true));
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), None);
}

#[test]
fn a_download_cut_short_and_resumed_by_a_new_run_announces_nothing() {
    let (dir, core) = core_with(Provider::Fastmail);
    let inbox = folder(&core, "INBOX", "inbox");
    put(&core, inbox, mail("<1>", 10, false));
    core.shared.account("a1").unwrap().save().unwrap();
    drop(core);
    let core = Core::with_clock(
        &dir.path().join("data"),
        "test",
        Box::new(DevKey::open(dir.path().join("dev.key")).unwrap()),
        Box::new(NoTokens),
        system_clock(),
    )
    .unwrap();
    let rx = new_mail_counts(&core);
    put(&core, inbox, mail("<2>", 20, false));
    put(&core, inbox, mail("<3>", 30, false));
    finish_download(&core, inbox);
    assert_eq!(announced(&rx), None);
}

#[test]
fn another_folder_reset_does_not_hide_new_inbox_mail() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let rx = new_mail_counts(&core);
    let inbox = folder(&core, "INBOX", "inbox");
    let archive = folder(&core, "Archive", "archive");
    let acc = core.shared.account("a1").unwrap();
    finish_download(&core, inbox);
    put(&core, inbox, mail("<1>", 10, false));
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), Some(1));
    acc.store.lock().unwrap().reset_folder(archive).unwrap();
    put(&core, inbox, mail("<2>", 20, false));
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), Some(1));
}

#[test]
fn a_reset_inbox_refilled_in_one_go_announces_nothing() {
    let (_dir, core) = core_with(Provider::Fastmail);
    let rx = new_mail_counts(&core);
    let inbox = folder(&core, "INBOX", "inbox");
    let acc = core.shared.account("a1").unwrap();
    finish_download(&core, inbox);
    put(&core, inbox, mail("<1>", 10, false));
    core.shared.announce_inbox(&acc);
    assert_eq!(announced(&rx), Some(1));
    acc.store.lock().unwrap().reset_folder(inbox).unwrap();
    put(&core, inbox, mail("<1>", 10, false));
    put(&core, inbox, mail("<2>", 20, false));
    finish_download(&core, inbox);
    assert_eq!(announced(&rx), None);
}

#[test]
fn a_folder_carries_the_delimiter_its_listing_gave() {
    let (_dir, core) = core_with(Provider::Other);
    let dotted = folder(&core, "INBOX.Clients", "");
    folder(&core, "Plain", "");
    {
        let acc = core.shared.account("a1").unwrap();
        acc.store
            .lock()
            .unwrap()
            .set_delimiter(dotted, Some("."))
            .unwrap();
    }
    let views = core.shared.views("a1").unwrap();
    assert_eq!(row(&views, "INBOX.Clients").delimiter.as_deref(), Some("."));
    assert_eq!(row(&views, "Plain").delimiter, None);
    assert_eq!(views[0].delimiter, None);
}
