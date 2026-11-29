use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use lazymail_accounts::{Resource, TokenError, TokenSource};

use crate::types::CoreEvent;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum KeyError {
    #[error("wrapping key unavailable: {detail}")]
    Unavailable { detail: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for KeyError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        KeyError::Unavailable { detail: e.reason }
    }
}

/// The device's wrapping key, kept by the platform (DPAPI, Keychain, Android Keystore, Secret
/// Service). It never leaves the platform, so the core hands data over to be wrapped. `aad` is
/// authenticated with the data, so a blob only unwraps under the name it was wrapped for.
#[uniffi::export(callback_interface)]
pub trait WrappingKey: Send + Sync {
    fn wrap(&self, aad: Vec<u8>, plain: Vec<u8>) -> Result<Vec<u8>, KeyError>;
    fn unwrap(&self, aad: Vec<u8>, wrapped: Vec<u8>) -> Result<Vec<u8>, KeyError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TokenResource {
    /// IMAP and SMTP on outlook.office.com.
    Mail,
    Graph,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum TokenFailure {
    /// The refresh token is gone or the person has to sign in again.
    #[error("sign-in needed")]
    InteractionRequired,
    #[error("token request failed: {detail}")]
    Failed { detail: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for TokenFailure {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        TokenFailure::Failed { detail: e.reason }
    }
}

/// Microsoft access tokens, from MSAL in the native layer, which also does the refreshing. The
/// core calls it on its own threads and waits for the answer.
#[uniffi::export(callback_interface)]
pub trait TokenProvider: Send + Sync {
    /// `address` is the account's email address, which names the signed-in account to MSAL
    /// before the core has handed the app an account id.
    fn access_token(
        &self,
        account_id: String,
        address: String,
        resource: TokenResource,
    ) -> Result<String, TokenFailure>;
}

/// The signed-in Lazy account's bearer token, for the hosted AI engine. Sign-in to the shared
/// Lazy account is the app's; the core only asks for the current token before each hosted
/// request.
#[uniffi::export(callback_interface)]
pub trait LazyAccountTokens: Send + Sync {
    /// `InteractionRequired` means the person is signed out.
    fn bearer_token(&self) -> Result<String, TokenFailure>;
}

/// Receives the text of an AI answer as it arrives, where the engine can stream.
#[uniffi::export(callback_interface)]
pub trait AiTextListener: Send + Sync {
    fn on_text(&self, piece: String);
}

/// Receives what the core wants the app to show or act on. Called from a thread of the core's
/// own, one event at a time, so the handler may call back into the core.
#[uniffi::export(callback_interface)]
pub trait EventListener: Send + Sync {
    fn on_event(&self, event: CoreEvent);
}

pub(crate) struct Wrap(pub Box<dyn WrappingKey>);

impl lazymail_store::Wrapper for Wrap {
    fn wrap(&self, aad: &[u8], plain: &[u8]) -> lazymail_store::Result<Vec<u8>> {
        self.0
            .wrap(aad.to_vec(), plain.to_vec())
            .map_err(|e| lazymail_store::Error::Wrapper(e.to_string()))
    }

    fn unwrap(&self, aad: &[u8], wrapped: &[u8]) -> lazymail_store::Result<Vec<u8>> {
        self.0
            .unwrap(aad.to_vec(), wrapped.to_vec())
            .map_err(|e| lazymail_store::Error::Wrapper(e.to_string()))
    }
}

#[derive(Clone)]
pub(crate) struct Tokens {
    provider: Arc<dyn TokenProvider>,
    addresses: Arc<Mutex<HashMap<String, String>>>,
}

impl Tokens {
    pub(crate) fn new(provider: Arc<dyn TokenProvider>) -> Tokens {
        Tokens {
            provider,
            addresses: Arc::default(),
        }
    }

    pub(crate) fn remember(&self, account_id: &str, address: &str) {
        self.addresses
            .lock()
            .unwrap()
            .insert(account_id.to_string(), address.to_string());
    }
}

impl TokenSource for Tokens {
    async fn access_token(
        &self,
        account_id: &str,
        resource: Resource,
    ) -> Result<String, TokenError> {
        let provider = self.provider.clone();
        let id = account_id.to_string();
        let address = self
            .addresses
            .lock()
            .unwrap()
            .get(account_id)
            .cloned()
            .unwrap_or_default();
        let resource = match resource {
            Resource::Mail => TokenResource::Mail,
            Resource::Graph => TokenResource::Graph,
        };
        tokio::task::spawn_blocking(move || provider.access_token(id, address, resource))
            .await
            .map_err(|e| TokenError::Failed(e.to_string()))?
            .map_err(|e| match e {
                TokenFailure::InteractionRequired => TokenError::InteractionRequired,
                TokenFailure::Failed { detail } => TokenError::Failed(detail),
            })
    }
}
