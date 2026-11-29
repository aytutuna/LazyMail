#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a valid rule: {0}")]
    Invalid(String),
    #[error("no folder called {0}")]
    NoFolder(String),
    #[error("ManageSieve: {0}")]
    Sieve(String),
    #[error("another Sieve script is active on the server: {0}")]
    OtherScriptActive(String),
    #[error("the script {0} on the server was changed since Alazy wrote it")]
    ScriptChanged(String),
    #[error("the unsubscribe request failed: {0}")]
    Http(String),
    #[error("not a link that can be used: {0}")]
    BadLink(String),
    #[error(transparent)]
    Store(#[from] lazymail_store::Error),
    #[error(transparent)]
    Imap(#[from] lazymail_imap::Error),
    #[error(transparent)]
    Graph(#[from] lazymail_graph::Error),
    #[error(transparent)]
    Sync(#[from] lazymail_sync::Error),
    #[error(transparent)]
    Ai(#[from] lazymail_ai::Error),
    #[error(transparent)]
    Draft(#[from] lazymail_smtp::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("the stored data could not be read: {0}")]
    Data(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
