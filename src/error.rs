use thiserror::Error;

#[derive(Error, Debug)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("{}", octocrab_message(.0))]
    Github(#[from] octocrab::Error),

    #[error("http: {0}")]
    Http(#[from] reqwest::Error),

    #[error("yaml: {0}")]
    Yaml(#[from] serde_yaml::Error),

    #[error("toml: {0}")]
    Toml(#[from] toml::de::Error),

    #[error("json: {0}")]
    Json(#[from] serde_json::Error),

    #[error("auth: {0}")]
    Auth(String),

    #[error("config: {0}")]
    Config(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("{0}")]
    Other(String),
}

impl From<anyhow::Error> for Error {
    fn from(e: anyhow::Error) -> Self {
        Error::Other(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn octocrab_message(e: &octocrab::Error) -> String {
    if let octocrab::Error::GitHub { source, .. } = e {
        let mut parts: Vec<String> = Vec::new();
        let head = source.message.trim();
        if !head.is_empty() {
            parts.push(head.to_string());
        }
        if let Some(errors) = &source.errors {
            for err in errors {
                if let Some(m) = err.get("message").and_then(|v| v.as_str()) {
                    parts.push(m.to_string());
                    continue;
                }
                let field = err.get("field").and_then(|v| v.as_str()).unwrap_or("");
                let code = err.get("code").and_then(|v| v.as_str()).unwrap_or("");
                if !field.is_empty() || !code.is_empty() {
                    parts.push(format!("{} {}", field, code).trim().to_string());
                }
            }
        }
        if !parts.is_empty() {
            return format!("github: {}", parts.join(" — "));
        }
    }
    format!("github: {}", e)
}
