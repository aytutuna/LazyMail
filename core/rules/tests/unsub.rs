mod common;

use std::sync::Mutex;

use common::{FakeOps, Mailbox, NOW};
use lazymail_rules::{
    archive, perform, plan_archive, plan_unsubscribe, Done, Error, MailtoContext, Method, Post,
    Result,
};
use lazymail_smtp::Address;
use lazymail_store::{Flags, OutboxState};

const SIGNED: &str = "DKIM-Signature: v=1; a=rsa-sha256; d=news.example; s=k1;\r\n\
    \th=from:to:subject:date:List-Unsubscribe:List-Unsubscribe-Post; bh=abc; b=def\r\n";

fn message(mb: &Mailbox, headers: &str) -> lazymail_store::Message {
    let id = mb.add_with(
        mb.inbox,
        "News <news@news.example>",
        "This week",
        "Hello",
        NOW,
        headers,
    );
    mb.message(id)
}

#[test]
fn a_signed_one_click_offer_comes_first_then_the_message_then_the_page() {
    let mb = Mailbox::new();
    let m = message(
        &mb,
        &format!(
            "List-Unsubscribe: <mailto:leave@news.example?subject=stop%20please>,\r\n \
             <https://news.example/u/abc?x=1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n{SIGNED}"
        ),
    );
    let plan = plan_unsubscribe(&m).unwrap();
    assert_eq!(plan.sender, "News <news@news.example>");
    assert_eq!(
        plan.methods,
        [
            Method::OneClick {
                url: "https://news.example/u/abc?x=1".into()
            },
            Method::Mailto {
                to: "leave@news.example".into(),
                subject: "stop please".into(),
                body: "unsubscribe".into()
            },
            Method::Link {
                url: "https://news.example/u/abc?x=1".into()
            },
        ]
    );
}

#[test]
fn without_a_signature_over_both_headers_there_is_no_one_click() {
    let mb = Mailbox::new();
    let post = "List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n";
    let link = "List-Unsubscribe: <https://news.example/u/abc>\r\n";
    // No signature at all.
    let m = message(&mb, &format!("{link}{post}"));
    assert_eq!(
        plan_unsubscribe(&m).unwrap().methods,
        [Method::Link {
            url: "https://news.example/u/abc".into()
        }]
    );
    // A signature that leaves the Post header out.
    let partial = "DKIM-Signature: v=1; d=news.example; h=from:subject:List-Unsubscribe; b=x\r\n";
    let m = message(&mb, &format!("{link}{post}{partial}"));
    assert!(matches!(
        plan_unsubscribe(&m).unwrap().methods[0],
        Method::Link { .. }
    ));
    // The offer without the Post header is not one-click either.
    let m = message(&mb, &format!("{link}{SIGNED}"));
    assert!(matches!(
        plan_unsubscribe(&m).unwrap().methods[0],
        Method::Link { .. }
    ));
}

#[test]
fn only_https_links_and_plain_mailto_messages_are_used() {
    let mb = Mailbox::new();
    let m = message(&mb, "List-Unsubscribe: <http://news.example/u/abc>\r\n");
    assert!(plan_unsubscribe(&m).is_none());
    let m = message(
        &mb,
        "List-Unsubscribe: <ftp://news.example/u>, <javascript:alert(1)>\r\n",
    );
    assert!(plan_unsubscribe(&m).is_none());
    assert!(plan_unsubscribe(&message(&mb, "")).is_none());

    // Other fields of a mailto are dropped, and a list of addresses is refused.
    let m = message(
        &mb,
        "List-Unsubscribe: <mailto:leave@news.example?cc=evil@example.org&bcc=x@example.org&subject=Bye&body=Please%0D%0ABcc:%20y@example.org>\r\n",
    );
    let Method::Mailto { to, subject, body } = &plan_unsubscribe(&m).unwrap().methods[0] else {
        panic!("a mailto was expected");
    };
    assert_eq!(
        (to.as_str(), subject.as_str()),
        ("leave@news.example", "Bye")
    );
    assert!(body.starts_with("Please"));
    let m = message(
        &mb,
        "List-Unsubscribe: <mailto:a@news.example,b@news.example>\r\n",
    );
    assert!(plan_unsubscribe(&m).is_none());
    let m = message(
        &mb,
        "List-Unsubscribe: <mailto:leave@news.example?subject=a%0D%0ABcc:%20x@y.z>\r\n",
    );
    let Method::Mailto { subject, .. } = &plan_unsubscribe(&m).unwrap().methods[0] else {
        panic!("a mailto was expected");
    };
    assert!(!subject.contains(['\r', '\n']));
}

struct FakePost {
    answer: u16,
    sent: Mutex<Vec<(String, String)>>,
}

impl Post for FakePost {
    async fn post(&self, url: &str, body: &str) -> Result<u16> {
        self.sent.lock().unwrap().push((url.into(), body.into()));
        Ok(self.answer)
    }
}

fn post(answer: u16) -> FakePost {
    FakePost {
        answer,
        sent: Mutex::default(),
    }
}

