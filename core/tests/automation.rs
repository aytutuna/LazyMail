//! The automation pass, the demo mailbox, the cost estimates and the diagnostic log, through the
//! facade. The demo account is a local account whose settings live in memory, so these tests
//! need no mail server.

mod common;

use common::{open, Time};
use lazymail_core::{
    AccountSetup, AiEngineClass, AiItem, AiItemKind, AiTaskRequest, AutomationModel,
    AutomationStop, Core, MailAddress, MailView, OutboxStatus, OutgoingMessage, PowerState,
    ProviderKind, RuleAction, RuleConditions, RuleInfo, SettingsState,
};
use tempfile::TempDir;

const DAY: u64 = 86_400;

fn demo(dir: &TempDir, time: &Time, messages: u32) -> (Core, String) {
    let core = open(dir.path(), "laptop", time);
    // The machine running the tests may be on battery.
    core.set_power_override(Some(PowerState::Mains));
    let id = core
        .add_account(AccountSetup {
            address: "me@demo.test".into(),
            name: "Me".into(),
            provider: Some(ProviderKind::Local),
            password: None,
            server: None,
            pinned_certificate: None,
            use_graph: false,
        })
        .unwrap()
        .account
        .id;
    assert_eq!(
        core.seed_demo_mailbox(id.clone(), messages).unwrap(),
        messages
    );
    (core, id)
}

fn all_messages(core: &Core, id: &str) -> Vec<lazymail_core::MessageSummary> {
    core.folders(id.to_string())
        .unwrap()
        .into_iter()
        .flat_map(|f| {
            core.messages(id.to_string(), MailView::Folder { id: f.id }, 0, 5000)
                .unwrap()
        })
        .collect()
}

fn local_organizer(core: &Core) {
    core.ai_set_task_engine("organize".into(), Some("fixture-local".into()))
        .unwrap();
}

#[test]
fn the_demo_mailbox_has_folders_threads_attachments_and_html() {
    let dir = TempDir::new().unwrap();
    let (core, id) = demo(&dir, &Time::now(), 120);

    let folders = core.folders(id.clone()).unwrap();
    for role in ["inbox", "sent", "archive", "drafts", "trash"] {
        assert!(
            folders.iter().any(|f| f.role.as_deref() == Some(role)),
            "{role}"
        );
    }
    let all = all_messages(&core, &id);
    assert_eq!(all.len(), 120);
    let threads: std::collections::HashSet<_> = all.iter().map(|m| m.thread_id).collect();
    assert!(threads.len() < all.len(), "some messages answer others");
    assert!(all.iter().any(|m| !m.flags.seen));
    assert!(all.iter().any(|m| m.flags.flagged));
    assert!(all.iter().any(|m| m.has_attachments));
    // The newest message has a stack of 30 marks on one letter, for the pictures of the lists.
    let stacked = all.iter().max_by_key(|m| m.date).unwrap();
    assert!(stacked.subject.ends_with(" stacked marks"));
    assert_eq!(stacked.subject.matches('\u{301}').count(), 30);
    let threads = core.all_threads("inbox".into(), 0, 100).unwrap();
    assert!(threads.len() > 5);

    let html = all
        .iter()
        .map(|m| core.message(id.clone(), m.id).unwrap())
        .find(|d| d.body_html.is_some())
        .expect("an HTML message");
    let body = html.body_html.as_deref().unwrap();
    assert!(body.contains("cid:logo") && body.contains("https://images.example.test/"));
    let logo = html
        .attachments
        .iter()
        .find(|a| a.content_id.is_some())
        .unwrap();
    let png = core
        .attachment(id.clone(), html.summary.id, logo.id)
        .unwrap();
    assert_eq!(&png[1..4], b"PNG");

    // Only the picture the page shows is inline; a photo with a content id the page never uses
    // is an attachment to offer.
    let with_photo = all
        .iter()
        .map(|m| core.message(id.clone(), m.id).unwrap())
        .find(|d| {
            d.body_html.is_some()
                && d.attachments
                    .iter()
                    .any(|a| a.filename.starts_with("photo"))
        })
        .expect("an HTML message with a photo attached");
    let shown = core
        .message_html(id.clone(), with_photo.summary.id, false, false)
        .unwrap();
    let photo = with_photo
        .attachments
        .iter()
        .find(|a| a.filename.starts_with("photo"))
        .unwrap();
    let logo = with_photo
        .attachments
        .iter()
        .find(|a| a.filename.starts_with("logo"))
        .unwrap();
    assert_eq!(shown.inline_attachments, vec![logo.id]);
    assert!(!shown.inline_attachments.contains(&photo.id));
}

