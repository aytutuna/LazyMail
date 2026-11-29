use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum Error {
    #[error("the engine is not reachable: {0}")]
    EngineDown(String),
    #[error("the engine refused the request: {0}")]
    Refused(String),
    #[error("not signed in to an Alazy account")]
    SignedOut,
    #[error("the free allowance for this month is used up")]
    AllowanceUsed,
    #[error("the Alazy plan is needed for this")]
    PlanRequired,
    #[error("the engine did not accept the key")]
    BadKey,
    #[error("too many requests, try again later")]
    RateLimited,
    #[error("the request is not one the engine accepts: {0}")]
    BadRequest(String),
    #[error("the engine answered with status {status}: {message}")]
    Api { status: u16, message: String },
    #[error("the engine's answer could not be read: {0}")]
    BadResponse(String),
    #[error("the answer was cut off at the output limit")]
    CutOff,
    #[error("the answer does not match the schema: {0}")]
    SchemaMismatch(String),
    #[error("the task's schema is not valid: {0}")]
    InvalidSchema(String),
    #[error("the request was prepared for another engine")]
    WrongEngine,
    #[error("none of the items may be sent to this engine")]
    NothingAllowed,
    #[error("{0} is not a local address; it needs https or a confirmed network address")]
    Insecure(String),
    #[error("{0} is not an address on this computer")]
    NotLocal(String),
    #[error("not a valid address: {0}")]
    BadAddress(String),
    #[error("the prompt is too long for this model on this computer")]
    PromptTooLong,
    #[error("the model could not be loaded: {0}")]
    ModelLoad(String),
    #[error("the download failed: {0}")]
    Download(String),
    #[error("the download was stopped")]
    Cancelled,
    #[error("the file does not match its checksum")]
    Checksum,
    #[error("this computer does not have the memory for the model")]
    NotEnoughMemory,
}

impl Error {
    /// A short stable word for the AI log, which never holds text.
    pub fn code(&self) -> &'static str {
        match self {
            Error::EngineDown(_) => "engine_down",
            Error::Refused(_) => "refused",
            Error::SignedOut => "signed_out",
            Error::AllowanceUsed => "allowance_used",
            Error::PlanRequired => "plan_required",
            Error::BadKey => "bad_key",
            Error::RateLimited => "rate_limited",
            Error::BadRequest(_) => "bad_request",
            Error::Api { .. } => "api_error",
            Error::BadResponse(_) => "bad_response",
            Error::CutOff => "cut_off",
            Error::SchemaMismatch(_) => "schema_mismatch",
            Error::InvalidSchema(_) => "invalid_schema",
            Error::NothingAllowed => "nothing_allowed",
            Error::WrongEngine => "wrong_engine",
            Error::PromptTooLong => "prompt_too_long",
            Error::ModelLoad(_) => "model_load",
            Error::Download(_) => "download",
            Error::Cancelled => "cancelled",
            Error::Checksum => "checksum",
            Error::NotEnoughMemory => "not_enough_memory",
            Error::Insecure(_) | Error::NotLocal(_) | Error::BadAddress(_) => "bad_address",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
