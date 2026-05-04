use std::path::PathBuf;
use std::process::Command;

use crate::error::{Error, Result};

pub struct Auth {
    pub token: String,
    pub login: Option<String>,
    pub source: AuthSource,
}

#[derive(Clone, Copy, Debug)]
pub enum AuthSource {
    EnvVar,
    GhHosts,
    GhCommand,
}

impl AuthSource {
    pub fn label(self) -> &'static str {
        match self {
            AuthSource::EnvVar => "$GITHUB_TOKEN",
            AuthSource::GhHosts => "gh hosts.yml",
            AuthSource::GhCommand => "gh auth token",
        }
    }
}

pub fn load() -> Result<Auth> {
    if let Ok(t) = std::env::var("GITHUB_TOKEN") {
        if !t.is_empty() {
            // Drop the env var from the process environment so it doesn't
            // leak into child processes (e.g. $EDITOR) or /proc/<pid>/environ.
            std::env::remove_var("GITHUB_TOKEN");
            return Ok(Auth { token: t, login: None, source: AuthSource::EnvVar });
        }
    }
    let login = read_gh_user();
    if let Some(token) = read_gh_hosts_token()? {
        return Ok(Auth { token, login, source: AuthSource::GhHosts });
    }
    match run_gh_auth_token() {
        GhAuthResult::Token(token) => Ok(Auth { token, login, source: AuthSource::GhCommand }),
        GhAuthResult::NotInstalled => Err(Error::Auth(
            "no GitHub token found, and `gh` CLI is not installed.\n\
             Install it from https://cli.github.com and run `gh auth login`,\n\
             or set the $GITHUB_TOKEN environment variable.".into(),
        )),
        GhAuthResult::NoToken => Err(Error::Auth(
            "no GitHub token found — run `gh auth login` or set $GITHUB_TOKEN".into(),
        )),
    }
}

enum GhAuthResult {
    Token(String),
    NotInstalled,
    NoToken,
}

fn gh_hosts_path() -> PathBuf {
    if let Some(dir) = dirs::config_dir() {
        return dir.join("gh").join("hosts.yml");
    }
    PathBuf::from("~/.config/gh/hosts.yml")
}

fn read_gh_hosts_token() -> Result<Option<String>> {
    let path = gh_hosts_path();
    if !path.exists() {
        return Ok(None);
    }
    let s = std::fs::read_to_string(&path)?;
    let v: serde_yaml::Value = serde_yaml::from_str(&s)?;
    let host = v.get("github.com").or_else(|| v.get("github"));
    let Some(host) = host else { return Ok(None) };
    Ok(host
        .get("oauth_token")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string()))
}

fn read_gh_user() -> Option<String> {
    let s = std::fs::read_to_string(gh_hosts_path()).ok()?;
    let v: serde_yaml::Value = serde_yaml::from_str(&s).ok()?;
    let host = v.get("github.com").or_else(|| v.get("github"))?;
    host.get("user")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
}

fn run_gh_auth_token() -> GhAuthResult {
    let out = match Command::new("gh").args(["auth", "token"]).output() {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return GhAuthResult::NotInstalled,
        Err(_) => return GhAuthResult::NoToken,
    };
    if !out.status.success() {
        return GhAuthResult::NoToken;
    }
    let token = match String::from_utf8(out.stdout) {
        Ok(s) => s.trim().to_string(),
        Err(_) => return GhAuthResult::NoToken,
    };
    if token.is_empty() {
        GhAuthResult::NoToken
    } else {
        GhAuthResult::Token(token)
    }
}