#[test]
fn the_demo_account_has_settings_a_lease_and_an_outbox_that_fails() {
    let dir = TempDir::new().unwrap();
    let (core, id) = demo(&dir, &Time::now(), 30);

    assert_eq!(core.settings_state(), SettingsState::Ready);
    core.set_setting("theme".into(), "dark".into()).unwrap();
    assert_eq!(
        core.setting("theme".into()).unwrap().as_deref(),
        Some("dark")
    );
    assert!(core.hold_lease().unwrap());

    let queued = core
        .send(
            id.clone(),
            OutgoingMessage {
                from: None,
                to: vec![MailAddress {
                    name: None,
                    email: "pat@elsewhere.example.test".into(),
                }],
                cc: vec![],
                bcc: vec![],
                subject: "Tax return for Alice".into(),
                text: Some("hello".into()),
                html: None,
                attachments: vec![],
                in_reply_to: None,
                references: vec![],
            },
        )
        .unwrap();
    assert_eq!(queued.status, OutboxStatus::Queued);
    assert_eq!(core.run_outbox(id.clone()).unwrap().failed, 1);
    let row = &core.outbox(id.clone()).unwrap()[0];
    assert_eq!(row.status, OutboxStatus::Failed);
    assert!(row
        .last_error
        .as_deref()
        .unwrap()
        .contains("no mail server"));

    // The log says the Outbox failed and nothing of the mail.
    let text = core.diagnostic_log_text().unwrap();
    assert!(text.contains("1 failed"), "{text}");
    for secret in ["Tax return", "Alice", "elsewhere.example.test"] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[test]
fn the_demo_mailbox_has_an_unread_message_under_a_read_one() {
    let dir = TempDir::new().unwrap();
    let (core, id) = demo(&dir, &Time::now(), 40);
    let mail = all_messages(&core, &id);
    let older = mail
        .iter()
        .find(|m| m.subject == "older mail still unread")
        .unwrap();
    assert!(!older.flags.seen);
    let reply = mail
        .iter()
        .find(|m| m.thread_id == older.thread_id && m.id != older.id)
        .unwrap();
    assert!(reply.flags.seen && reply.date > older.date);
}

#[test]
fn seeding_again_adds_mail_without_repeating_ids() {
    let dir = TempDir::new().unwrap();
    let (core, id) = demo(&dir, &Time::now(), 40);
    assert_eq!(core.seed_demo_mailbox(id.clone(), 20).unwrap(), 20);
    assert_eq!(all_messages(&core, &id).len(), 60);
}

fn flag_rule(from: &str) -> RuleInfo {
    RuleInfo {
        id: String::new(),
        name: "Flag friends".into(),
        enabled: true,
        on_server: false,
        conditions: RuleConditions {
            from: vec![from.into()],
            ..RuleConditions::default()
        },
        actions: vec![RuleAction::Flag],
    }
}

#[test]
fn a_pass_runs_the_rules_and_proposes_without_moving_anything() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 60);
    local_organizer(&core);
    core.rule_save(flag_rule("friends.example.test")).unwrap();
    core.organize_look(id.clone(), None).unwrap();

    // The first pass only marks where the Inbox stands.
    let first = core.automation_pass(id.clone()).unwrap();
    assert_eq!(first.stopped, None);
    assert!(first.rules.as_ref().unwrap().first_run);
    assert_eq!(first.model, Some(AutomationModel::Ran { pending: 0 }));

    // New mail arrives a day later.
    time.advance_secs(DAY);
    core.seed_demo_mailbox(id.clone(), 30).unwrap();
    let before: Vec<_> = all_messages(&core, &id)
        .iter()
        .map(|m| (m.id, m.folder_id))
        .collect();
    let second = core.automation_pass(id.clone()).unwrap();
    let rules = second.rules.clone().unwrap();
    assert!(rules.processed > 0 && rules.changed > 0, "{rules:?}");
    let Some(AutomationModel::Ran { pending }) = second.model else {
        panic!("{second:?}");
    };
    assert!(pending > 0);
    assert_eq!(
        core.organize_proposals(id.clone()).unwrap().len() as u32,
        pending
    );
    let after: Vec<_> = all_messages(&core, &id)
        .iter()
        .map(|m| (m.id, m.folder_id))
        .collect();
    assert_eq!(before, after, "a proposal moves nothing");
}

