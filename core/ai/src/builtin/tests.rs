//! These run a real model on the CPU. The model is a 39 MB MIT-licensed test model, fetched
//! once at a pinned revision and checksum into LAZYMAIL_AI_TEST_MODELS (or a temp folder).

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use serde_json::{json, Value};
use tokio::sync::OnceCell;

use super::*;
use crate::download::{download, Fetch};
use crate::log::MemoryLog;
use crate::memory::Gpu;
use crate::prices::PriceTable;
use crate::run::{execute, prepare};
use crate::task::{Item, ItemKind, Origin, Policy, Task};

const TEST_MODEL: &str = "stories15M_MOE-Q8_0.gguf";

async fn model_path() -> PathBuf {
    static PATH: OnceCell<PathBuf> = OnceCell::const_new();
    PATH.get_or_init(|| async {
        let dir = std::env::var_os("LAZYMAIL_AI_TEST_MODELS")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("lazymail-ai-test-models"));
        let fetch = Fetch {
            url: format!(
                "https://huggingface.co/ggml-org/stories15M_MOE/resolve/b6dd737497465570b5f5e962dbc9d9454ed1e0eb/{TEST_MODEL}"
            ),
            file_name: TEST_MODEL.to_string(),
            bytes: Some(39_390_272),
            sha256: Some("c7aa6863f9a4b3cdf19716e2c95622dcbd3bd06989324bf1ac8e60486ef8e881".into()),
            licence_is_theirs: false,
        };
        download(&fetch, &dir, &AtomicBool::new(false), &mut |_| {})
            .await
            .expect("the test model")
            .path
    })
    .await
    .clone()
}

fn cpu_only() -> Hardware {
    Hardware {
        gpu: Gpu::None,
        ram_total: 8 << 30,
        ram_free: 4 << 30,
    }
}

async fn load(wanted_context: u32) -> Builtin {
    let path = model_path().await;
    tokio::task::spawn_blocking(move || Builtin::load(&path, "test", &cpu_only(), wanted_context))
        .await
        .unwrap()
        .unwrap()
}

fn request(text: &str, schema: Option<Value>, max_output_tokens: u32) -> Request {
    Request {
        system: "Answer briefly.".into(),
        messages: vec![crate::engine::Message {
            role: Role::User,
            text: text.into(),
        }],
        schema,
        max_output_tokens,
        task: "test".into(),
    }
}

fn label_schema() -> Value {
    json!({
        "type": "object",
        "properties": {"label": {"enum": ["work", "personal", "other"]}, "urgent": {"type": "boolean"}},
        "required": ["label", "urgent"],
        "additionalProperties": false
    })
}

#[tokio::test]
async fn a_plain_answer_streams_and_counts_tokens() {
    let engine = load(512).await;
    let mut streamed = String::new();
    let mut sink = |s: &str| streamed.push_str(s);
    let answer = engine
        .complete(&request("Once upon a time", None, 24), Some(&mut sink))
        .await
        .unwrap();
    assert!(!answer.text.is_empty());
    assert_eq!(answer.text, streamed);
    assert!(answer.usage.input_tokens > 0);
    assert!(answer.usage.output_tokens > 0 && answer.usage.output_tokens <= 24);
    assert_eq!(engine.info().class, EngineClass::Local);
    assert!(!engine.runs_on_gpu());
}

