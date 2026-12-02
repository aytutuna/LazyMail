//! What runs by itself after mail arrives: the person's rules and, where this computer has a
//! model of its own, proposals for new mail. The app calls `automation_pass` after an account
//! syncs; whether this device may work and whether it should use a model is decided here.

use std::collections::HashMap;
use std::sync::Mutex;

use lazymail_accounts::MailAccess;
use lazymail_ai::{background_allowed, EngineClass, PowerSource};

use crate::error::{CoreError, Result};
use crate::facade::Core;
use crate::rules::{PowerState, RulesRunReport};
use crate::shared::Shared;
use crate::types::SettingsState;

/// Passes closer together than this are one pass: a first download syncs folder after folder.
const DEBOUNCE_SECS: i64 = 30;
/// How long to wait before asking again when another job holds the account.
const BUSY_RETRY_SECS: u32 = 5;
/// The synced setting that turns proposals for new mail off. Not set means on.
const PROPOSALS_SETTING: &str = "organize.proposals";
/// The task name the organizer's engine choice is kept under.
const ORGANIZE_TASK: &str = "organize";

#[derive(Default)]
pub(crate) struct AutomationState {
    last_pass: Mutex<HashMap<String, i64>>,
    /// Tests set the power state, since a runner has no battery to unplug.
    #[cfg(any(feature = "dev-key", feature = "dev-fixture"))]
    power: Mutex<Option<PowerSource>>,
}

/// Why a pass did nothing.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AutomationStop {
    /// Another computer is the main one, or holds the lease.
    NotMainComputer,
    /// The settings sync is not set up here, so there is no lease to ask for.
    SettingsNotReady,
    /// The account has no mail server for the rules to work on.
    NoMailServer,
    /// A pass ran a moment ago; ask again after this many seconds if mail came in since.
    Debounced { retry_after_seconds: u32 },
    /// Another job is changing this account's mail; ask again after this many seconds.
    Busy { retry_after_seconds: u32 },
}

