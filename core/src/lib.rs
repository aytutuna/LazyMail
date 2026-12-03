mod accounts;
mod actions;
mod ai;
mod automation;
mod callbacks;
#[cfg(feature = "dev-key")]
mod devkey;
mod diag;
mod drafts;
mod error;
mod facade;
#[cfg(feature = "dev-fixture")]
mod fixture;
mod html;
mod mail;
mod mailfolder;
mod onserver;
mod organize;
mod outbox;
mod pin;
mod rules;
mod run;
mod settings;
mod shared;
mod types;
mod views;

uniffi::setup_scaffolding!();

pub use actions::*;
pub use ai::*;
pub use automation::{AutomationModel, AutomationReport, AutomationStop};
pub use callbacks::{
    AiTextListener, EventListener, KeyError, LazyAccountTokens, TokenFailure, TokenProvider,
    TokenResource, WrappingKey,
};
#[cfg(feature = "dev-key")]
pub use devkey::DevKey;
pub use diag::DiagnosticLine;
pub use error::CoreError;
pub use facade::Core;
pub use organize::*;
pub use rules::*;
pub use types::*;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreInfo {
    pub name: String,
    pub version: String,
}

#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Cleans HTML from anywhere, such as pasted text, with the same rules as an email's own HTML
/// except that style blocks, classes and ids are dropped.
#[uniffi::export]
pub fn clean_html(html: String) -> CleanedHtml {
    let cleaned = html::clean(&html, html::Mode::Fragment, Default::default());
    CleanedHtml {
        html: cleaned.html,
        remote_images: cleaned.remote_images,
    }
}

#[uniffi::export]
pub fn core_info() -> CoreInfo {
    CoreInfo {
        name: env!("CARGO_PKG_NAME").to_string(),
        version: core_version(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matches_package() {
        assert_eq!(core_version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn info_carries_version() {
        let info = core_info();
        assert_eq!(info.name, "lazymail-core");
        assert_eq!(info.version, core_version());
    }
}