/// Run with --ignored after CI has hidden vulkan-1.dll: ggml-vulkan.dll is in the folder but
/// cannot load, so the registry has no Vulkan backend, no GPU is found and the model still runs on
/// the CPU.
#[cfg(all(windows, feature = "vulkan"))]
#[tokio::test]
#[ignore]
async fn without_a_vulkan_loader_the_engine_runs_on_the_cpu() {
    let report = backend_report().unwrap();
    let from = report.from.expect("the backends were loaded from a folder");
    assert!(from.join("ggml-vulkan.dll").exists());
    assert!(
        !report
            .backends
            .iter()
            .any(|b| b.eq_ignore_ascii_case("vulkan")),
        "{:?}",
        report.backends
    );
    assert!(!report.backends.is_empty());
    assert_eq!(usable_hardware().gpu, Gpu::None);
    let path = model_path().await;
    let claims_a_card = Hardware {
        gpu: Gpu::Discrete {
            total: 24 << 30,
            free: 20 << 30,
        },
        ram_total: 8 << 30,
        ram_free: 4 << 30,
    };
    let engine =
        tokio::task::spawn_blocking(move || Builtin::load(&path, "test", &claims_a_card, 512))
            .await
            .unwrap()
            .unwrap();
    assert!(!engine.runs_on_gpu());
    let answer = engine
        .complete(&request("Once upon a time", None, 8), None)
        .await
        .unwrap();
    assert!(!answer.text.is_empty());
}

#[tokio::test]
async fn two_calls_on_one_model_run_one_after_the_other() {
    use std::sync::Mutex;

    let engine = load(512).await;
    let order = Mutex::new(Vec::new());
    let call = |who: u8| {
        let engine = engine.clone();
        let order = &order;
        async move {
            let mut sink = |_: &str| order.lock().unwrap().push(who);
            engine
                .complete(&request("Once upon a time", None, 24), Some(&mut sink))
                .await
                .unwrap()
        }
    };
    let (a, b) = tokio::join!(call(1), call(2));
    assert!(a.usage.output_tokens > 1 && b.usage.output_tokens > 1);
    let order = order.into_inner().unwrap();
    // Whichever started first finishes before the other writes a piece.
    let switches = order.windows(2).filter(|w| w[0] != w[1]).count();
    assert_eq!(switches, 1, "{order:?}");
}

#[tokio::test]
async fn temperature_zero_gives_the_same_answer_twice() {
    let engine = load(512).await;
    let a = engine
        .complete(&request("Once upon a time", None, 20), None)
        .await
        .unwrap();
    let b = engine
        .complete(&request("Once upon a time", None, 20), None)
        .await
        .unwrap();
    assert_eq!(a.text, b.text);
}

#[tokio::test]
async fn a_schema_answer_validates_even_from_a_model_that_cannot_follow_instructions() {
    let engine = load(1024).await;
    let answer = engine
        .complete(&request("Sort this mail.", Some(label_schema()), 60), None)
        .await
        .unwrap();
    let json: Value = serde_json::from_str(&answer.text).expect("the grammar makes valid JSON");
    assert!(jsonschema::is_valid(&label_schema(), &json), "{json}");
}

#[tokio::test]
async fn a_task_runs_through_the_boundary_validation_and_log() {
    let engine = load(1024).await;
    let task = Task {
        name: "sort".into(),
        instructions: "Pick a label.".into(),
        items: vec![
            Item {
                kind: ItemKind::Mail,
                origin: Origin::Account("a1".into()),
                decrypted: true,
                title: "Hello".into(),
                text: "Lunch tomorrow?".into(),
            },
            Item {
                kind: ItemKind::Mail,
                origin: Origin::Account("a2".into()),
                decrypted: false,
                title: "Report".into(),
                text: "The quarterly report is attached.".into(),
            },
        ],
        schema: Some(label_schema()),
        size_limit: 4000,
        max_output_tokens: 60,
    };
    let prices = PriceTable::builtin();
    // A local engine reads everything, decrypted mail included.
    let prepared = prepare(&engine, &task, &Policy::default(), &prices).unwrap();
    assert_eq!(prepared.items_sent(), 2);
    let log = MemoryLog::default();
    let result = execute(&engine, &prepared, &prices, &log, None)
        .await
        .unwrap();
    assert!(!result.retried);
    assert!(result.json.is_some());
    let entries = log.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].class, EngineClass::Local);
    assert_eq!(entries[0].outcome, "ok");
    assert!(entries[0].cost_usd.is_none());
}

#[tokio::test]
async fn a_prompt_longer_than_the_context_is_refused() {
    let engine = load(256).await;
    let long = "word ".repeat(2000);
    let err = engine
        .complete(&request(&long, None, 10), None)
        .await
        .unwrap_err();
    assert_eq!(err, Error::PromptTooLong);
}

