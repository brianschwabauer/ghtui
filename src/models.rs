use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum Section {
    Active,
    Org,
    Starred,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Repo {
    pub id: i64,
    pub owner: String,
    pub name: String,
    pub default_branch: String,
    pub is_private: bool,
    pub starred: bool,
    pub pinned: bool,
    pub hidden: bool,
    pub section: Section,
    pub pushed_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub last_activity_at: Option<DateTime<Utc>>,
    pub open_pr_count: i64,
    pub open_issue_count: i64,
    pub score: f64,
    pub node_id: Option<String>,
    pub release_source: ReleaseSource,
    pub release_source_path: Option<String>,
    pub releases_fetched_at: Option<DateTime<Utc>>,
}

impl Repo {
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
    pub fn html_url(&self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CiState {
    Success,
    Failure,
    Pending,
    None,
}

impl CiState {
    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_uppercase().as_str() {
            "SUCCESS" => CiState::Success,
            "FAILURE" | "ERROR" | "TIMED_OUT" | "ACTION_REQUIRED" | "CANCELLED" => CiState::Failure,
            "PENDING" | "EXPECTED" | "QUEUED" | "IN_PROGRESS" => CiState::Pending,
            _ => CiState::None,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            CiState::Success => "success",
            CiState::Failure => "failure",
            CiState::Pending => "pending",
            CiState::None => "none",
        }
    }
    pub fn icon(&self) -> &'static str {
        match self {
            CiState::Success => "✓",
            CiState::Failure => "✗",
            CiState::Pending => "◐",
            CiState::None => " ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewState {
    None,
    Approved,
    ChangesRequested,
    ReviewRequested,
    Commented,
}

impl ReviewState {
    pub fn icon(&self) -> &'static str {
        match self {
            ReviewState::Approved => "✓",
            ReviewState::ChangesRequested => "✗",
            ReviewState::ReviewRequested => "◯",
            ReviewState::Commented => "•",
            ReviewState::None => " ",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullRequest {
    pub id: i64,
    pub repo_id: i64,
    pub repo_full_name: String,
    pub number: i64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub draft: bool,
    pub mergeable: Option<String>,
    pub ci_state: CiState,
    pub review_state: ReviewState,
    pub head_ref: String,
    pub base_ref: String,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub changed_files: Option<i64>,
    pub comments_count: i64,
    pub updated_at: Option<DateTime<Utc>>,
    pub body: Option<String>,
}

impl PullRequest {
    pub fn html_url(&self) -> String {
        format!("https://github.com/{}/pull/{}", self.repo_full_name, self.number)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub id: i64,
    pub repo_id: i64,
    pub repo_full_name: String,
    pub number: i64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub labels: Vec<String>,
    pub comments_count: i64,
    pub updated_at: Option<DateTime<Utc>>,
    pub body: Option<String>,
}

impl Issue {
    pub fn html_url(&self) -> String {
        format!("https://github.com/{}/issues/{}", self.repo_full_name, self.number)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comment {
    pub author: String,
    pub body: String,
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Readme {
    pub repo_id: i64,
    pub content: String,
    pub fetched_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseSource {
    Unknown,
    None,
    Releases,
    Tags,
    Changelog,
    Commits,
}

impl ReleaseSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReleaseSource::Unknown => "unknown",
            ReleaseSource::None => "none",
            ReleaseSource::Releases => "releases",
            ReleaseSource::Tags => "tags",
            ReleaseSource::Changelog => "changelog",
            ReleaseSource::Commits => "commits",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "none" => ReleaseSource::None,
            "releases" => ReleaseSource::Releases,
            "tags" => ReleaseSource::Tags,
            "changelog" => ReleaseSource::Changelog,
            "commits" => ReleaseSource::Commits,
            _ => ReleaseSource::Unknown,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            ReleaseSource::Releases => "release",
            ReleaseSource::Tags => "tag",
            ReleaseSource::Changelog => "changelog",
            ReleaseSource::Commits => "commit",
            _ => "—",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseKind {
    GhRelease,
    GitTag,
    Changelog,
    Commit,
}

impl ReleaseKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReleaseKind::GhRelease => "release",
            ReleaseKind::GitTag => "tag",
            ReleaseKind::Changelog => "changelog",
            ReleaseKind::Commit => "commit",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "tag" => ReleaseKind::GitTag,
            "changelog" => ReleaseKind::Changelog,
            "commit" => ReleaseKind::Commit,
            _ => ReleaseKind::GhRelease,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseEntry {
    pub repo_id: i64,
    pub repo_full_name: String,
    pub kind: ReleaseKind,
    pub version: Option<String>,
    pub title: Option<String>,
    pub body: String,
    pub published_at: Option<DateTime<Utc>>,
    pub url: String,
    pub external_id: String,
    pub is_prerelease: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    Idle,
    Syncing,
    Offline,
    Error,
}
