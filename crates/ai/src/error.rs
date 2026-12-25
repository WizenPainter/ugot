/// Every message is written for the person using the app and says what to do next.
///
/// Show these, but do not log them: [`Error::Failed`] quotes the provider,
/// which may quote the mail it was sent.
#[derive(Debug)]
pub enum Error {
    NotConfigured,
    MissingKey(String),
    WrongKey(String),
    OutOfCredit(String),
    RateLimited { provider: String, retry_after: Option<u64> },
    Busy(String),
    NotRunning { provider: String, url: String },
    Offline(String),
    UnknownModel { provider: String, model: String },
    TooLong { model: String },
    /// Text already streamed is not a usable answer: discard it.
    Refused,
    /// Text already streamed is genuine but stops short.
    Truncated,
    Interrupted,
    TooManySteps,
    NoSuchConversation,
    Invalid(String),
    Failed { provider: String, message: String },
    Store(ugot_core::Error),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use Error::*;
        f.write_str(&match self {
            NotConfigured => t!("Choose an AI provider in Settings first.").to_string(),
            MissingKey(p) => t!("Add your {} API key in Settings.", p),
            WrongKey(p) => t!("{} did not accept the API key. Check it in Settings.", p),
            OutOfCredit(p) => t!("Your {} account is out of credit or has reached its spending limit. Add credit there, then try again.", p),
            RateLimited { provider, retry_after: Some(s) } => t!("{provider} is limiting requests. Try again in {s} seconds."),
            RateLimited { provider, retry_after: None } => t!("{provider} is limiting requests. Try again in a moment."),
            Busy(p) => t!("{} is busy right now. Try again in a moment.", p),
            NotRunning { provider, url } => t!("{provider} is not running at {url}. Start it, then try again."),
            Offline(p) => t!("Could not reach {}. Check your internet connection.", p),
            UnknownModel { provider, model } => t!("{provider} does not offer the model \"{model}\". Choose another in Settings."),
            TooLong { model } => t!("This is too long for {model}. Choose a model with a larger context, or start your local server with a larger context size."),
            Refused => t!("The model declined to answer this.").into(),
            Truncated => t!("The answer was cut off because it reached the model's length limit.").into(),
            Interrupted => t!("The connection ended before the answer was complete. Try again.").into(),
            TooManySteps => t!("The model kept searching without reaching an answer. Try a more specific question.").into(),
            NoSuchConversation => t!("That conversation is no longer here.").into(),
            Invalid(why) => why.clone(),
            Failed { provider, message } => t!("{provider} reported a problem: {message}"),
            Store(e) => e.to_string(),
        })
    }
}
impl std::error::Error for Error {}
impl From<ugot_core::Error> for Error { fn from(e: ugot_core::Error) -> Self { Self::Store(e) } }

pub type Result<T, E = Error> = std::result::Result<T, E>;
