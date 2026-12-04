//! IMAP sync into the encrypted store.

mod actions;
mod blobs;
mod conn;
mod drafts;
pub use drafts::Removal;
mod error;
mod folder_ops;
mod folders;
mod parse;
mod run;
mod stop;
mod stream;
mod sync;
pub mod utf7;

#[cfg(test)]
mod tests;

pub use actions::{DraftFate, MoveUndo, Placed};
pub use blobs::BlobRef;
pub use conn::{Capabilities, Connection, Credential, RemoteFolder, Server, Transport};
pub use error::{Error, Result};
pub use folders::{flagged_role, role_of, SETTINGS_FOLDER};
pub use run::{Imap, Update};
pub use stop::Stop;
pub use sync::{Phase, Policy, Progress, Summary};

/// Opens a connection only far enough for `tls` to see the server's certificate.
pub async fn probe_tls(
    host: &str,
    port: u16,
    transport: Transport,
    tls: &std::sync::Arc<rustls::ClientConfig>,
) -> Result<()> {
    stream::handshake(host, port, transport, tls).await
}
