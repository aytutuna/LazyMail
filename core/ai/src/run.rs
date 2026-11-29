use std::time::{SystemTime, UNIX_EPOCH};

use jsonschema::Validator;
use serde_json::Value;

use crate::engine::{Allowance, Answer, Engine, EngineInfo, Request, TextSink, Usage};
use crate::error::{Error, Result};
use crate::log::{AiLog, LogEntry};
use crate::prices::{estimate, Estimate, PriceTable};
use crate::prompt;
use crate::task::{Item, Policy, Task};

/// A request that has passed the filter, with what the person may want to see before it goes.
#[derive(Debug, Clone)]
pub struct Prepared {
    request: Request,
    engine: EngineInfo,
    items_sent: usize,
    items_dropped: usize,
    accounts: Vec<String>,
    local_items: bool,
    estimate: Estimate,
}

impl Prepared {
    pub fn request(&self) -> &Request {
        &self.request
    }

    /// The engine the filter was applied for; `execute` sends to no other.
    pub fn engine(&self) -> &EngineInfo {
        &self.engine
    }

    pub fn items_sent(&self) -> usize {
        self.items_sent
    }

    pub fn items_dropped(&self) -> usize {
        self.items_dropped
    }

    pub fn accounts(&self) -> &[String] {
        &self.accounts
    }

    /// Whether items that belong to no account are in the request.
    pub fn sends_local_items(&self) -> bool {
        self.local_items
    }

    pub fn estimate(&self) -> &Estimate {
        &self.estimate
    }
}

#[derive(Debug, Clone)]
pub struct TaskResult {
    pub text: String,
    /// The validated answer when the task has a schema.
    pub json: Option<Value>,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub allowance: Option<Allowance>,
    pub retried: bool,
}

/// Applies the account boundaries, trims what is left and builds the request. The boundary runs
/// here, before any engine code sees an item.
pub fn prepare(
    engine: &dyn Engine,
    task: &Task,
    policy: &Policy,
    prices: &PriceTable,
) -> Result<Prepared> {
    let engine = engine.info();
    if let Some(schema) = &task.schema {
        compile(schema)?;
    }
    let allowed: Vec<&Item> = task
        .items
        .iter()
        .filter(|item| policy.allows(engine.class, item))
        .collect();
    if allowed.is_empty() && !task.items.is_empty() {
        return Err(Error::NothingAllowed);
    }
    let mut accounts: Vec<String> = allowed
        .iter()
        .filter_map(|i| match &i.origin {
            crate::task::Origin::Account(id) => Some(id.clone()),
            crate::task::Origin::Local => None,
        })
        .collect();
    accounts.sort();
    accounts.dedup();
    let local_items = allowed
        .iter()
        .any(|i| matches!(i.origin, crate::task::Origin::Local));
    let request = prompt::build(task, &allowed);
    let bytes = request.system.len() + request.messages.iter().map(|m| m.text.len()).sum::<usize>();
    let estimate = estimate(
        prices,
        &engine.model,
        bytes,
        task.max_output_tokens,
        task.schema.is_some(),
    );
    Ok(Prepared {
        items_sent: allowed.len(),
        items_dropped: task.items.len() - allowed.len(),
        accounts,
        local_items,
        estimate,
        engine,
        request,
    })
}

/// Sends a prepared request, checks a machine-read answer against its schema (one retry with the
/// error on a mismatch) and writes the log entry. There is no fallback to another engine, and a
/// request goes only to the engine it was filtered for.
pub async fn execute(
    engine: &dyn Engine,
    prepared: &Prepared,
    prices: &PriceTable,
    log: &dyn AiLog,
    sink: Option<TextSink<'_>>,
) -> Result<TaskResult> {
    let info = &prepared.engine;
    if engine.info() != *info {
        return Err(Error::WrongEngine);
    }
    let mut calls = Vec::new();
    let outcome = attempt(engine, &prepared.request, &mut calls, sink).await;
    let mut usage = Usage::default();
    for call in &calls {
        usage.add(*call);
    }
    // The rate card is chosen per request, so each call is priced alone.
    let cost = calls
        .iter()
        .map(|c| prices.cost(&info.model, *c))
        .sum::<Option<f64>>();
    log.record(LogEntry {
        time: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        class: info.class,
        engine: info.name.clone(),
        model: info.model.clone(),
        task: prepared.request.task.clone(),
        items: prepared.items_sent,
        accounts: prepared.accounts.clone(),
        tokens_in: usage.input_tokens,
        tokens_out: usage.output_tokens,
        cost_usd: cost,
        outcome: match &outcome {
            Ok(r) if r.retried => "ok_after_retry".to_string(),
            Ok(_) => "ok".to_string(),
            Err(e) => e.code().to_string(),
        },
    });
    outcome.map(|mut r| {
        r.usage = usage;
        r.cost_usd = cost;
        r
    })
}