#[test]
fn on_battery_the_rules_run_and_the_model_does_not() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 60);
    local_organizer(&core);
    core.rule_save(flag_rule("friends.example.test")).unwrap();
    core.organize_look(id.clone(), None).unwrap();
    core.automation_pass(id.clone()).unwrap();
    let calls = core.ai_log(0, 100).unwrap().len();

    core.set_power_override(Some(PowerState::Battery));
    assert_eq!(core.power_state(), PowerState::Battery);
    time.advance_secs(DAY);
    core.seed_demo_mailbox(id.clone(), 30).unwrap();
    let report = core.automation_pass(id.clone()).unwrap();
    assert_eq!(report.model, Some(AutomationModel::OnBattery));
    assert!(report.rules.unwrap().changed > 0);
    assert_eq!(
        core.ai_log(0, 100).unwrap().len(),
        calls,
        "no request was made"
    );

    core.set_power_override(Some(PowerState::Mains));
    time.advance_secs(DAY);
    let report = core.automation_pass(id).unwrap();
    assert!(matches!(report.model, Some(AutomationModel::Ran { .. })));
}

#[test]
fn the_core_reads_the_power_state_itself() {
    let dir = TempDir::new().unwrap();
    let (core, _) = demo(&dir, &Time::now(), 1);
    core.set_power_override(None);
    let own = match lazymail_ai::power_source() {
        lazymail_ai::PowerSource::Battery => PowerState::Battery,
        lazymail_ai::PowerSource::Mains => PowerState::Mains,
        lazymail_ai::PowerSource::Unknown => PowerState::Unknown,
    };
    assert_eq!(core.power_state(), own);
}

#[test]
fn hosted_and_cloud_engines_are_not_used_in_the_background() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 40);
    core.ai_set_account_allows_cloud(id.clone(), true).unwrap();

    // Nothing chosen: the hosted engine is the default.
    let report = core.automation_pass(id.clone()).unwrap();
    assert_eq!(report.model, Some(AutomationModel::EngineNotLocal));

    core.ai_set_task_engine("organize".into(), Some("fixture-cloud".into()))
        .unwrap();
    time.advance_secs(DAY);
    let report = core.automation_pass(id).unwrap();
    assert_eq!(report.model, Some(AutomationModel::EngineNotLocal));
    assert!(core.ai_log(0, 10).unwrap().is_empty());
}

#[test]
fn proposals_for_new_mail_can_be_turned_off() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 40);
    local_organizer(&core);
    assert!(core.organize_proposals_on().unwrap());
    core.set_organize_proposals(false).unwrap();
    assert!(!core.organize_proposals_on().unwrap());
    let report = core.automation_pass(id.clone()).unwrap();
    assert_eq!(report.model, Some(AutomationModel::ProposalsOff));
    core.set_organize_proposals(true).unwrap();
    assert!(core.organize_proposals_on().unwrap());
}

#[test]
fn passes_close_together_are_one() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 20);
    assert_eq!(core.automation_pass(id.clone()).unwrap().stopped, None);
    let again = core.automation_pass(id.clone()).unwrap();
    assert_eq!(
        again.stopped,
        Some(AutomationStop::Debounced {
            retry_after_seconds: 30
        })
    );
    time.advance_secs(10);
    assert_eq!(
        core.automation_pass(id.clone()).unwrap().stopped,
        Some(AutomationStop::Debounced {
            retry_after_seconds: 20
        })
    );
    time.advance_secs(25);
    assert_eq!(core.automation_pass(id).unwrap().stopped, None);
}

fn mail_item(id: &str) -> AiItem {
    AiItem {
        kind: AiItemKind::Mail,
        account_id: Some(id.to_string()),
        decrypted: false,
        title: "Corner Shop <orders@shop.example.test>".into(),
        text: "Your order has shipped.".into(),
    }
}

