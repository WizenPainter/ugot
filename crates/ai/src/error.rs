/// Every message is written for the person using the app and says what to do next.
///
/// Show these, but do not log them: [`Error::Failed`] quotes the provider,
/// which may quote the mail it was sent.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Choose an AI provider in Settings first.")]
    NotConfigured,
    #[error("Add your {0} API key in Settings.")]
    MissingKey(String),
    #[error("{0} did not accept the API key. Check it in Settings.")]
    WrongKey(String),
    #[error("Your {0} account is out of credit or has reached its spending limit. Add credit there, then try again.")]
    OutOfCredit(String),
    #[error("{provider} is limiting requests. Try again {}.", match .retry_after { Some(s) => format!("in {s} seconds"), None => "in a moment".into() })]
    RateLimited { provider: String, retry_after: Option<u64> },
    #[error("{0} is busy right now. Try again in a moment.")]
    Busy(String),
    #[error("{provider} is not running at {url}. Start it, then try again.")]
    NotRunning { provider: String, url: String },
    #[error("Could not reach {0}. Check your internet connection.")]
    Offline(String),
    #[error("{provider} does not offer the model \"{model}\". Choose another in Settings.")]
    UnknownModel { provider: String, model: String },
    #[error("This is too long for {model}. Choose a model with a larger context, or start your local server with a larger context size.")]
    TooLong { model: String },
    /// Text already streamed is not a usable answer: discard it.
    #[error("The model declined to answer this.")]
    Refused,
    /// Text already streamed is genuine but stops short.
    #[error("The answer was cut off because it reached the model's length limit.")]
    Truncated,
    #[error("The connection ended before the answer was complete. Try again.")]
    Interrupted,
    #[error("The model kept searching without reaching an answer. Try a more specific question.")]
    TooManySteps,
    #[error("That conversation is no longer here.")]
    NoSuchConversation,
    #[error("{0}")]
    Invalid(String),
    #[error("{provider} reported a problem: {message}")]
    Failed { provider: String, message: String },
    #[error(transparent)]
    Store(#[from] ugot_core::Error),
}
pub type Result<T, E = Error> = std::result::Result<T, E>;