async fn attempt(
    engine: &dyn Engine,
    request: &Request,
    calls: &mut Vec<Usage>,
    sink: Option<TextSink<'_>>,
) -> Result<TaskResult> {
    let Some(schema) = &request.schema else {
        let answer = engine.complete(request, sink).await?;
        calls.push(answer.usage);
        return Ok(result(answer, None, false));
    };
    let validator = compile(schema)?;
    let first = engine.complete(request, None).await?;
    calls.push(first.usage);
    let problem = match check(&validator, &first.text) {
        Ok(json) => return Ok(result(first, Some(json), false)),
        Err(problem) => problem,
    };
    let again = prompt::with_correction(request, &first.text, &problem);
    let second = engine.complete(&again, None).await?;
    calls.push(second.usage);
    match check(&validator, &second.text) {
        Ok(json) => Ok(result(second, Some(json), true)),
        Err(problem) => Err(Error::SchemaMismatch(problem)),
    }
}

fn result(answer: Answer, json: Option<Value>, retried: bool) -> TaskResult {
    TaskResult {
        text: answer.text,
        json,
        usage: answer.usage,
        cost_usd: None,
        allowance: answer.allowance,
        retried,
    }
}

fn compile(schema: &Value) -> Result<Validator> {
    jsonschema::validator_for(schema).map_err(|e| Error::InvalidSchema(e.to_string()))
}

fn check(validator: &Validator, text: &str) -> std::result::Result<Value, String> {
    let value = parse_json(text).map_err(|e| format!("not valid JSON ({e})"))?;
    let problems: Vec<String> = validator
        .iter_errors(&value)
        .take(3)
        .map(|e| e.to_string())
        .collect();
    if problems.is_empty() {
        Ok(value)
    } else {
        Err(problems.join("; "))
    }
}

