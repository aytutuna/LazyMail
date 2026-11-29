//! The built-in engine: models kept under the data folder, downloaded with progress and loaded
//! into this process. Phones have no built-in engine yet, so the calls there say so.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lazymail_ai::{by_id, download, is_installed, Fetch, Gpu, Progress, CATALOGUE};

use super::*;

const MODELS_DIR: &str = "models";

#[cfg(not(any(
    target_os = "ios",
    target_os = "android",
    all(windows, target_arch = "aarch64")
)))]
mod loaded {
    use std::path::Path;
    use std::sync::Mutex;

    use lazymail_ai::{Builtin, Engine, Hardware};

    use crate::ai::{AiLoadedModel, BuiltinChoice};
    use crate::error::Result;
    use crate::shared::Shared;

    /// The most tokens of prompt and answer the built-in engine asks for; the memory plan may
    /// give less.
    // TODO: let the person choose the context size once the memory page is designed.
    const WANTED_CONTEXT: u32 = 8192;

    pub(crate) struct Loaded {
        engine: Builtin,
        path: String,
    }

    pub(crate) type Slot = Mutex<Option<Loaded>>;

    pub(crate) fn hardware() -> Hardware {
        lazymail_ai::usable_hardware()
    }

    impl Shared {
        pub(crate) fn builtin_available(&self) -> bool {
            true
        }

        /// Loads a model file and keeps it as the built-in engine's model.
        pub(super) async fn load_path(
            &self,
            path: &Path,
            label: &str,
            licence_is_theirs: bool,
        ) -> Result<AiLoadedModel> {
            let _loading = self.ai.builtin_load.lock().await;
            self.load_locked(path, label, licence_is_theirs).await
        }

        /// The caller holds `builtin_load`, so two loads never run at once. The old model is
        /// dropped first so both are never in memory together.
        async fn load_locked(
            &self,
            path: &Path,
            label: &str,
            licence_is_theirs: bool,
        ) -> Result<AiLoadedModel> {
            *self.ai.builtin.lock().unwrap() = None;
            let hardware = lazymail_ai::usable_hardware();
            let (p, l) = (path.to_path_buf(), label.to_string());
            let engine = tokio::task::spawn_blocking(move || {
                Builtin::load(&p, &l, &hardware, WANTED_CONTEXT)
            })
            .await
            .map_err(|e| self.ai_error(lazymail_ai::Error::ModelLoad(e.to_string())))?
            .map_err(|e| self.ai_error(e))?;
            let info = AiLoadedModel {
                label: label.to_string(),
                context_tokens: engine.context_tokens(),
                on_gpu: engine.runs_on_gpu(),
                licence_is_theirs,
            };
            self.ai_update(|config| {
                config.builtin = Some(BuiltinChoice {
                    path: path.to_string_lossy().into_owned(),
                    label: label.to_string(),
                    licence_is_theirs,
                });
                Ok(())
            })?;
            *self.ai.builtin.lock().unwrap() = Some(Loaded {
                engine,
                path: path.to_string_lossy().into_owned(),
            });
            Ok(info)
        }

        /// The loaded model, or the one chosen last time, loaded now.
        pub(crate) async fn builtin_engine(&self) -> Result<Box<dyn Engine>> {
            if let Some(l) = &*self.ai.builtin.lock().unwrap() {
                return Ok(Box::new(l.engine.clone()));
            }
            let _loading = self.ai.builtin_load.lock().await;
            if let Some(l) = &*self.ai.builtin.lock().unwrap() {
                return Ok(Box::new(l.engine.clone()));
            }
            let Some(choice) = self.ai_config()?.builtin else {
                return Err(
                    self.ai_error(lazymail_ai::Error::ModelLoad("no model is loaded".into()))
                );
            };
            self.load_locked(
                Path::new(&choice.path),
                &choice.label,
                choice.licence_is_theirs,
            )
            .await?;
            let slot = self.ai.builtin.lock().unwrap();
            let engine = slot.as_ref().expect("loaded above").engine.clone();
            Ok(Box::new(engine))
        }

        /// Drops the model from memory when it is the file at `path`.
        pub(super) fn unload_if(&self, path: &str) {
            let mut slot = self.ai.builtin.lock().unwrap();
            if slot.as_ref().is_some_and(|l| l.path == path) {
                *slot = None;
            }
        }
    }
}

#[cfg(any(
    target_os = "ios",
    target_os = "android",
    all(windows, target_arch = "aarch64")
))]
mod loaded {
    use std::path::Path;

