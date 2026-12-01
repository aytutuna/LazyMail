use std::io::Read;

use clap::{Subcommand, ValueEnum};
use lazymail_core::{
    AiEngineSpec, AiEngineStatus, AiItem, AiItemKind, AiProvider, AiTaskRequest, AiTextListener,
    Core, LazyAccountTokens, TokenFailure,
};

use crate::{date, Failure};

#[derive(Subcommand)]
pub enum AiCmd {
    /// The hosted, built-in and added engines
    Engines,
    /// Look for Ollama and LM Studio on this computer
    Find,
    /// Add an engine that uses your own key or address
    Add {
        #[arg(value_enum)]
        provider: Kind,
        #[arg(long)]
        model: String,
        #[arg(long, default_value = "")]
        label: String,
        /// Needed for an OpenAI-style server
        #[arg(long)]
        address: Option<String>,
        /// Read the key from the first line of standard input
        #[arg(long)]
        key_stdin: bool,
        /// The plain-http network address is yours
        #[arg(long)]
        confirm_http: bool,
    },
    Remove {
        engine: String,
    },
    /// Choose the engine for a task name, or list the choices
    Task {
        name: Option<String>,
        /// Leave out to go back to the hosted engine
        engine: Option<String>,
    },
    /// Run one tiny task on an engine
    Test {
        engine: String,
    },
    /// Whether hosted and cloud engines may read an account's mail
    Allow {
        account: String,
        #[arg(value_enum)]
        answer: Option<Answer>,
    },
    /// Whether local calendars and to-dos may go to hosted and cloud engines
    AllowLocal {
        #[arg(value_enum)]
        answer: Option<Answer>,
    },
    /// Prepare a task and, once the cost has been shown, send it. Item text comes from standard
    /// input, one item per run.
    Run {
        #[arg(long)]
        task: String,
        #[arg(long)]
        instructions: String,
        /// The account the item came from; left out means a local item
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        engine: Option<String>,
        /// A JSON Schema file the answer must match
        #[arg(long)]
        schema: Option<std::path::PathBuf>,
        #[arg(long, default_value_t = 400)]
        max_output_tokens: u32,
        /// Send without asking after the plan is shown
        #[arg(long)]
        yes: bool,
    },
    /// Who would receive a task and what it could cost, without keeping it to send. Item text
    /// comes from standard input.
    Estimate {
        #[arg(long)]
        task: String,
        #[arg(long)]
        instructions: String,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        engine: Option<String>,
        #[arg(long, default_value_t = 400)]
        max_output_tokens: u32,
    },
    /// The AI log, newest first
    Log {
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    /// Estimated spend in a month such as 2026-11
    Cost {
        month: Option<String>,
    },
    ClearLog,
    /// The log as JSON on standard output
    ExportLog,
    /// What the hosted server last said was left
    Allowance,
    /// Memory, graphics card and the model size that fits
    Hardware,
    /// The model catalogue and the files on disk
    Models,
    Download {
        model: String,
    },
    /// Download a GGUF file from a Hugging Face link
    DownloadLink {
        link: String,
    },
    /// Load a downloaded model by id or file name
    Load {
        model: String,
    },
    LoadFile {
        path: String,
    },
    DeleteModel {
        model: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Kind {
    Openai,
    Anthropic,
    Gemini,
    Mistral,
    Openrouter,
    Server,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Answer {
    Yes,
    No,
}

/// The Lazy account's sign-in is the apps' business; the command line takes a token as given.
pub struct GivenToken(pub String);

impl LazyAccountTokens for GivenToken {
    fn bearer_token(&self) -> Result<String, TokenFailure> {
        Ok(self.0.clone())
    }
}

struct Stream;

impl AiTextListener for Stream {
    fn on_text(&self, piece: String) {
        print!("{piece}");
    }
}

pub fn ai(core: &Core, cmd: AiCmd) -> Result<(), Failure> {
    match cmd {
        AiCmd::Engines => {
            for e in core.ai_engines()? {
                let status = match e.status {
                    AiEngineStatus::Ready => "ready".to_string(),
                    AiEngineStatus::SignedOut => "signed out".to_string(),
                    AiEngineStatus::NeedsModel => "needs a model".to_string(),
                    AiEngineStatus::Unavailable { reason } => format!("unavailable: {reason}"),
                };
                println!(
                    "{:<8} {:?} {} ({}) {}{}",
                    e.id,
                    e.class,
                    e.label,
                    e.model,
                    status,
                    if e.has_key { ", key kept" } else { "" }
                );
            }
        }
        AiCmd::Find => {
            for s in core.ai_find_local_servers() {
                println!("{}: {} ({})", s.name, s.base, s.models.join(", "));
            }
        }
        AiCmd::Add {
            provider,
            model,
            label,
            address,
            key_stdin,
            confirm_http,
        } => {
            let key = if key_stdin {
                Some(crate::read_line()?)
            } else {
                None
            };
            let added = core.ai_add_engine(AiEngineSpec {
                provider: provider.into(),
                label,
                model,
                address,
                key,
                confirmed_plain_http: confirm_http,
            })?;
            println!("{} added as {:?}", added.id, added.class);
        }
        AiCmd::Remove { engine } => core.ai_remove_engine(engine)?,
        AiCmd::Task { name: None, .. } => {
            for t in core.ai_task_engines()? {
                println!("{} -> {}", t.task, t.engine_id);
            }
        }
        AiCmd::Task {
            name: Some(name),
            engine,
        } => core.ai_set_task_engine(name, engine)?,
        AiCmd::Test { engine } => {
            let r = core.ai_test_engine(engine)?;
            if r.ok {
                println!(
                    "ok: {} in, {} out, {} ms",
                    r.input_tokens, r.output_tokens, r.millis
                );
            } else {
                return Err(format!(
                    "{}: {}",
                    r.failure_code.unwrap_or_default(),
                    r.failure.unwrap_or_default()
                )
                .into());
            }
        }
        AiCmd::Allow {
            account,
            answer: None,
        } => {
            println!("{:?}", core.ai_account_allows_cloud(account)?)
        }
        AiCmd::Allow {
            account,
            answer: Some(a),
        } => core.ai_set_account_allows_cloud(account, matches!(a, Answer::Yes))?,
        AiCmd::AllowLocal { answer: None } => println!("{:?}", core.ai_local_items_to_cloud()?),
        AiCmd::AllowLocal { answer: Some(a) } => {
            core.ai_set_local_items_to_cloud(matches!(a, Answer::Yes))?
        }
        AiCmd::Run {
            task,
            instructions,
            account,
            engine,
            schema,
            max_output_tokens,
            yes,
        } => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            let plan = core.ai_prepare(AiTaskRequest {
                name: task,
                instructions,
                items: vec![AiItem {
                    kind: AiItemKind::Mail,
                    account_id: account,
                    decrypted: false,
                    title: String::new(),
                    text,
                }],
                schema_json: schema.map(std::fs::read_to_string).transpose()?,
                size_limit: 20_000,
                max_output_tokens,
                engine_id: engine,
            })?;
            eprintln!(
                "{} ({}), {:?}: {} item(s) sent, {} kept back, about {} tokens in, up to {} out, at most {}",
                plan.engine,
                plan.model,
                plan.class,
                plan.items_sent,
                plan.items_dropped,
                plan.input_tokens,
                plan.max_output_tokens,
                plan.max_cost_usd
                    .map_or("no known price".to_string(), |c| format!("${c:.4}")),
            );
            if !yes {
                core.ai_discard(plan.plan_id);
                return Err("not sent; run again with --yes to send it".into());
            }
            let answer = core.ai_run(plan.plan_id, Some(Box::new(Stream)))?;
            if answer.json.is_some() {
                println!("{}", answer.text);
            } else {
                println!();
            }
        }
        AiCmd::Estimate {
            task,
            instructions,
            account,
            engine,
            max_output_tokens,
        } => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            let e = core.ai_estimate(AiTaskRequest {
                name: task,
                instructions,
                items: vec![AiItem {
                    kind: AiItemKind::Mail,
                    account_id: account,
                    decrypted: false,
                    title: String::new(),
                    text,
                }],
                schema_json: None,
                size_limit: 20_000,
                max_output_tokens,
                engine_id: engine,
            })?;
            print_estimate(&e);
        }
        AiCmd::Log { limit, offset } => {
            for l in core.ai_log(offset, limit)? {
                println!(
                    "{}  {:<6} {} {}  {}  {} item(s)  {}/{} tokens  {}  {}",
                    date(l.time),
                    l.class,
                    l.engine,
                    l.model,
                    l.task,
                    l.items,
                    l.tokens_in,
                    l.tokens_out,
                    l.cost_usd.map_or("-".to_string(), |c| format!("${c:.4}")),
                    l.outcome
                );
            }
        }
        AiCmd::Cost { month } => {
            let c = core.ai_month_cost(month)?;
            println!(
                "{}: local ${:.4}, hosted ${:.4}, cloud ${:.4}",
                c.month, c.local, c.hosted, c.cloud
            );
        }
        AiCmd::ClearLog => core.ai_clear_log()?,
        AiCmd::ExportLog => println!("{}", core.ai_export_log()?),
        AiCmd::Allowance => match core.ai_hosted_allowance()? {
            Some(a) => println!(
                "{} left, resets {}",
                a.remaining_microusd
                    .map_or("no cap".to_string(), |m| format!("${:.4}", m as f64 / 1e6)),
                a.resets_at.map_or("-".to_string(), |t| date(t as i64))
            ),
            None => println!("the hosted server has not answered yet"),
        },
        AiCmd::Hardware => {
            println!("{:?}", core.ai_hardware()?);
            println!("recommended: {:?}", core.ai_recommended_tier()?);
        }
        AiCmd::Models => {
            for m in core.ai_models()? {
                println!(
                    "{:<28} {:>6} MB {}{}{}{}",
                    m.id,
                    m.bytes / 1_000_000,
                    if m.installed { "downloaded " } else { "" },
                    if m.loaded { "loaded " } else { "" },
                    if m.recommended { "recommended " } else { "" },
                    if m.in_catalogue {
                        &m.licence
                    } else {
                        "your own file"
                    }
                );
            }
        }
        AiCmd::Download { model } => core.ai_download_model(model)?,
        AiCmd::DownloadLink { link } => println!("{}", core.ai_download_link(link)?),
        AiCmd::Load { model } => print_loaded(core.ai_load_model(model)?),
        AiCmd::LoadFile { path } => print_loaded(core.ai_load_model_file(path)?),
        AiCmd::DeleteModel { model } => core.ai_delete_model(model)?,
    }
    Ok(())
}

pub fn print_estimate(e: &lazymail_core::AiEstimate) {
    println!(
        "{} ({}, {}), {:?}: {} item(s) sent, {} kept back, about {} tokens in, up to {} out, at most {}",
        if e.recipient.is_empty() { "-" } else { &e.recipient },
        e.engine,
        e.model,
        e.class,
        e.items_sent,
        e.items_dropped,
        e.input_tokens,
        e.max_output_tokens,
        e.max_cost_usd
            .map_or("no known price".to_string(), |c| format!("${c:.4}")),
    );
}

fn print_loaded(m: lazymail_core::AiLoadedModel) {
    println!(
        "{}: context {} tokens, {}",
        m.label,
        m.context_tokens,
        if m.on_gpu { "on the GPU" } else { "on the CPU" }
    );
    if m.licence_is_theirs {
        println!("this model is not in the catalogue; its licence is yours to follow");
    }
}

impl From<Kind> for AiProvider {
    fn from(k: Kind) -> Self {
        match k {
            Kind::Openai => AiProvider::OpenAi,
            Kind::Anthropic => AiProvider::Anthropic,
            Kind::Gemini => AiProvider::Gemini,
            Kind::Mistral => AiProvider::Mistral,
            Kind::Openrouter => AiProvider::OpenRouter,
            Kind::Server => AiProvider::OpenAiCompatible,
        }
    }
}