#[tokio::test]
async fn a_schema_answer_cut_off_by_the_limit_is_an_error() {
    let engine = load(1024).await;
    let err = engine
        .complete(&request("Sort this mail.", Some(label_schema()), 3), None)
        .await
        .unwrap_err();
    assert_eq!(err, Error::CutOff);
}

#[tokio::test]
async fn a_schema_the_grammar_cannot_express_is_reported() {
    let engine = load(512).await;
    let err = engine
        .complete(
            &request("x", Some(json!({"$ref": "https://example.com/x.json"})), 10),
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidSchema(_)), "{err:?}");
}

#[test]
fn a_missing_or_broken_file_is_a_load_error() {
    let err = Builtin::load(
        std::path::Path::new("/no/such/model.gguf"),
        "x",
        &cpu_only(),
        512,
    )
    .err()
    .unwrap();
    assert!(matches!(err, Error::ModelLoad(_)));
    let dir = std::env::temp_dir().join(format!("lazymail-ai-broken-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("broken.gguf");
    std::fs::write(&file, b"this is not a model").unwrap();
    let err = Builtin::load(&file, "x", &cpu_only(), 512).err().unwrap();
    assert!(matches!(err, Error::ModelLoad(_)));
}

#[test]
fn a_model_that_does_not_fit_memory_is_not_loaded() {
    let tiny = Hardware {
        gpu: Gpu::None,
        ram_total: 1 << 30,
        ram_free: 100 << 20,
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let path = rt.block_on(model_path());
    let err = Builtin::load(&path, "x", &tiny, 1024).err().unwrap();
    assert_eq!(err, Error::NotEnoughMemory);
}

#[test]
fn half_a_character_waits_for_the_other_half() {
    let mut pending = "é".as_bytes()[..1].to_vec();
    assert_eq!(take_valid(&mut pending), "");
    pending.push("é".as_bytes()[1]);
    assert_eq!(take_valid(&mut pending), "é");
    assert!(pending.is_empty());
    let mut bad = vec![b'a', 0xff, b'b'];
    assert_eq!(take_valid(&mut bad), "a\u{fffd}");
    assert_eq!(take_valid(&mut bad), "b");
}

/// By hand, with a chat model such as a catalogue download:
/// LAZYMAIL_AI_MODEL_FILE=/path/Qwen3-1.7B-Q8_0.gguf cargo test -p lazymail-ai real_chat -- --nocapture
#[tokio::test]
async fn real_chat_model_answers_with_thinking_off() {
    let Some(path) = std::env::var_os("LAZYMAIL_AI_MODEL_FILE").map(PathBuf::from) else {
        return;
    };
    let hardware = Hardware::probe();
    let engine = tokio::task::spawn_blocking(move || Builtin::load(&path, "chat", &hardware, 4096))
        .await
        .unwrap()
        .unwrap();
    assert!(engine.loaded.skips_thinking);
    let schema = json!({
        "type": "object",
        "properties": {"label": {"enum": ["work", "personal", "other"]}},
        "required": ["label"],
        "additionalProperties": false
    });
    let ask = "Which label fits: \"Your team meeting moved to 3pm\"?";
    let answer = engine
        .complete(&request(ask, Some(schema.clone()), 40), None)
        .await
        .unwrap();
    println!(
        "{} ({} in, {} out)",
        answer.text, answer.usage.input_tokens, answer.usage.output_tokens
    );
    let json: Value = serde_json::from_str(&answer.text).unwrap();
    assert!(jsonschema::is_valid(&schema, &json));
    let plain = engine
        .complete(&request("Say hello in one short sentence.", None, 60), None)
        .await
        .unwrap();
    println!("{}", plain.text);
    assert!(!plain.text.contains("<think>"));
}

#[cfg(feature = "dynamic-backends")]
#[test]
fn the_backends_come_from_one_folder() {
    let report = backend_report().unwrap();
    assert!(report.from.is_some());
    assert!(!report.backends.is_empty());
}
