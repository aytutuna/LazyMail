//! An engine that sorts mail by the words in the sender's address and never leaves the process,
//! for the UI fixture and for tests of the automation. Built only with the `fixture` feature.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::engine::{Answer, Engine, EngineClass, EngineInfo, Request, TextSink, Usage};
use crate::error::Result;

pub struct Fixture {
    class: EngineClass,
}

impl Fixture {
    /// Answers like a model on this computer.
    pub fn local() -> Fixture {
        Fixture {
            class: EngineClass::Local,
        }
    }

    /// Answers like a person's own cloud key, with a model that has a price.
    pub fn cloud() -> Fixture {
        Fixture {
            class: EngineClass::Cloud,
        }
    }
}

const SORTS: &[(&str, &[&str])] = &[
    ("Receipts", &["shop", "receipt", "order"]),
    ("Newsletters", &["news", "digest"]),
    ("Banking", &["bank"]),
    ("Bills", &["bill", "utility"]),
    ("Promotions", &["sale", "promo", "deal"]),
    ("School", &["school", "campus"]),
    ("Personal", &["friend", "pal", "family"]),
    ("Work", &["work", "corp"]),
];

fn category(title: &str) -> &'static str {
    let title = title.to_lowercase();
    SORTS
        .iter()
        .find(|(_, words)| words.iter().any(|w| title.contains(w)))
        .map_or("Unsure", |(name, _)| name)
}

/// The number and title of every item in the request's user text.
fn items(text: &str) -> Vec<(u64, &str)> {
    text.split("<item n=\"")
        .skip(1)
        .filter_map(|part| {
            let n = part.split('"').next()?.parse().ok()?;
            let title = part.split("<title>").nth(1)?.split("</title>").next()?;
            Some((n, title))
        })
        .collect()
}

/// The cloud one calls the newsletter and promotion senders mixed, so a look has single emails to sort too.
fn answer_for(request: &Request, class: EngineClass) -> (String, usize) {
    let text = &request.messages[0].text;
    let items = items(text);
    let wants = |key: &str| {
        request
            .schema
            .as_ref()
            .is_some_and(|s| s["properties"].get(key).is_some())
    };
    let value: Value = if wants("senders") {
        let rows: Vec<Value> = items
            .iter()
            .map(|(n, t)| {
                let category = category(t);
                let mixed =
                    class == EngineClass::Cloud && matches!(category, "Newsletters" | "Promotions");
                json!({"n": n, "category": category, "mixed": mixed})
            })
            .collect();
        json!({ "senders": rows })
    } else if wants("emails") {
        let rows: Vec<Value> = items
            .iter()
            .map(|(n, t)| json!({"n": n, "category": category(t)}))
            .collect();
        json!({ "emails": rows })
    } else if request.schema.is_some() {
        json!({})
    } else {
        return ("ok".into(), items.len());
    };
    (value.to_string(), items.len())
}

#[async_trait]
impl Engine for Fixture {
    fn info(&self) -> EngineInfo {
        match self.class {
            EngineClass::Cloud => EngineInfo {
                class: EngineClass::Cloud,
                name: "Fixture cloud".into(),
                model: "claude-haiku-5-5".into(),
            },
            _ => EngineInfo {
                class: EngineClass::Local,
                name: "Fixture local".into(),
                model: "fixture".into(),
            },
        }
    }

    async fn complete(&self, request: &Request, _: Option<TextSink<'_>>) -> Result<Answer> {
        let (text, count) = answer_for(request, self.class);
        let sent: usize =
            request.system.len() + request.messages.iter().map(|m| m.text.len()).sum::<usize>();
        Ok(Answer {
            usage: Usage {
                input_tokens: (sent / 4) as u64,
                output_tokens: 10 + 12 * count as u64,
            },
            text,
            allowance: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::{Item, ItemKind, Origin, Task};
    use crate::{execute, prepare, MemoryLog, Policy, PriceTable};

    fn task(titles: &[&str]) -> Task {
        Task {
            name: "sort".into(),
            instructions: "Sort.".into(),
            items: titles
                .iter()
                .map(|t| Item {
                    kind: ItemKind::Mail,
                    origin: Origin::Account("a".into()),
                    decrypted: false,
                    title: t.to_string(),
                    text: "hello".into(),
                })
                .collect(),
            schema: Some(json!({
                "type": "object",
                "properties": {"senders": {"type": "array"}},
                "required": ["senders"]
            })),
            size_limit: 10_000,
            max_output_tokens: 200,
        }
    }

    #[tokio::test]
    async fn it_sorts_by_the_words_in_the_address() {
        let engine = Fixture::local();
        let prices = PriceTable::builtin();
        let prepared = prepare(
            &engine,
            &task(&["Shop <a@shop.test>", "Zed <z@z.test>"]),
            &Policy::default(),
            &prices,
        )
        .unwrap();
        let log = MemoryLog::default();
        let done = execute(&engine, &prepared, &prices, &log, None)
            .await
            .unwrap();
        let rows = done.json.unwrap()["senders"].clone();
        assert_eq!(rows[0]["category"], "Receipts");
        assert_eq!(rows[1]["category"], "Unsure");
        assert_eq!(done.cost_usd, None);
    }

    #[tokio::test]
    async fn the_cloud_one_has_a_price_and_needs_the_account_allowed() {
        let engine = Fixture::cloud();
        let prices = PriceTable::builtin();
        let task = task(&["News <n@news.test>"]);
        assert!(prepare(&engine, &task, &Policy::default(), &prices).is_err());
        let allowed = Policy {
            cloud_accounts: ["a".to_string()].into(),
            ..Policy::default()
        };
        let prepared = prepare(&engine, &task, &allowed, &prices).unwrap();
        let done = execute(&engine, &prepared, &prices, &MemoryLog::default(), None)
            .await
            .unwrap();
        assert!(done.cost_usd.unwrap() > 0.0);
    }
}