fn request(id: &str, engine: &str) -> AiTaskRequest {
    AiTaskRequest {
        name: "sort".into(),
        instructions: "Sort this mail.".into(),
        items: vec![mail_item(id)],
        schema_json: Some(
            r#"{"type":"object","properties":{"senders":{"type":"array"}},"required":["senders"]}"#
                .into(),
        ),
        size_limit: 5000,
        max_output_tokens: 300,
        engine_id: Some(engine.into()),
    }
}

#[test]
fn an_estimate_names_the_recipient_and_covers_the_cost_that_follows() {
    let dir = TempDir::new().unwrap();
    let (core, id) = demo(&dir, &Time::now(), 10);

    // Nothing may leave for a cloud engine until the account allows it.
    assert!(core.ai_estimate(request(&id, "fixture-cloud")).is_err());
    core.ai_set_account_allows_cloud(id.clone(), true).unwrap();

    let local = core.ai_estimate(request(&id, "fixture-local")).unwrap();
    assert_eq!(local.class, AiEngineClass::Local);
    assert_eq!(local.recipient, "");
    assert_eq!(local.max_cost_usd, None);

    let cloud = core.ai_estimate(request(&id, "fixture-cloud")).unwrap();
    assert_eq!(cloud.class, AiEngineClass::Cloud);
    assert_eq!(cloud.recipient, "Fixture cloud");
    assert_eq!(cloud.items_sent, 1);
    let most = cloud.max_cost_usd.unwrap();
    assert!(most > 0.0);

    // An estimate keeps nothing to run, and the real run costs no more than it said.
    let plan = core.ai_prepare(request(&id, "fixture-cloud")).unwrap();
    assert_eq!(plan.max_cost_usd, Some(most));
    let answer = core.ai_run(plan.plan_id, None).unwrap();
    assert!(answer.cost_usd.unwrap() <= most);
}

#[test]
fn organize_shows_what_a_look_would_cost_before_it_runs() {
    let dir = TempDir::new().unwrap();
    let (core, id) = demo(&dir, &Time::now(), 60);
    core.ai_set_account_allows_cloud(id.clone(), true).unwrap();
    core.ai_set_task_engine("organize".into(), Some("fixture-cloud".into()))
        .unwrap();

    let estimate = core.organize_estimate(id.clone()).unwrap().estimate;
    assert_eq!(estimate.class, AiEngineClass::Cloud);
    assert_eq!(estimate.recipient, "Fixture cloud");
    assert!(estimate.items_sent > 0);
    let most = estimate.max_cost_usd.unwrap();

    // The fixture calls the bulk senders mixed, so single emails follow the sender requests.
    let report = core.organize_look(id.clone(), None).unwrap();
    assert!(report.mixed > 0 && report.emails > 0, "{report:?}");
    assert!(report.cost_usd.unwrap() <= most);
    assert!(report.asked + report.emails <= estimate.items_sent);

    // Once every sender has an answer there is nothing left to send.
    let again = core.organize_estimate(id).unwrap().estimate;
    assert_eq!(again.items_sent, 0);
}

#[test]
fn organize_shows_what_proposing_would_cost_before_it_runs() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 60);
    core.ai_set_account_allows_cloud(id.clone(), true).unwrap();
    core.ai_set_task_engine("organize".into(), Some("fixture-cloud".into()))
        .unwrap();
    core.organize_look(id.clone(), None).unwrap();

    // No new mail, nothing to send.
    let none = core.organize_estimate_propose(id.clone()).unwrap().estimate;
    assert_eq!(none.items_sent, 0);

    time.advance_secs(DAY);
    core.seed_demo_mailbox(id.clone(), 30).unwrap();
    let estimate = core.organize_estimate_propose(id.clone()).unwrap().estimate;
    assert_eq!(estimate.class, AiEngineClass::Cloud);
    assert_eq!(estimate.recipient, "Fixture cloud");
    assert!(estimate.items_sent > 0);
    let most = estimate.max_cost_usd.unwrap();

    let total = |core: &Core| -> f64 {
        core.ai_log(0, 100)
            .unwrap()
            .iter()
            .filter_map(|l| l.cost_usd)
            .sum()
    };
    let before = total(&core);
    core.organize_propose(id, None).unwrap();
    let spent = total(&core) - before;
    assert!(spent <= most, "{spent} > {most}");
}