#[tokio::test]
async fn a_confirmed_one_click_is_a_post_with_the_fixed_body() {
    let mb = Mailbox::new();
    let me = Address::new("me@example.test");
    let cx = MailtoContext {
        store: &mb.store,
        me: &me,
        now: NOW,
    };
    let method = Method::OneClick {
        url: "https://news.example/u/abc".into(),
    };
    let ok = post(200);
    assert_eq!(perform(&method, &ok, &cx).await.unwrap(), Done::Posted);
    assert_eq!(
        *ok.sent.lock().unwrap(),
        [(
            "https://news.example/u/abc".to_string(),
            "List-Unsubscribe=One-Click".to_string()
        )]
    );
    // A redirect or an error is not a success, and the caller can offer the page.
    for code in [302, 404, 500] {
        let err = perform(&method, &post(code), &cx).await.unwrap_err();
        assert!(matches!(err, Error::Http(_)), "{code}: {err}");
    }
    let link = Method::Link {
        url: "https://news.example/u/abc".into(),
    };
    let none = post(200);
    assert_eq!(
        perform(&link, &none, &cx).await.unwrap(),
        Done::Open {
            url: "https://news.example/u/abc".into()
        }
    );
    assert!(none.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_confirmed_mailto_goes_into_the_outbox_and_nowhere_else() {
    let mb = Mailbox::new();
    let me = Address::named("Me", "me@example.test");
    let m = message(
        &mb,
        "List-Unsubscribe: <mailto:leave@news.example?subject=Stop>\r\n",
    );
    let plan = plan_unsubscribe(&m).unwrap();
    let cx = MailtoContext {
        store: &mb.store,
        me: &me,
        now: NOW,
    };
    // Planning queued nothing.
    assert!(mb.store.lock().unwrap().outbox_list().unwrap().is_empty());

    let none = post(200);
    let Done::Queued { outbox_id } = perform(&plan.methods[0], &none, &cx).await.unwrap() else {
        panic!("a queued message was expected");
    };
    let item = mb
        .store
        .lock()
        .unwrap()
        .outbox_item(outbox_id)
        .unwrap()
        .unwrap();
    assert_eq!(item.state, OutboxState::Queued);
    let raw = String::from_utf8(item.raw).unwrap();
    assert!(raw.contains("leave@news.example"), "{raw}");
    assert!(raw.contains("Subject: Stop"), "{raw}");
    assert!(raw.contains("me@example.test"), "{raw}");
    assert!(none.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn archiving_by_sender_moves_the_inbox_mail_but_not_flagged_mail_and_each_move_can_be_undone()
{
    let mb = Mailbox::new();
    let a = mb.add(mb.inbox, "News <news@news.example>", "One", "x", NOW - 3);
    let b = mb.add(mb.inbox, "NEWS <News@News.example>", "Two", "x", NOW - 2);
    let flagged = mb.add(mb.inbox, "news@news.example", "Three", "x", NOW - 1);
    let other = mb.add(mb.inbox, "friend@example.com", "Four", "x", NOW);
    let elsewhere = mb.add(mb.receipts, "news@news.example", "Five", "x", NOW);
    mb.store
        .lock()
        .unwrap()
        .set_flags(
            flagged,
            Flags {
                flagged: true,
                ..Flags::default()
            },
        )
        .unwrap();

    let plan = plan_archive(&mb.store.lock().unwrap(), "news@news.example", false).unwrap();
    assert_eq!(plan.messages, [b, a]);
    assert_eq!(plan.kept_flagged, 1);
    assert_eq!(plan.folder, "Archive");
    // Planning moved nothing.
    assert_eq!(mb.message(a).folder_id, mb.inbox);

    let mut ops = FakeOps::new(&mb);
    let report = archive(&plan, &mut ops, NOW).await;
    assert_eq!((report.moved, report.failed.len()), (2, 0));
    for id in [a, b] {
        assert_eq!(mb.message(id).folder_id, mb.archive);
    }
    for id in [flagged, other] {
        assert_eq!(mb.message(id).folder_id, mb.inbox);
    }
    assert_eq!(mb.message(elsewhere).folder_id, mb.receipts);
    // Every move is an entry in the Undo list.
    let undo = mb.store.lock().unwrap().undo_entries(NOW).unwrap();
    assert_eq!(undo.len(), 2);
}

#[tokio::test]
async fn a_message_that_cannot_move_does_not_stop_the_others() {
    let mb = Mailbox::new();
    mb.add(mb.inbox, "news@news.example", "One", "x", NOW - 2);
    mb.add(mb.inbox, "news@news.example", "Two", "x", NOW - 1);
    let plan = plan_archive(&mb.store.lock().unwrap(), "news@news.example", false).unwrap();
    let mut ops = FakeOps::new(&mb);
    ops.fail = Some("move 1 ");
    let report = archive(&plan, &mut ops, NOW).await;
    assert_eq!(report.moved, 1);
    assert_eq!(report.failed.len(), 1);
}

#[test]
fn archiving_needs_an_archive_folder() {
    let mb = Mailbox::new();
    {
        let s = mb.store.lock().unwrap();
        s.remove_folder(mb.archive).unwrap();
    }
    let err = plan_archive(&mb.store.lock().unwrap(), "news@news.example", false).unwrap_err();
    assert!(matches!(err, Error::NoFolder(_)));
}
