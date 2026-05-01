use std::path::PathBuf;
use std::process::Command;

use crate::error::{Error, Result};

pub struct Auth {
    pub token: String,
    pub login: Option<String>,
}

pub fn load() -> Result<Auth> {
    if let Ok(t) = std::env::var("GITHUB_TOKEN") {
        if !t.is_empty() {
            return Ok(Auth { token: t, login: None });
        }
    }
    let login = read_gh_user();
    if let Some(token) = read_gh_hosts_token()? {
        return Ok(Auth { token, login });
    }
    if let Some(token) = run_gh_auth_token() {
        return Ok(Auth { token, login });
    }
    Err(Error::Auth(
        "no token found — run `gh auth login` or set $GITHUB_TOKEN".into(),
    ))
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

fn run_gh_auth_token() -> Option<String> {
    let out = Command::new("gh").args(["auth", "token"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let token = String::from_utf8(out.stdout).ok()?.trim().to_string();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}