/// What became of the step that needs a model.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AutomationModel {
    /// Proposals for new mail were made; `pending` is how many wait for the person.
    Ran {
        pending: u32,
    },
    /// The person turned proposals for new mail off.
    ProposalsOff,
    /// On battery there is no model work in the background.
    OnBattery,
    /// Hosted and cloud engines are used only when the person starts a run and has seen the
    /// notice and the cost.
    EngineNotLocal,
    Failed {
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AutomationReport {
    pub stopped: Option<AutomationStop>,
    pub rules: Option<RulesRunReport>,
    pub model: Option<AutomationModel>,
}

impl AutomationReport {
    fn stopped(why: AutomationStop) -> AutomationReport {
        AutomationReport {
            stopped: Some(why),
            rules: None,
            model: None,
        }
    }
}

impl From<PowerSource> for PowerState {
    fn from(p: PowerSource) -> PowerState {
        match p {
            PowerSource::Battery => PowerState::Battery,
            PowerSource::Mains => PowerState::Mains,
            PowerSource::Unknown => PowerState::Unknown,
        }
    }
}

impl Shared {
    /// The power state as the core reads it. The app does not tell it, so nothing it says can
    /// start model work on battery.
    pub(crate) fn power(&self) -> PowerSource {
        #[cfg(any(feature = "dev-key", feature = "dev-fixture"))]
        if let Some(p) = *self.automation.power.lock().unwrap() {
            return p;
        }
        lazymail_ai::power_source()
    }

    /// Seconds to wait before another pass for the account is allowed, none when it may run now.
    fn debounce(&self, account: &str) -> Option<u32> {
        let now = self.now();
        let last = self.automation.last_pass.lock().unwrap();
        match last.get(account) {
            Some(&t) if now - t < DEBOUNCE_SECS => Some((DEBOUNCE_SECS - (now - t)) as u32),
            _ => None,
        }
    }

    pub(crate) async fn organize_proposals_on(&self) -> Result<bool> {
        Ok(self.setting(PROPOSALS_SETTING).await?.as_deref() != Some("off"))
    }

    pub(crate) async fn set_organize_proposals(&self, on: bool) -> Result<()> {
        self.set_setting(PROPOSALS_SETTING, (!on).then_some("off"))
            .await
    }

    pub(crate) async fn automation_pass(&self, account_id: &str) -> Result<AutomationReport> {
        let acc = self.account(account_id)?;
        if acc.mode() == MailAccess::None && !cfg!(feature = "dev-fixture") {
            return Ok(AutomationReport::stopped(AutomationStop::NoMailServer));
        }
        if let Some(wait) = self.debounce(&acc.id) {
            return Ok(AutomationReport::stopped(AutomationStop::Debounced {
                retry_after_seconds: wait,
            }));
        }
        if self.settings_state() != SettingsState::Ready {
            return Ok(AutomationReport::stopped(AutomationStop::SettingsNotReady));
        }
        if !self.hold_lease().await? {
            return Ok(AutomationReport::stopped(AutomationStop::NotMainComputer));
        }
        // Only a pass that got as far as the rules counts as run; the others may be asked again.
        let rules = match self.rules_run_held(&acc.id).await {
            Ok(r) => r,
            Err(CoreError::Busy { .. }) => {
                return Ok(AutomationReport::stopped(AutomationStop::Busy {
                    retry_after_seconds: BUSY_RETRY_SECS,
                }))
            }
            Err(e) => return Err(e),
        };
        self.automation
            .last_pass
            .lock()
            .unwrap()
            .insert(acc.id.clone(), self.now());
        let model = self.automation_model_step(&acc.id).await;
        Ok(AutomationReport {
            stopped: None,
            rules: Some(rules),
            model: Some(model),
        })
    }

    /// Proposals for new mail, which move nothing: the person confirms them in the app.
    async fn automation_model_step(&self, account_id: &str) -> AutomationModel {
        match self.organize_proposals_on().await {
            Ok(true) => {}
            Ok(false) => return AutomationModel::ProposalsOff,
            Err(e) => return failed(e),
        }
        if !background_allowed(self.power()) {
            return AutomationModel::OnBattery;
        }
        match self.ai_task_class(ORGANIZE_TASK) {
            Ok(EngineClass::Local) => {}
            Ok(_) => return AutomationModel::EngineNotLocal,
            Err(e) => return failed(e),
        }
        match self.organize_propose(account_id, None).await {
            Ok(list) => AutomationModel::Ran {
                pending: list.len() as u32,
            },
            Err(e) => failed(e),
        }
    }
}

fn failed(e: CoreError) -> AutomationModel {
    AutomationModel::Failed {
        detail: e.to_string(),
    }
}

#[uniffi::export]
impl Core {
    /// The work that follows new mail, for the app to call after an account's sync. Only the
    /// main computer (or, with none chosen, the one holding the lease) does anything: it runs
    /// the person's rules, then, on a local engine and not on battery, makes proposals for new
    /// mail. Nothing is moved by a model. Calls a few seconds apart are one pass; the answer
    /// says when to ask again.
    pub fn automation_pass(&self, account_id: String) -> Result<AutomationReport, CoreError> {
        self.run(self.shared.automation_pass(&account_id))
    }

    /// Whether new mail gets proposals in the background (on local engines only).
    pub fn organize_proposals_on(&self) -> Result<bool, CoreError> {
        self.run(self.shared.organize_proposals_on())
    }

    /// Needs the settings sync to be ready, since the choice is shared by every device.
    pub fn set_organize_proposals(&self, on: bool) -> Result<(), CoreError> {
        self.run(self.shared.set_organize_proposals(on))
    }

    /// Whether this computer runs on battery, as the core reads it. Model work in the
    /// background waits for power.
    pub fn power_state(&self) -> PowerState {
        self.shared.power().into()
    }
}

#[cfg(any(feature = "dev-key", feature = "dev-fixture"))]
impl Core {
    /// Makes the core read this power state, or the computer's own again with `None`.
    #[doc(hidden)]
    pub fn set_power_override(&self, power: Option<PowerState>) {
        *self.shared.automation.power.lock().unwrap() = power.map(Into::into);
    }
}
