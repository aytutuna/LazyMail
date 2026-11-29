use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Store(#[from] lazymail_store::Error),
    #[error(transparent)]
    Ai(#[from] lazymail_ai::Error),
    #[error("the mail server stopped the work: {0}")]
    Mailbox(String),
    #[error("{0} is not a folder of the plan")]
    UnknownFolder(String),
    #[error("{0}")]
    BadFolder(String),
    #[error("stored organizer data could not be read: {0}")]
    Corrupt(String),
}

pub type Result<T> = std::result::Result<T, Error>;