    use lazymail_ai::Engine;

    use crate::ai::AiLoadedModel;
    use crate::error::{CoreError, Result};
    use crate::shared::Shared;

    pub(crate) type Slot = ();

    pub(crate) fn hardware() -> lazymail_ai::Hardware {
        lazymail_ai::Hardware::probe()
    }

    fn unsupported() -> CoreError {
        CoreError::Unsupported {
            detail: "the built-in engine is not available on this device".into(),
        }
    }

    impl Shared {
        pub(crate) fn builtin_available(&self) -> bool {
            false
        }

        pub(super) async fn load_path(&self, _: &Path, _: &str, _: bool) -> Result<AiLoadedModel> {
            Err(unsupported())
        }

        pub(crate) async fn builtin_engine(&self) -> Result<Box<dyn Engine>> {
            Err(unsupported())
        }

        pub(super) fn unload_if(&self, _: &str) {}
    }
}

pub(crate) use loaded::{hardware, Slot};

fn valid_file_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':']) && !name.starts_with('.')
}

impl Shared {
    fn models_dir(&self) -> PathBuf {
        self.dir.join(MODELS_DIR)
    }

    fn require_builtin(&self) -> Result<()> {
        if self.builtin_available() {
            Ok(())
        } else {
            Err(CoreError::Unsupported {
                detail: "the built-in engine is not available on this device".into(),
            })
        }
    }

    pub(super) fn builtin_info(&self, config: &Config) -> Option<AiEngineInfo> {
        self.builtin_available().then(|| AiEngineInfo {
            id: BUILTIN.into(),
            label: "Built-in".into(),
            class: AiEngineClass::Local,
            model: config
                .builtin
                .as_ref()
                .map(|b| b.label.clone())
                .unwrap_or_default(),
            provider: None,
            address: None,
            has_key: false,
            status: if config.builtin.is_some() {
                AiEngineStatus::Ready
            } else {
                AiEngineStatus::NeedsModel
            },
        })
    }

    pub(crate) fn ai_hardware(&self) -> Result<(AiHardware, AiTier)> {
        self.require_builtin()?;
        let hw = hardware();
        let (gpu_total, gpu_free, unified) = match hw.gpu {
            Gpu::None => (None, None, false),
            Gpu::Discrete { total, free } => (Some(total), Some(free), false),
            Gpu::Unified => (None, None, true),
        };
        Ok((
            AiHardware {
                gpu_total_bytes: gpu_total,
                gpu_free_bytes: gpu_free,
                unified_memory: unified,
                ram_total_bytes: hw.ram_total,
                ram_free_bytes: hw.ram_free,
            },
            hw.recommended_tier().into(),
        ))
    }