#[test]
fn the_log_forgets_after_fourteen_days() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 10);
    assert!(core.ai_estimate(request(&id, "fixture-cloud")).is_err());
    let lines = core.diagnostic_log();
    assert!(lines.iter().any(|l| l.kind == "ai_error"), "{lines:?}");

    time.advance_secs(15 * DAY);
    core.hold_lease().unwrap();
    assert!(core.diagnostic_log().iter().all(|l| l.kind != "ai_error"));
    core.clear_diagnostic_log();
    assert!(core.diagnostic_log().is_empty());
}

#[test]
fn the_demo_settings_state_can_be_forced_and_cleared() {
    let dir = TempDir::new().unwrap();
    let (core, _) = demo(&dir, &Time::now(), 3);
    assert_eq!(core.settings_state(), SettingsState::Ready);
    for state in [
        SettingsState::NoKey,
        SettingsState::NeedsRejoin,
        SettingsState::KeyConflict,
    ] {
        core.set_demo_settings_state(Some(state.clone()));
        assert_eq!(core.settings_state(), state);
    }
    core.set_demo_settings_state(None);
    assert_eq!(core.settings_state(), SettingsState::Ready);
}

fn local_account(core: &Core) -> String {
    core.add_account(AccountSetup {
        address: "me@demo.test".into(),
        name: "Me".into(),
        provider: Some(ProviderKind::Local),
        password: None,
        server: None,
        pinned_certificate: None,
        use_graph: false,
    })
    .unwrap()
    .account
    .id
}

#[test]
fn a_demo_account_can_be_made_a_second_device_of_another_cores_settings() {
    let (dir_a, dir_b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let time = Time::now();
    let first = std::sync::Arc::new(demo(&dir_a, &time, 3).0);
    let second = open(dir_b.path(), "phone", &time);
    let id = local_account(&second);
    second.join_demo_settings_of(id, first.clone()).unwrap();
    assert_eq!(second.settings_state(), SettingsState::NoKey);

    second.request_join().unwrap();
    let request = first.join_requests().unwrap().pop().unwrap();
    assert_eq!(request.name, "phone");
    first.offer_join(request.nonce.clone()).unwrap();
    let offer = second.join_offers().unwrap().pop().unwrap();
    let shown = first.join_code(request.nonce.clone()).unwrap().unwrap();
    first.approve_join(request.nonce, offer.code).unwrap();
    second.finish_join(offer.device_id, shown).unwrap();
    assert_eq!(second.settings_state(), SettingsState::Ready);
    assert_eq!(second.devices().unwrap().len(), 2);
}

fn in_folder(core: &Core, id: &str, role: &str) -> usize {
    let folder = core
        .folders(id.to_string())
        .unwrap()
        .into_iter()
        .find(|f| f.role.as_deref() == Some(role))
        .unwrap();
    core.messages(
        id.to_string(),
        lazymail_core::MailView::Folder { id: folder.id },
        0,
        5000,
    )
    .unwrap()
    .len()
}

#[test]
fn the_demo_account_is_labelled_moved_and_put_back() {
    let dir = TempDir::new().unwrap();
    let (core, id) = demo(&dir, &Time::now(), 60);
    local_organizer(&core);
    let inbox = in_folder(&core, &id, "inbox");
    assert!(core.organize_look(id.clone(), None).unwrap().decided > 0);

    // The demo account keeps no labels on a server, so the organizer keeps them.
    assert!(core.organize_apply_labels(id.clone()).unwrap().local);
    let plan = core.organize_plan(id.clone()).unwrap();
    let run = core
        .organize_queue_moves(id.clone(), plan.through)
        .unwrap()
        .expect("something to move");
    let moved = core.organize_run_moves(id.clone(), run).unwrap();
    assert!(moved.moved > 0 && moved.pending == 0, "{moved:?}");
    assert_eq!(in_folder(&core, &id, "inbox"), inbox - moved.moved as usize);

    let undone = core.organize_undo_all(id.clone(), None).unwrap();
    assert!(undone.restored >= moved.moved, "{undone:?}");
    assert_eq!(in_folder(&core, &id, "inbox"), inbox);
}

#[test]
fn organize_look_sends_only_the_mail_the_estimate_counted() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 60);
    core.ai_set_account_allows_cloud(id.clone(), true).unwrap();
    core.ai_set_task_engine("organize".into(), Some("fixture-cloud".into()))
        .unwrap();

    let shown = core.organize_estimate(id.clone()).unwrap();
    // Mail that syncs in while the person reads the estimate.
    time.advance_secs(DAY);
    core.seed_demo_mailbox(id.clone(), 30).unwrap();

    let report = core.organize_look(id.clone(), Some(shown.through)).unwrap();
    assert!(report.asked + report.emails <= shown.estimate.items_sent);
    assert!(report.cost_usd.unwrap() <= shown.estimate.max_cost_usd.unwrap());

    // The late mail was not read; the next estimate still has it to send.
    let next = core.organize_estimate(id).unwrap();
    assert!(next.through > shown.through);
    assert!(next.estimate.items_sent > 0);
}

