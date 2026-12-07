use std::error::Error as StdError;
use std::fmt;

#[derive(Debug)]
pub struct CliError {
    message: String,
    source: Option<Box<dyn StdError + Send + Sync + 'static>>,
}

impl CliError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), source: None }
    }

    fn with_source(message: impl Into<String>, source: impl StdError + Send + Sync + 'static) -> Self {
        Self { message: message.into(), source: Some(Box::new(source)) }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl StdError for CliError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source.as_ref().map(|source| source.as_ref() as &(dyn StdError + 'static))
    }
}

impl From<String> for CliError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for CliError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

impl From<feeder_core::Error> for CliError {
    fn from(error: feeder_core::Error) -> Self {
        Self::with_source(error.to_string(), error)
    }
}

impl From<std::io::Error> for CliError {
    fn from(error: std::io::Error) -> Self {
        Self::with_source(error.to_string(), error)
    }
}

impl From<serde_json::Error> for CliError {
    fn from(error: serde_json::Error) -> Self {
        Self::with_source(error.to_string(), error)
    }
}

pub type CliResult<T> = Result<T, CliError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_errors_keep_their_source() {
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        let error = CliError::from(io);
        assert_eq!(error.to_string(), "missing");
        assert!(error.source().is_some());

        let core = feeder_core::Error::Invalid("bad body".into());
        let error = CliError::from(core);
        assert_eq!(error.to_string(), "bad body");
        assert!(error.source().is_some());
    }

    #[test]
    fn plain_messages_have_no_source() {
        let error = CliError::from("no project called Alpha");
        assert_eq!(error.to_string(), "no project called Alpha");
        assert!(error.source().is_none());
    }
}
