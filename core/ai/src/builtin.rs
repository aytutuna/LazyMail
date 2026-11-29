//! The built-in engine: llama.cpp in this process. Answers with a schema are held to it by a
//! grammar made from the schema, so the model can only write what validates. Sampling is
//! greedy (temperature 0) and thinking is off.

use std::num::NonZeroU32;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaChatTemplate, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use tokio::sync::mpsc;

use crate::engine::{Answer, Engine, EngineClass, EngineInfo, Request, Role, TextSink, Usage};
use crate::error::{Error, Result};
use crate::memory::{kv_bytes_per_token, plan_load, Gpu, Hardware};

/// Ends the generation when the caller stops waiting for it.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn backend() -> Result<&'static LlamaBackend> {
    static BACKEND: OnceLock<std::result::Result<LlamaBackend, String>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            #[cfg(feature = "dynamic-backends")]
            load_backends()?;
            let mut backend = LlamaBackend::init().map_err(|e| e.to_string())?;
            backend.void_logs();
            Ok(backend)
        })
        .as_ref()
        .map_err(|e| Error::ModelLoad(e.clone()))
}

/// The folder the ggml backend libraries were loaded from.
#[cfg(feature = "dynamic-backends")]
static BACKENDS_FROM: OnceLock<std::path::PathBuf> = OnceLock::new();

/// ggml loads every `ggml-*.dll` it finds when llama_backend_init finds its registry empty: in a
/// folder compiled into ggml (the build machine's), in the program's folder and in the current
/// directory, and a library there runs inside this process. Filling the registry from the
/// program's own folder first keeps that search from ever running; with nothing found the engine
/// refuses to start instead of searching.
#[cfg(feature = "dynamic-backends")]
fn load_backends() -> std::result::Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("the program has no folder")?;
    let mut from = dir.to_path_buf();
    load_backends_from(dir)?;
    if reg_count() == 0 {
        if let Some(built) = build_folder() {
            from = built.into();
            load_backends_from(&from)?;
        }
    }
    if reg_count() == 0 {
        return Err(format!(
            "no ggml backend library was found in {}",
            dir.display()
        ));
    }
    let _ = BACKENDS_FROM.set(from);
    Ok(())
}

/// Only tests and tools run from a build folder may use the backends cargo built.
#[cfg(all(feature = "dynamic-backends", any(test, feature = "dev-backends")))]
fn build_folder() -> Option<&'static str> {
    llama_cpp_sys_2::BACKENDS_DIR
}

#[cfg(all(feature = "dynamic-backends", not(any(test, feature = "dev-backends"))))]
fn build_folder() -> Option<&'static str> {
    None
}

#[cfg(feature = "dynamic-backends")]
fn load_backends_from(dir: &Path) -> std::result::Result<(), String> {
    if dir.to_str().is_none() {
        return Err("the program's folder is not valid text".into());
    }
    llama_cpp_2::llama_backend::load_backends_from_path(dir);
    Ok(())
}

#[cfg(feature = "dynamic-backends")]
fn reg_count() -> usize {
    unsafe { llama_cpp_sys_2::ggml_backend_reg_count() }
}

/// What ggml has loaded: used by the command line check and the tests.
#[derive(Debug, Clone)]
pub struct BackendReport {
    /// The folder the libraries came from; `None` when the backends are built in.
    pub from: Option<std::path::PathBuf>,
    pub backends: Vec<String>,
    /// Name and description of each device.
    pub devices: Vec<String>,
}

pub fn backend_report() -> Result<BackendReport> {
    use std::ffi::CStr;

    backend()?;
    let text = |p: *const std::os::raw::c_char| {
        if p.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    };
    let mut backends = Vec::new();
    let mut devices = Vec::new();
    unsafe {
        for i in 0..llama_cpp_sys_2::ggml_backend_reg_count() {
            let reg = llama_cpp_sys_2::ggml_backend_reg_get(i);
            backends.push(text(llama_cpp_sys_2::ggml_backend_reg_name(reg)));
        }
        for i in 0..llama_cpp_sys_2::ggml_backend_dev_count() {
            let dev = llama_cpp_sys_2::ggml_backend_dev_get(i);
            devices.push(format!(
                "{} ({})",
                text(llama_cpp_sys_2::ggml_backend_dev_name(dev)),
                text(llama_cpp_sys_2::ggml_backend_dev_description(dev))
            ));
        }
    }
    Ok(BackendReport {
        #[cfg(feature = "dynamic-backends")]
        from: BACKENDS_FROM.get().cloned(),
        #[cfg(not(feature = "dynamic-backends"))]
        from: None,
        backends,
        devices,
    })
}