#[test]
fn organize_propose_leaves_mail_that_came_after_the_estimate_for_the_next_run() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 60);
    core.ai_set_account_allows_cloud(id.clone(), true).unwrap();
    core.ai_set_task_engine("organize".into(), Some("fixture-cloud".into()))
        .unwrap();
    core.organize_look(id.clone(), None).unwrap();

    time.advance_secs(DAY);
    core.seed_demo_mailbox(id.clone(), 30).unwrap();
    let shown = core.organize_estimate_propose(id.clone()).unwrap();
    assert!(shown.estimate.items_sent > 0);
    time.advance_secs(DAY);
    core.seed_demo_mailbox(id.clone(), 30).unwrap();

    let list = core
        .organize_propose(id.clone(), Some(shown.through))
        .unwrap();
    assert!(!list.is_empty());
    let late = core.organize_estimate_propose(id.clone()).unwrap();
    assert!(late.estimate.items_sent > 0);
    let all = core.organize_propose(id, Some(late.through)).unwrap();
    assert!(all.len() > list.len());
}

#[test]
fn the_demo_account_undoes_a_rule_a_label_and_a_sender_archive() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 60);
    core.rule_save(flag_rule("friends.example.test")).unwrap();
    core.automation_pass(id.clone()).unwrap();
    time.advance_secs(DAY);
    core.seed_demo_mailbox(id.clone(), 30).unwrap();
    let pass = core.automation_pass(id.clone()).unwrap();
    assert!(pass.rules.unwrap().changed > 0);

    let rows = core.rules_undo_rows(id.clone()).unwrap();
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|r| r.message_id != 0));
    assert_eq!(
        core.rules_undo(id.clone(), rows[0].entry_id).unwrap(),
        lazymail_core::UndoResult::Restored
    );
    assert_eq!(
        core.rules_undo_rows(id.clone()).unwrap().len(),
        rows.len() - 1
    );

    let inbox_id = core
        .folders(id.clone())
        .unwrap()
        .into_iter()
        .find(|f| f.role.as_deref() == Some("inbox"))
        .unwrap()
        .id;
    let first = core
        .messages(id.clone(), MailView::Folder { id: inbox_id }, 0, 5000)
        .unwrap()
        .into_iter()
        .find(|m| !m.flags.flagged)
        .unwrap();
    core.edit_label(id.clone(), first.id, "Trips".into(), true)
        .unwrap();
    let own = core.action_undo_rows(id.clone()).unwrap();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].action, lazymail_core::ActionKind::LabelAdd);
    assert_eq!(
        core.action_undo(id.clone(), own[0].entry_id).unwrap(),
        lazymail_core::UndoResult::Restored
    );
    assert!(core.action_undo_rows(id.clone()).unwrap().is_empty());

    let inbox = in_folder(&core, &id, "inbox");
    let offer = core
        .archive_offer(id.clone(), first.from_addr.clone())
        .unwrap();
    assert!(offer.count > 0);
    let done = core.archive_sender(id.clone(), first.from_addr).unwrap();
    assert_eq!(done.moved, offer.count);
    assert_eq!(in_folder(&core, &id, "inbox"), inbox - offer.count as usize);

    let own = core.action_undo_rows(id.clone()).unwrap();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].action, lazymail_core::ActionKind::ArchiveSender);
    assert_eq!(own[0].count, offer.count);
    assert_eq!(
        core.rules_undo_rows(id.clone()).unwrap().len(),
        rows.len() - 1
    );
    assert_eq!(
        core.action_undo(id.clone(), own[0].entry_id).unwrap(),
        lazymail_core::UndoResult::Restored
    );
    assert_eq!(in_folder(&core, &id, "inbox"), inbox);
    assert!(core.action_undo_rows(id).unwrap().is_empty());
}