/// Models sometimes wrap JSON in a code fence even when told not to.
fn parse_json(text: &str) -> serde_json::Result<Value> {
    let t = text.trim();
    let unfenced = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .and_then(|rest| rest.trim_end().strip_suffix("```"))
        .unwrap_or(t);
    serde_json::from_str(unfenced.trim())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use serde_json::json;

    use super::*;
    use crate::engine::{EngineClass, Role};
    use crate::log::MemoryLog;
    use crate::task::{ItemKind, Origin};

    struct Scripted {
        class: EngineClass,
        name: &'static str,
        model: &'static str,
        answers: Mutex<VecDeque<Result<Answer>>>,
        seen: Mutex<Vec<Request>>,
    }

    impl Scripted {
        fn named(class: EngineClass, name: &'static str, model: &'static str) -> Scripted {
            Scripted {
                name,
                model,
                ..Scripted::new(class, vec![])
            }
        }

        fn new(class: EngineClass, answers: Vec<Result<Answer>>) -> Scripted {
            Scripted {
                class,
                name: "scripted",
                model: "claude-haiku-5-5",
                answers: Mutex::new(answers.into()),
                seen: Mutex::default(),
            }
        }
    }

    #[async_trait]
    impl Engine for Scripted {
        fn info(&self) -> EngineInfo {
            EngineInfo {
                class: self.class,
                name: self.name.into(),
                model: self.model.into(),
            }
        }

        async fn complete(&self, request: &Request, _: Option<TextSink<'_>>) -> Result<Answer> {
            self.seen.lock().unwrap().push(request.clone());
            self.answers.lock().unwrap().pop_front().unwrap()
        }
    }

    fn said(text: &str) -> Result<Answer> {
        Ok(Answer {
            text: text.into(),
            usage: Usage {
                input_tokens: 1000,
                output_tokens: 10,
            },
            allowance: None,
        })
    }

    fn item(origin: Origin, text: &str) -> Item {
        Item {
            kind: ItemKind::Mail,
            origin,
            decrypted: false,
            title: "t".into(),
            text: text.into(),
        }
    }

    fn task(items: Vec<Item>, schema: Option<Value>) -> Task {
        Task {
            name: "sort".into(),
            instructions: "Sort.".into(),
            items,
            schema,
            size_limit: 10_000,
            max_output_tokens: 200,
        }
    }

    fn schema() -> Value {
        json!({"type": "object", "required": ["folder"], "properties": {"folder": {"type": "string"}}})
    }

    fn policy(accounts: &[&str], local: bool) -> Policy {
        Policy {
            cloud_accounts: accounts.iter().map(|s| s.to_string()).collect(),
            cloud_local_items: local,
        }
    }

    #[tokio::test]
    async fn a_valid_answer_passes_without_a_retry() {
        let engine = Scripted::new(EngineClass::Local, vec![said(r#"{"folder":"Bills"}"#)]);
        let t = task(vec![], Some(schema()));
        let prices = PriceTable::builtin();
        let prepared = prepare(&engine, &t, &Policy::default(), &prices).unwrap();
        let log = MemoryLog::default();
        let r = execute(&engine, &prepared, &prices, &log, None)
            .await
            .unwrap();
        assert_eq!(r.json.unwrap()["folder"], "Bills");
        assert!(!r.retried);
        assert_eq!(engine.seen.lock().unwrap().len(), 1);
        assert_eq!(log.entries()[0].outcome, "ok");
    }

    #[tokio::test]
    async fn a_mismatch_retries_once_with_the_error() {
        let engine = Scripted::new(
            EngineClass::Local,
            vec![
                said(r#"{"folder": 3}"#),
                said("```json\n{\"folder\":\"Bills\"}\n```"),
            ],
        );
        let t = task(vec![], Some(schema()));
        let prices = PriceTable::builtin();
        let prepared = prepare(&engine, &t, &Policy::default(), &prices).unwrap();
        let log = MemoryLog::default();
        let r = execute(&engine, &prepared, &prices, &log, None)
            .await
            .unwrap();
        assert!(r.retried);
        assert_eq!(r.usage.input_tokens, 2000);
        let seen = engine.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        let last = seen[1].messages.last().unwrap();
        assert_eq!(last.role, Role::User);
        assert!(last.text.contains("did not match"));
        assert_eq!(log.entries()[0].outcome, "ok_after_retry");
    }

    #[tokio::test]
    async fn two_mismatches_are_an_error_and_not_a_third_try() {
        let engine = Scripted::new(
            EngineClass::Local,
            vec![said("not json"), said(r#"{"other":1}"#)],
        );
        let t = task(vec![], Some(schema()));
        let prices = PriceTable::builtin();
        let prepared = prepare(&engine, &t, &Policy::default(), &prices).unwrap();
        let log = MemoryLog::default();
        let err = execute(&engine, &prepared, &prices, &log, None)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::SchemaMismatch(_)));
        assert_eq!(engine.seen.lock().unwrap().len(), 2);
        let entry = &log.entries()[0];
        assert_eq!(entry.outcome, "schema_mismatch");
        assert_eq!(entry.tokens_in, 2000);
    }

    #[tokio::test]
    async fn an_engine_error_is_returned_and_logged_not_swapped_for_another() {
        let engine = Scripted::new(EngineClass::Hosted, vec![Err(Error::AllowanceUsed)]);
        let t = task(vec![], None);
        let prices = PriceTable::builtin();
        let prepared = prepare(&engine, &t, &Policy::default(), &prices).unwrap();
        let log = MemoryLog::default();
        let err = execute(&engine, &prepared, &prices, &log, None)
            .await
            .unwrap_err();
        assert_eq!(err, Error::AllowanceUsed);
        assert_eq!(log.entries()[0].outcome, "allowance_used");
    }

    #[test]
    fn a_bad_schema_is_refused_before_sending() {
        let t = task(vec![], Some(json!({"type": 12})));
        let info = Scripted::named(EngineClass::Local, "x", "m");
        let err = prepare(&info, &t, &Policy::default(), &PriceTable::builtin()).unwrap_err();
        assert!(matches!(err, Error::InvalidSchema(_)));
    }

    fn mixed_items() -> Vec<Item> {
        vec![
            item(Origin::Account("work".into()), "WORKSECRET"),
            item(Origin::Account("home".into()), "HOMESECRET"),
            item(Origin::Local, "LOCALSECRET"),
            Item {
                decrypted: true,
                ..item(Origin::Account("work".into()), "DECRYPTEDSECRET")
            },
        ]
    }

    fn body_of(p: &Prepared) -> String {
        let r = p.request();
        format!(
            "{}{}",
            r.system,
            r.messages
                .iter()
                .map(|m| m.text.as_str())
                .collect::<String>()
        )
    }

    #[test]
    fn a_hosted_request_holds_only_allowed_accounts() {
        let info = Scripted::named(EngineClass::Hosted, "alazy", "claude-haiku-5-5");
        let t = task(mixed_items(), None);
        let p = prepare(&info, &t, &policy(&["work"], false), &PriceTable::builtin()).unwrap();
        let body = body_of(&p);
        assert!(body.contains("WORKSECRET"));
        for secret in ["HOMESECRET", "LOCALSECRET", "DECRYPTEDSECRET"] {
            assert!(!body.contains(secret), "{secret} reached the request");
        }
        assert_eq!((p.items_sent(), p.items_dropped()), (1, 3));
        assert_eq!(p.accounts(), vec!["work"]);
    }

    #[test]
    fn local_items_go_to_a_cloud_engine_only_when_allowed() {
        let info = Scripted::named(EngineClass::Cloud, "openai", "m");
        let t = task(mixed_items(), None);
        let none = prepare(&info, &t, &policy(&["work"], false), &PriceTable::builtin()).unwrap();
        assert!(!body_of(&none).contains("LOCALSECRET"));
        let some = prepare(&info, &t, &policy(&["work"], true), &PriceTable::builtin()).unwrap();
        assert!(body_of(&some).contains("LOCALSECRET"));
        assert!(!body_of(&some).contains("DECRYPTEDSECRET"));
    }

    #[test]
    fn a_local_engine_reads_everything() {
        let info = Scripted::named(EngineClass::Local, "ollama", "m");
        let t = task(mixed_items(), None);
        let p = prepare(&info, &t, &Policy::default(), &PriceTable::builtin()).unwrap();
        assert_eq!(p.items_sent(), 4);
    }

    #[test]
    fn nothing_is_sent_when_every_item_is_filtered_out() {
        let info = Scripted::named(EngineClass::Hosted, "alazy", "claude-haiku-5-5");
        let t = task(vec![item(Origin::Local, "LOCALSECRET")], None);
        let err = prepare(&info, &t, &Policy::default(), &PriceTable::builtin()).unwrap_err();
        assert_eq!(err, Error::NothingAllowed);
    }

    #[tokio::test]
    async fn the_log_has_counts_and_accounts_but_no_text() {
        let engine = Scripted::new(EngineClass::Hosted, vec![said("PRIVATE ANSWER")]);
        let t = task(
            vec![item(Origin::Account("work".into()), "WORKSECRET")],
            None,
        );
        let prices = PriceTable::builtin();
        let prepared = prepare(&engine, &t, &policy(&["work"], false), &prices).unwrap();
        let log = MemoryLog::default();
        execute(&engine, &prepared, &prices, &log, None)
            .await
            .unwrap();
        let entry = &log.entries()[0];
        assert_eq!(entry.items, 1);
        assert_eq!(entry.accounts, vec!["work"]);
        assert_eq!((entry.tokens_in, entry.tokens_out), (1000, 10));
        assert!(entry.cost_usd.unwrap() > 0.0);
        let dump = format!("{entry:?}");
        assert!(!dump.contains("WORKSECRET") && !dump.contains("PRIVATE ANSWER"));
    }

    #[tokio::test]
    async fn a_request_filtered_for_a_local_engine_is_not_sent_to_another() {
        let local = Scripted::named(EngineClass::Local, "builtin", "m");
        let hosted = Scripted::new(EngineClass::Hosted, vec![said("x")]);
        let t = task(mixed_items(), None);
        let prices = PriceTable::builtin();
        let prepared = prepare(&local, &t, &Policy::default(), &prices).unwrap();
        let log = MemoryLog::default();
        let err = execute(&hosted, &prepared, &prices, &log, None)
            .await
            .unwrap_err();
        assert_eq!(err, Error::WrongEngine);
        assert!(hosted.seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn each_attempt_is_priced_at_its_own_rate_card() {
        let call = |text: &str, input_tokens| {
            Ok(Answer {
                text: text.into(),
                usage: Usage {
                    input_tokens,
                    output_tokens: 0,
                },
                allowance: None,
            })
        };
        let engine = Scripted::new(
            EngineClass::Hosted,
            vec![call("nope", 60_000), call(r#"{"folder":"Bills"}"#, 61_000)],
        );
        let t = task(vec![], Some(schema()));
        let prices = PriceTable::builtin();
        let prepared = prepare(&engine, &t, &Policy::default(), &prices).unwrap();
        let r = execute(&engine, &prepared, &prices, &MemoryLog::default(), None)
            .await
            .unwrap();
        let want = 121_000.0 * 0.10 / 1e6;
        assert!((r.cost_usd.unwrap() - want).abs() < 1e-9);
    }
}