/// The hardware as the built-in engine can use it: a build without a GPU backend never offloads,
/// so a big card must not raise the model size recommended to the person.
pub fn usable_hardware() -> Hardware {
    let mut hardware = Hardware::probe();
    if !backend().is_ok_and(|b| b.supports_gpu_offload()) {
        hardware.gpu = Gpu::None;
    }
    hardware
}

struct Loaded {
    model: LlamaModel,
    template: Option<LlamaChatTemplate>,
    /// The template has a thinking mode; an empty thinking block is written to skip it.
    skips_thinking: bool,
    /// Most tokens of prompt and answer together.
    context: u32,
    on_gpu: bool,
    /// One request at a time: the memory plan sized a single context, and each request makes its
    /// own.
    busy: Mutex<()>,
}

/// A model loaded into memory. Cloning shares the model.
#[derive(Clone)]
pub struct Builtin {
    loaded: Arc<Loaded>,
    label: String,
}

impl Builtin {
    /// Loads a GGUF file. This reads the whole model and blocks, so call it from a blocking
    /// thread. The memory plan decides whether it runs on the GPU and how large the context is,
    /// up to `wanted_context`.
    pub fn load(
        path: &Path,
        label: &str,
        hardware: &Hardware,
        wanted_context: u32,
    ) -> Result<Builtin> {
        let backend = backend()?;
        let bytes = std::fs::metadata(path)
            .map_err(|e| Error::ModelLoad(e.to_string()))?
            .len();

        // A load with the vocabulary only is cheap and gives the sizes the plan needs.
        let probe = LlamaModel::load_from_file(
            backend,
            path,
            &LlamaModelParams::default().with_vocab_only(true),
        )
        .map_err(|e| Error::ModelLoad(e.to_string()))?;
        let (kv, trained) = sizes(&probe);
        drop(probe);

        let mut hardware = *hardware;
        if !backend.supports_gpu_offload() {
            hardware.gpu = Gpu::None;
        }
        let plan = plan_load(&hardware, bytes, kv, wanted_context.min(trained))
            .map_err(|_| Error::NotEnoughMemory)?;

        let params = model_params(plan.on_gpu)?;
        let model = LlamaModel::load_from_file(backend, path, &params)
            .map_err(|e| Error::ModelLoad(e.to_string()))?;
        let template = model.chat_template(None).ok();
        let skips_thinking = template
            .as_ref()
            .and_then(|t| {
                t.to_str()
                    .ok()
                    .map(|s| s.contains("<think>") || s.contains("enable_thinking"))
            })
            .unwrap_or(false);
        Ok(Builtin {
            loaded: Arc::new(Loaded {
                model,
                template,
                skips_thinking,
                context: plan.context,
                on_gpu: plan.on_gpu,
                busy: Mutex::new(()),
            }),
            label: label.to_string(),
        })
    }

    pub fn context_tokens(&self) -> u32 {
        self.loaded.context
    }

    pub fn runs_on_gpu(&self) -> bool {
        self.loaded.on_gpu
    }
}

/// A model that is not planned for the GPU gets no GPU device at all, so a Vulkan or Metal build
/// cannot touch the card either.
fn model_params(on_gpu: bool) -> Result<LlamaModelParams> {
    let params = LlamaModelParams::default();
    if on_gpu {
        return Ok(params.with_n_gpu_layers(999));
    }
    params
        .with_n_gpu_layers(0)
        .with_devices(&[])
        .map_err(|e| Error::ModelLoad(e.to_string()))
}

/// Without the GPU plan, llama.cpp would still send large prompt batches and the cache to the
/// GPU by default.
fn context_params(on_gpu: bool, n_ctx: u32, n_batch: u32, threads: i32) -> LlamaContextParams {
    LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(n_ctx))
        .with_n_batch(n_batch)
        .with_n_ubatch(n_batch)
        .with_n_threads(threads)
        .with_n_threads_batch(threads)
        .with_op_offload(on_gpu)
        .with_offload_kqv(on_gpu)
}