    /// The catalogue with what is on disk, then models the person added.
    pub(crate) async fn ai_models(&self) -> Result<Vec<AiModelInfo>> {
        self.require_builtin()?;
        let dir = self.models_dir();
        let recommended = hardware().recommended_tier();
        let chosen = self.ai_config()?.builtin.map(|b| b.path);
        let is_loaded =
            |name: &str| chosen.as_deref() == Some(dir.join(name).to_string_lossy().as_ref());
        let mut out = Vec::new();
        for m in CATALOGUE {
            let mut installed = true;
            for f in m.files {
                installed &= is_installed(&Fetch::from_catalogue(m, f), &dir).await;
            }
            out.push(AiModelInfo {
                id: m.id.into(),
                title: m.title.into(),
                in_catalogue: true,
                tier: Some(m.tier.into()),
                licence: m.licence.into(),
                bytes: m.total_bytes(),
                installed,
                loaded: is_loaded(m.weights().name),
                recommended: m.tier == recommended,
            });
        }
        let known: Vec<&str> = CATALOGUE
            .iter()
            .flat_map(|m| m.files.iter().map(|f| f.name))
            .collect();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut own: Vec<(String, u64)> = entries
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let len = e.metadata().ok()?.len();
                    (name.ends_with(".gguf") && !known.contains(&name.as_str()))
                        .then_some((name, len))
                })
                .collect();
            own.sort();
            for (name, bytes) in own {
                out.push(AiModelInfo {
                    id: name.clone(),
                    title: name.clone(),
                    in_catalogue: false,
                    tier: None,
                    licence: String::new(),
                    bytes,
                    installed: true,
                    loaded: is_loaded(&name),
                    recommended: false,
                });
            }
        }
        Ok(out)
    }

    pub(crate) async fn ai_download_model(&self, id: &str) -> Result<()> {
        self.require_builtin()?;
        let model = by_id(id).ok_or_else(|| not_found(format!("model {id}")))?;
        let fetches = model
            .files
            .iter()
            .map(|f| Fetch::from_catalogue(model, f))
            .collect();
        self.download_all(id, fetches).await
    }

    /// Downloads one GGUF file from a Hugging Face link and returns its file name, which is also
    /// the key for `ai_cancel_download` and the `model` of the progress events.
    pub(crate) async fn ai_download_link(&self, link: &str) -> Result<String> {
        self.require_builtin()?;
        let fetch = Fetch::from_link(link)?;
        let name = fetch.file_name.clone();
        // A catalogue file is checked against its checksum, and a link must not replace it.
        if CATALOGUE
            .iter()
            .flat_map(|m| m.files)
            .any(|f| f.name == name)
        {
            return Err(invalid(
                "that file name belongs to a model in the catalogue",
            ));
        }
        self.download_all(&name.clone(), vec![fetch]).await?;
        Ok(name)
    }

    async fn download_all(&self, key: &str, fetches: Vec<Fetch>) -> Result<()> {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut running = self.ai.downloads.lock().unwrap();
            if running.contains_key(key) {
                return Err(invalid("that model is already downloading"));
            }
            running.insert(key.to_string(), cancel.clone());
        }
        let dir = self.models_dir();
        let result = async {
            for fetch in &fetches {
                let events = self.events.clone();
                let (model, file) = (key.to_string(), fetch.file_name.clone());
                let mut last = 0u64;
                let mut on_progress = |p: Progress| {
                    let step = p.total.map_or(4 << 20, |t| (t / 100).max(1 << 20));
                    if p.done.saturating_sub(last) >= step || Some(p.done) == p.total {
                        last = p.done;
                        events.emit(CoreEvent::AiDownload {
                            model: model.clone(),
                            file: file.clone(),
                            done: p.done,
                            total: p.total,
                        });
                    }
                };
                download(fetch, &dir, &cancel, &mut on_progress).await?;
            }
            Ok::<(), lazymail_ai::Error>(())
        }
        .await;
        self.ai.downloads.lock().unwrap().remove(key);
        result?;
        Ok(())
    }

    /// Stops a running download; what has arrived stays, and a new download carries on from it.
    pub(crate) fn ai_cancel_download(&self, id: &str) {
        if let Some(flag) = self.ai.downloads.lock().unwrap().get(id) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    /// Loads a downloaded model by its catalogue id, or a file in the models folder by name.
    pub(crate) async fn ai_load_model(&self, id: &str) -> Result<AiLoadedModel> {
        self.require_builtin()?;
        let dir = self.models_dir();
        if let Some(m) = by_id(id) {
            let weights = m.weights();
            if !is_installed(&Fetch::from_catalogue(m, weights), &dir).await {
                return Err(invalid("download the model first"));
            }
            return self
                .load_path(&dir.join(weights.name), m.title, false)
                .await;
        }
        if !valid_file_name(id) || !dir.join(id).is_file() {
            return Err(not_found(format!("model {id}")));
        }
        self.load_path(&dir.join(id), id.trim_end_matches(".gguf"), true)
            .await
    }

    /// Loads a model file the person picked anywhere on the computer.
    pub(crate) async fn ai_load_model_file(&self, path: &str) -> Result<AiLoadedModel> {
        self.require_builtin()?;
        let path = Path::new(path);
        if !path.is_file() {
            return Err(not_found("that file"));
        }
        let label = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.load_path(path, &label, true).await
    }

    /// Deletes a downloaded model, and unloads it when it is the one in use.
    pub(crate) fn ai_delete_model(&self, id: &str) -> Result<()> {
        self.require_builtin()?;
        let dir = self.models_dir();
        let names: Vec<String> = match by_id(id) {
            Some(m) => m.files.iter().map(|f| f.name.to_string()).collect(),
            None if valid_file_name(id) => vec![id.to_string()],
            None => return Err(not_found(format!("model {id}"))),
        };
        for name in &names {
            let path = dir.join(name);
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            let text = path.to_string_lossy().into_owned();
            self.unload_if(&text);
            self.ai_update(|config| {
                if config.builtin.as_ref().is_some_and(|b| b.path == text) {
                    config.builtin = None;
                }
                Ok(())
            })?;
            // A part left by a stopped download goes with it.
            let _ = std::fs::remove_file(dir.join(format!("{name}.part")));
        }
        Ok(())
    }
}
