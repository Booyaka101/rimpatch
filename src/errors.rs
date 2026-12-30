use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RimpatchError {
    GameDataNotFound(String),
    NoModsFound(String),
    Message(String),
}

impl RimpatchError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self::Message(msg.into())
    }
}

impl fmt::Display for RimpatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GameDataNotFound(msg) | Self::NoModsFound(msg) | Self::Message(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for RimpatchError {}
