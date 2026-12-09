use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("URL inválida: {0}")]
    Url(#[from] url::ParseError),

    #[error("JSON inválido: {0}")]
    Json(#[from] serde_json::Error),

    #[error("{0}")]
    Message(String),
}

impl Error {
    pub fn msg(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