/// The cache size per token and the longest context the model was trained for, from the file's
/// metadata: a load with the vocabulary only has no layers to ask.
fn sizes(model: &LlamaModel) -> (u64, u32) {
    let arch = model
        .meta_val_str("general.architecture")
        .unwrap_or_default();
    let number = |key: &str| {
        model
            .meta_val_str(&format!("{arch}.{key}"))
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
    };
    let heads = number("attention.head_count").unwrap_or(1).max(1);
    let kv_heads = number("attention.head_count_kv").unwrap_or(heads).max(1);
    let head_dim = number("attention.key_length")
        .or_else(|| Some(number("embedding_length")? / heads))
        .unwrap_or(128);
    let kv = kv_bytes_per_token(number("block_count").unwrap_or(128), kv_heads, head_dim);
    let trained = number("context_length")
        .unwrap_or(4096)
        .clamp(1, u32::MAX as u64) as u32;
    (kv, trained)
}

fn prompt_text(loaded: &Loaded, request: &Request) -> Result<String> {
    if let Some(template) = &loaded.template {
        let message = |role: &str, text: &str| {
            LlamaChatMessage::new(role.to_string(), text.to_string())
                .map_err(|_| Error::Refused("the text holds a null byte".into()))
        };
        let mut chat = vec![message("system", &request.system)?];
        for m in &request.messages {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            chat.push(message(role, &m.text)?);
        }
        if let Ok(mut text) = loaded.model.apply_chat_template(template, &chat, true) {
            if loaded.skips_thinking {
                skip_thinking(&mut text);
            }
            return Ok(text);
        }
    }
    // A model without a usable template just continues the text.
    let mut text = format!("{}\n\n", request.system);
    for m in &request.messages {
        text.push_str(&m.text);
        text.push('\n');
    }
    Ok(text)
}

/// Closes the thinking block, which some templates have already opened.
fn skip_thinking(prompt: &mut String) {
    if prompt.trim_end().ends_with("<think>") {
        if !prompt.ends_with('\n') {
            prompt.push('\n');
        }
        prompt.push_str("\n</think>\n\n");
    } else {
        prompt.push_str("<think>\n\n</think>\n\n");
    }
}

fn sampler(loaded: &Loaded, request: &Request) -> Result<LlamaSampler> {
    let mut chain = Vec::new();
    if let Some(schema) = &request.schema {
        let grammar = llama_cpp_2::json_schema_to_grammar(&schema.to_string())
            .map_err(|e| Error::InvalidSchema(e.to_string()))?;
        chain.push(
            LlamaSampler::grammar(&loaded.model, &grammar, "root")
                .map_err(|e| Error::InvalidSchema(e.to_string()))?,
        );
    }
    chain.push(LlamaSampler::greedy());
    Ok(LlamaSampler::chain_simple(chain))
}