#[test]
fn undo_last_takes_back_a_label_when_that_was_the_latest_change() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, id) = demo(&dir, &time, 60);
    let inbox_id = core
        .folders(id.clone())
        .unwrap()
        .into_iter()
        .find(|f| f.role.as_deref() == Some("inbox"))
        .unwrap()
        .id;
    let msgs = core
        .messages(id.clone(), MailView::Folder { id: inbox_id }, 0, 5000)
        .unwrap();
    let archive = core
        .folders(id.clone())
        .unwrap()
        .into_iter()
        .find(|f| f.role.as_deref() == Some("archive"))
        .unwrap()
        .id;
    core.move_message(id.clone(), msgs[0].id, archive).unwrap();
    time.advance_secs(5);
    core.edit_label(id.clone(), msgs[1].id, "Trips".into(), true)
        .unwrap();
    assert_eq!(
        core.undo_last(id.clone()).unwrap(),
        Some(lazymail_core::UndoResult::Restored)
    );
    let left = core.action_undo_rows(id).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].action, lazymail_core::ActionKind::Move);
}

#[test]
fn blocking_lazy_images_is_off_until_turned_on() {
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let (core, _id) = demo(&dir, &time, 5);
    assert!(!core.block_lazy_images_on().unwrap());
    core.set_block_lazy_images(true).unwrap();
    assert!(core.block_lazy_images_on().unwrap());
    core.set_block_lazy_images(false).unwrap();
    assert!(!core.block_lazy_images_on().unwrap());
    assert_eq!(
        core.setting("privacy.block_lazy_images".into()).unwrap(),
        None
    );
}

#[test]
fn the_demo_account_makes_renames_and_deletes_folders_and_edits_labels() {
    let dir = TempDir::new().unwrap();
    let (core, id) = demo(&dir, &Time::now(), 20);
    let named = |core: &Core, name: &str| {
        core.views(id.clone())
            .unwrap()
            .into_iter()
            .find(|v| v.name == name)
    };

    let made = core.create_folder(id.clone(), "Receipts".into()).unwrap();
    assert!(named(&core, "Receipts").is_some());
    assert!(core.create_folder(id.clone(), "receipts".into()).is_err());

    let message = core
        .messages(id.clone(), MailView::Inbox, 0, 1)
        .unwrap()
        .remove(0)
        .id;
    core.edit_label(id.clone(), message, "Taxes".into(), true)
        .unwrap();
    assert_eq!(core.message(id.clone(), message).unwrap().labels, ["Taxes"]);
    core.edit_label(id.clone(), message, "Taxes".into(), false)
        .unwrap();
    assert!(core.message(id.clone(), message).unwrap().labels.is_empty());

    core.rename_folder(id.clone(), made.view.clone(), "Bills".into())
        .unwrap();
    assert!(named(&core, "Receipts").is_none());
    assert!(named(&core, "Bills").is_some());
    assert!(core
        .rename_folder(id.clone(), MailView::Inbox, "Elsewhere".into())
        .is_err());

    core.move_message(id.clone(), message, folder_id(&made.view))
        .unwrap();
    let asked = core
        .delete_folder(id.clone(), made.view.clone(), None)
        .unwrap();
    assert_eq!(asked.map(|h| h.messages), Some(1));
    assert!(named(&core, "Bills").is_some());
    core.delete_folder(id.clone(), made.view.clone(), asked)
        .unwrap();
    assert!(named(&core, "Bills").is_none());
    assert!(core.message(id.clone(), message).is_err());

    // Archiving needs no server on the demo account.
    let next = core
        .messages(id.clone(), MailView::Inbox, 0, 1)
        .unwrap()
        .remove(0)
        .id;
    core.archive_message(id.clone(), next).unwrap();
    assert!(core.undo_last(id.clone()).unwrap().is_some());
}

fn folder_id(view: &MailView) -> i64 {
    match view {
        MailView::Folder { id } => *id,
        other => panic!("not a folder: {other:?}"),
    }
}