/// Runs one request to the end, sending text as it is made. Runs on a blocking thread.
fn generate(
    loaded: &Loaded,
    request: &Request,
    tx: &mpsc::UnboundedSender<String>,
    stop: &AtomicBool,
) -> Result<Answer> {
    let backend = backend()?;
    let _turn = loaded.busy.lock().unwrap_or_else(|e| e.into_inner());
    if stop.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let model = &loaded.model;
    let vocab = model.vocab();
    let prompt = prompt_text(loaded, request)?;
    let tokens = vocab.tokenize(prompt.as_bytes(), vocab.should_add_bos(), true);
    let prompt_len = tokens.len() as u32;
    if prompt_len == 0 || prompt_len >= loaded.context {
        return Err(Error::PromptTooLong);
    }
    let room = loaded.context - prompt_len;
    let budget = request.max_output_tokens.min(room);
    let cut_by_context = budget < request.max_output_tokens;

    let n_ctx = (prompt_len + budget)
        .next_multiple_of(256)
        .min(loaded.context.max(256));
    let n_batch = n_ctx.min(2048);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as i32;
    let params = context_params(loaded.on_gpu, n_ctx, n_batch, threads);
    let mut ctx = model
        .new_context(backend, params)
        .map_err(|e| Error::ModelLoad(e.to_string()))?;
    let mut sampler = sampler(loaded, request)?;

    let down = |what: &str, e: &dyn std::fmt::Display| Error::EngineDown(format!("{what}: {e}"));
    let mut batch = LlamaBatch::new(n_batch as usize, 1);
    let mut position = 0i32;
    for chunk in tokens.chunks(n_batch as usize) {
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        batch.clear();
        for (i, token) in chunk.iter().enumerate() {
            let last = position as usize + i + 1 == tokens.len();
            batch
                .add(*token, position + i as i32, &[0], last)
                .map_err(|e| down("batch", &e))?;
        }
        ctx.decode(&mut batch).map_err(|e| down("decoding", &e))?;
        position += chunk.len() as i32;
    }

    let mut text = String::new();
    let mut pending: Vec<u8> = Vec::new();
    let mut generated = 0u32;
    let mut finished = false;
    while generated < budget {
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let token = sampler.sample(&ctx, -1);
        if vocab.is_eog(token) {
            finished = true;
            break;
        }
        generated += 1;
        pending.extend(vocab.token_to_piece(token, false, None));
        let piece = take_valid(&mut pending);
        if !piece.is_empty() {
            text.push_str(&piece);
            let _ = tx.send(piece);
        }
        batch.clear();
        batch
            .add(token, position, &[0], true)
            .map_err(|e| down("batch", &e))?;
        ctx.decode(&mut batch).map_err(|e| down("decoding", &e))?;
        position += 1;
    }
    if !pending.is_empty() {
        let rest = String::from_utf8_lossy(&pending).into_owned();
        text.push_str(&rest);
        let _ = tx.send(rest);
    }
    if !finished && (request.schema.is_some() || cut_by_context) {
        return Err(Error::CutOff);
    }
    Ok(Answer {
        text,
        usage: Usage {
            input_tokens: u64::from(prompt_len),
            output_tokens: u64::from(generated),
        },
        allowance: None,
    })
}

/// Takes the complete characters off the front; a character cut in half waits for its rest.
fn take_valid(pending: &mut Vec<u8>) -> String {
    match std::str::from_utf8(pending) {
        Ok(s) => {
            let out = s.to_string();
            pending.clear();
            out
        }
        Err(e) => {
            let valid = e.valid_up_to();
            let skip = e.error_len().unwrap_or(0);
            let mut out = String::from_utf8_lossy(&pending[..valid]).into_owned();
            if skip > 0 {
                out.push('\u{fffd}');
            }
            pending.drain(..valid + skip);
            out
        }
    }
}

#[async_trait]
impl Engine for Builtin {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            class: EngineClass::Local,
            name: "Built-in".to_string(),
            model: self.label.clone(),
        }
    }

    async fn complete(&self, request: &Request, mut sink: Option<TextSink<'_>>) -> Result<Answer> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let _guard = StopOnDrop(stop.clone());
        let loaded = self.loaded.clone();
        let request = request.clone();
        let task = tokio::task::spawn_blocking(move || generate(&loaded, &request, &tx, &stop));
        while let Some(piece) = rx.recv().await {
            if let Some(sink) = &mut sink {
                sink(&piece);
            }
        }
        task.await
            .map_err(|e| Error::EngineDown(format!("the model stopped: {e}")))?
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod plan_tests {
    use super::*;

    #[test]
    fn a_cpu_plan_keeps_every_offload_off() {
        let p = context_params(false, 1024, 512, 4);
        assert!(!p.op_offload() && !p.offload_kqv());
        let p = context_params(true, 1024, 512, 4);
        assert!(p.op_offload() && p.offload_kqv());
    }

    #[test]
    fn a_cpu_plan_gives_the_model_no_gpu() {
        let p = model_params(false).unwrap();
        assert_eq!(p.n_gpu_layers(), 0);
        assert!(p.devices().is_empty());
    }

    #[test]
    fn a_template_that_opened_the_thinking_block_is_only_closed() {
        let mut a = "<|assistant|><think>\n".to_string();
        skip_thinking(&mut a);
        assert_eq!(a, "<|assistant|><think>\n\n</think>\n\n");
        let mut b = "<|assistant|>".to_string();
        skip_thinking(&mut b);
        assert_eq!(b, "<|assistant|><think>\n\n</think>\n\n");
    }
}

#[cfg(all(test, not(any(feature = "vulkan", feature = "metal"))))]
mod cpu_tests {
    use super::*;

    #[test]
    fn a_build_without_a_gpu_backend_reports_no_gpu() {
        assert_eq!(usable_hardware().gpu, Gpu::None);
    }
}
