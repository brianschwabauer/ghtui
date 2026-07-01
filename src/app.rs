use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;
use tokio::sync::mpsc;

use crate::cache::Cache;
use crate::config::Config;
use crate::error::Result;
use crate::filter::{parse_token, FilterState, Pill};
use crate::github::{Github, MergeMethod, ReviewEvent};
use crate::models::{Comment, Issue, PullRequest, ReleaseEntry, Repo, SyncStatus};
use crate::sync::{AllSource, ListSource, SyncEvent, SyncRequest};
use crate::ui::new_issue::NewIssueState;
use crate::ui::new_pr::NewPrState;

const PAGE_JUMP: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Repos,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoView {
    Prs,
    Issues,
    Releases,
    Readme,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailKind {
    Pr,
    Issue,
    Release,
}

#[derive(Debug, Clone)]
pub struct Detail {
    pub kind: DetailKind,
    pub pr: Option<PullRequest>,
    pub issue: Option<Issue>,
    pub release: Option<ReleaseEntry>,
    pub comments: Vec<Comment>,
    pub comments_loaded: bool,
}

#[derive(Debug, Clone)]
pub enum Overlay {
    None,
    Help,
    NewPr,
    NewIssue,
    Palette,
    Search,
    Confirm(ConfirmKind),
    Input(InputKind),
}

#[derive(Debug, Clone)]
pub enum Target {
    Pr(PullRequest),
    Issue(Issue),
}

impl Target {
    pub fn full_name(&self) -> &str {
        match self {
            Target::Pr(p) => &p.repo_full_name,
            Target::Issue(i) => &i.repo_full_name,
        }
    }
    pub fn number(&self) -> i64 {
        match self {
            Target::Pr(p) => p.number,
            Target::Issue(i) => i.number,
        }
    }
    pub fn title(&self) -> &str {
        match self {
            Target::Pr(p) => &p.title,
            Target::Issue(i) => &i.title,
        }
    }
    pub fn kind_path(&self) -> &'static str {
        match self {
            Target::Pr(_) => "pulls",
            Target::Issue(_) => "issues",
        }
    }
}

#[derive(Debug, Clone)]
pub enum ConfirmKind {
    Merge { pr: PullRequest, method: MergeMethodChoice },
    Close { target: Target, choice: ConfirmChoice },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmChoice {
    Yes,
    No,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMethodChoice {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethodChoice {
    pub fn to_method(self) -> MergeMethod {
        match self {
            MergeMethodChoice::Merge => MergeMethod::Merge,
            MergeMethodChoice::Squash => MergeMethod::Squash,
            MergeMethodChoice::Rebase => MergeMethod::Rebase,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            MergeMethodChoice::Merge => "merge",
            MergeMethodChoice::Squash => "squash",
            MergeMethodChoice::Rebase => "rebase",
        }
    }
}

#[derive(Debug, Clone)]
pub enum InputKind {
    Comment(Target),
    RequestChanges(PullRequest),
    Rename(Target),
}

#[derive(Debug, Clone)]
pub enum PendingAction {
    Merge { pr: PullRequest, method: MergeMethodChoice },
    Close(Target),
    Reopen(Target),
    Approve(PullRequest),
    Comment { target: Target, body: String },
    RequestChanges { pr: PullRequest, body: String },
    Rename { target: Target, title: String },
}

#[derive(Debug, Clone, Default)]
pub struct PageState {
    pub end_cursor: Option<String>,
    pub has_more: bool,
    pub loading: bool,
    pub total: i64,
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub repos: Vec<Repo>,
    pub repo_idx: usize,
    pub feed_view: bool,
    pub pane: Pane,
    pub view: RepoView,
    pub prs: Vec<PullRequest>,
    pub pr_idx: usize,
    pub issues: Vec<Issue>,
    pub issue_idx: usize,
    pub readme: String,
    pub readme_scroll: u16,
    pub detail: Option<Detail>,
    pub detail_scroll: u16,
    pub detail_max_scroll: std::cell::Cell<u16>,
    pub readme_max_scroll: std::cell::Cell<u16>,
    pub all_prs: Vec<PullRequest>,
    pub releases: Vec<ReleaseEntry>,
    pub release_idx: usize,
    pub feed: Vec<ReleaseEntry>,
    pub feed_idx: usize,
    pub feed_loaded: bool,
    pub repos_loaded: bool,
    pub all_prs_loaded: bool,
    pub prs_loaded: HashSet<i64>,
    pub issues_loaded: HashSet<i64>,
    pub readme_loaded: HashSet<i64>,
    pub releases_loaded: HashSet<i64>,
    pub pr_selection: HashMap<Option<i64>, i64>,
    pub issue_selection: HashMap<i64, i64>,
    pub pr_pages: HashMap<Option<i64>, PageState>,
    pub issue_pages: HashMap<i64, PageState>,
    pub pr_filter: HashMap<Option<i64>, FilterState>,
    pub issue_filter: HashMap<i64, FilterState>,
    pub pr_filter_seeded: HashSet<Option<i64>>,
    pub issue_filter_seeded: HashSet<i64>,
    pub pr_list_state: std::cell::RefCell<ratatui::widgets::ListState>,
    pub issue_list_state: std::cell::RefCell<ratatui::widgets::ListState>,
    pub release_list_state: std::cell::RefCell<ratatui::widgets::ListState>,
    pub feed_list_state: std::cell::RefCell<ratatui::widgets::ListState>,
}

impl Tab {
    pub fn new() -> Self {
        Self {
            repos: Vec::new(),
            repo_idx: 0,
            feed_view: false,
            pane: Pane::Repos,
            view: RepoView::Prs,
            prs: Vec::new(),
            pr_idx: 0,
            issues: Vec::new(),
            issue_idx: 0,
            readme: String::new(),
            readme_scroll: 0,
            detail: None,
            detail_scroll: 0,
            detail_max_scroll: std::cell::Cell::new(0),
            readme_max_scroll: std::cell::Cell::new(0),
            all_prs: Vec::new(),
            releases: Vec::new(),
            release_idx: 0,
            feed: Vec::new(),
            feed_idx: 0,
            feed_loaded: false,
            repos_loaded: false,
            all_prs_loaded: false,
            prs_loaded: HashSet::new(),
            issues_loaded: HashSet::new(),
            readme_loaded: HashSet::new(),
            releases_loaded: HashSet::new(),
            pr_selection: HashMap::new(),
            issue_selection: HashMap::new(),
            pr_pages: HashMap::new(),
            issue_pages: HashMap::new(),
            pr_filter: HashMap::new(),
            issue_filter: HashMap::new(),
            pr_filter_seeded: HashSet::new(),
            issue_filter_seeded: HashSet::new(),
            pr_list_state: std::cell::RefCell::new(ratatui::widgets::ListState::default()),
            issue_list_state: std::cell::RefCell::new(ratatui::widgets::ListState::default()),
            release_list_state: std::cell::RefCell::new(ratatui::widgets::ListState::default()),
            feed_list_state: std::cell::RefCell::new(ratatui::widgets::ListState::default()),
        }
    }

    pub fn current_repo(&self) -> Option<&Repo> {
        if self.feed_view || self.repo_idx == 0 {
            return None;
        }
        self.repos.get(self.repo_idx - 1)
    }

    pub fn is_all_view(&self) -> bool {
        !self.feed_view && self.repo_idx == 0
    }

    pub fn is_feed_view(&self) -> bool {
        self.feed_view
    }

    pub fn current_pr(&self) -> Option<&PullRequest> {
        let list = if self.is_all_view() { &self.all_prs } else { &self.prs };
        list.get(self.pr_idx)
    }

    pub fn current_issue(&self) -> Option<&Issue> {
        self.issues.get(self.issue_idx)
    }

    pub fn current_release(&self) -> Option<&ReleaseEntry> {
        if self.is_feed_view() {
            self.feed.get(self.feed_idx)
        } else {
            self.releases.get(self.release_idx)
        }
    }
}

fn replace_prs_preserving_selection(tab: &mut Tab, new_prs: Vec<PullRequest>) {
    let prev_id = tab.prs.get(tab.pr_idx).map(|p| p.id);
    tab.prs = new_prs;
    if tab.prs.is_empty() {
        tab.pr_idx = 0;
        return;
    }
    if let Some(id) = prev_id {
        if let Some(i) = tab.prs.iter().position(|p| p.id == id) {
            tab.pr_idx = i;
            return;
        }
    }
    if tab.pr_idx >= tab.prs.len() {
        tab.pr_idx = tab.prs.len() - 1;
    }
}

fn replace_all_prs_preserving_selection(tab: &mut Tab, new_prs: Vec<PullRequest>) {
    let in_all = tab.is_all_view();
    let prev_id = if in_all { tab.all_prs.get(tab.pr_idx).map(|p| p.id) } else { None };
    tab.all_prs = new_prs;
    if in_all {
        if tab.all_prs.is_empty() {
            tab.pr_idx = 0;
            return;
        }
        if let Some(id) = prev_id {
            if let Some(i) = tab.all_prs.iter().position(|p| p.id == id) {
                tab.pr_idx = i;
                return;
            }
        }
        if tab.pr_idx >= tab.all_prs.len() {
            tab.pr_idx = tab.all_prs.len() - 1;
        }
    }
}

fn replace_releases_preserving_selection(tab: &mut Tab, new_entries: Vec<ReleaseEntry>) {
    let prev_id = tab
        .releases
        .get(tab.release_idx)
        .map(|e| (e.kind, e.external_id.clone()));
    tab.releases = new_entries;
    if tab.releases.is_empty() {
        tab.release_idx = 0;
        return;
    }
    if let Some((kind, ext)) = prev_id {
        if let Some(i) = tab
            .releases
            .iter()
            .position(|e| e.kind == kind && e.external_id == ext)
        {
            tab.release_idx = i;
            return;
        }
    }
    if tab.release_idx >= tab.releases.len() {
        tab.release_idx = tab.releases.len() - 1;
    }
}

fn replace_feed_preserving_selection(tab: &mut Tab, new_entries: Vec<ReleaseEntry>) {
    let prev_id = tab
        .feed
        .get(tab.feed_idx)
        .map(|e| (e.repo_id, e.kind, e.external_id.clone()));
    tab.feed = new_entries;
    if tab.feed.is_empty() {
        tab.feed_idx = 0;
        return;
    }
    if let Some((rid, kind, ext)) = prev_id {
        if let Some(i) = tab
            .feed
            .iter()
            .position(|e| e.repo_id == rid && e.kind == kind && e.external_id == ext)
        {
            tab.feed_idx = i;
            return;
        }
    }
    if tab.feed_idx >= tab.feed.len() {
        tab.feed_idx = tab.feed.len() - 1;
    }
}

fn replace_issues_preserving_selection(tab: &mut Tab, new_issues: Vec<Issue>) {
    let prev_id = tab.issues.get(tab.issue_idx).map(|i| i.id);
    tab.issues = new_issues;
    if tab.issues.is_empty() {
        tab.issue_idx = 0;
        return;
    }
    if let Some(id) = prev_id {
        if let Some(i) = tab.issues.iter().position(|x| x.id == id) {
            tab.issue_idx = i;
            return;
        }
    }
    if tab.issue_idx >= tab.issues.len() {
        tab.issue_idx = tab.issues.len() - 1;
    }
}

fn merge_prs_append(mut existing: Vec<PullRequest>, page: Vec<PullRequest>) -> Vec<PullRequest> {
    let mut index: HashMap<i64, usize> = existing
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id, i))
        .collect();
    for p in page {
        if let Some(&i) = index.get(&p.id) {
            existing[i] = p;
        } else {
            index.insert(p.id, existing.len());
            existing.push(p);
        }
    }
    existing
}

fn merge_issues_append(mut existing: Vec<Issue>, page: Vec<Issue>) -> Vec<Issue> {
    let mut index: HashMap<i64, usize> = existing
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id, i))
        .collect();
    for i in page {
        if let Some(&idx) = index.get(&i.id) {
            existing[idx] = i;
        } else {
            index.insert(i.id, existing.len());
            existing.push(i);
        }
    }
    existing
}

fn replace_repos_preserving_selection(tab: &mut Tab, new_repos: Vec<Repo>) {
    let prev_id = if tab.repo_idx > 0 {
        tab.repos.get(tab.repo_idx - 1).map(|r| r.id)
    } else {
        None
    };
    tab.repos = new_repos;
    if let Some(id) = prev_id {
        if let Some(pos) = tab.repos.iter().position(|r| r.id == id) {
            tab.repo_idx = pos + 1;
            return;
        }
    }
    if tab.repo_idx > tab.repos.len() {
        tab.repo_idx = 0;
    }
}

pub struct App {
    pub cache: Cache,
    pub gh: Github,
    pub sync_tx: mpsc::Sender<SyncRequest>,
    pub sync_rx: mpsc::Receiver<SyncEvent>,
    pub config: Config,

    pub tabs: Vec<Tab>,
    pub active_tab: usize,

    pub sync_status: SyncStatus,
    pub last_synced: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub status_message: Option<(String, Instant)>,

    pub overlay: Overlay,
    pub help_filter: String,
    pub help_scroll: u16,
    pub help_max_scroll: std::cell::Cell<u16>,
    pub palette_query: String,
    pub palette_idx: usize,
    pub search_query: String,
    pub key_buffer: String,
    pub key_buffer_at: Option<Instant>,

    pub new_pr: Option<NewPrState>,
    pub new_issue: Option<NewIssueState>,
    pub input_buffer: String,

    pub should_quit: bool,
    pub pending_suspend: Option<SuspendCommand>,
    pub pending_action: Option<PendingAction>,
    pub cd_file: Option<std::path::PathBuf>,
    pub show_closed: bool,
    pub show_hidden: bool,
    pub diff_view: Option<DiffView>,
    pub needs_full_redraw: bool,
    pub feed_seen_at: Option<DateTime<Utc>>,
    pub feed_unread_count: i64,
    pub prefetch_due_at: Option<tokio::time::Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffMode {
    Unified,
    Split,
}

#[derive(Debug, Clone)]
pub struct DiffView {
    pub repo_full_name: String,
    pub number: i64,
    pub title: String,
    pub status: DiffStatus,
    pub mode: DiffMode,
    pub word_diff: bool,
    pub scroll: u16,
    pub h_scroll: u16,
    pub max_scroll: std::cell::Cell<u16>,
    pub file_collapsed: Vec<bool>,
    pub file_starts: std::cell::RefCell<Vec<u16>>,
}

pub const DIFF_AUTO_COLLAPSE_LINES: usize = 500;

#[derive(Debug, Clone)]
pub enum DiffStatus {
    Loading,
    Loaded { files: Vec<crate::diff::DiffFile>, raw_lines: usize },
    Error(String),
}

impl DiffView {
    pub fn new(repo_full_name: String, number: i64, title: String) -> Self {
        Self {
            repo_full_name,
            number,
            title,
            status: DiffStatus::Loading,
            mode: DiffMode::Unified,
            word_diff: true,
            scroll: 0,
            h_scroll: 0,
            max_scroll: std::cell::Cell::new(0),
            file_collapsed: Vec::new(),
            file_starts: std::cell::RefCell::new(Vec::new()),
        }
    }

    pub fn current_file_idx(&self) -> usize {
        let starts = self.file_starts.borrow();
        starts.iter().rposition(|&s| s <= self.scroll).unwrap_or(0)
    }
}

pub struct SuspendCommand {
    pub program: String,
    pub args: Vec<String>,
    pub follow_up: Option<SuspendFollowUp>,
}

#[derive(Clone, Debug)]
pub enum SuspendFollowUp {
    /// After the editor exits, read the file and submit its contents as a
    /// comment on the given target. The temp file is removed afterwards.
    Comment { target: Target, file: std::path::PathBuf },
}

impl App {
    pub async fn new(
        cache: Cache,
        gh: Github,
        sync_tx: mpsc::Sender<SyncRequest>,
        sync_rx: mpsc::Receiver<SyncEvent>,
        config: Config,
        cd_file: Option<std::path::PathBuf>,
    ) -> Result<Self> {
        let mut tab = Tab::new();
        let repos = cache.list_repos().await?;
        let all_prs = cache.list_all_open_prs().await?;
        let feed = cache.list_feed(200).await?;
        if !repos.is_empty() {
            tab.repos_loaded = true;
        }
        if !all_prs.is_empty() {
            tab.all_prs_loaded = true;
        }
        if !feed.is_empty() {
            tab.feed_loaded = true;
        }
        tab.repos = repos;
        tab.all_prs = all_prs;
        tab.feed = feed;
        let feed_seen_at = cache
            .get_kv("feed_seen_at")
            .await?
            .and_then(|s| DateTime::parse_from_rfc3339(&s).ok().map(|d| d.with_timezone(&Utc)));
        let feed_unread_count = cache.count_feed_unread(feed_seen_at).await?;
        Ok(App {
            cache,
            gh,
            sync_tx,
            sync_rx,
            config,
            tabs: vec![tab],
            active_tab: 0,
            sync_status: SyncStatus::Idle,
            last_synced: None,
            last_error: None,
            status_message: None,
            overlay: Overlay::None,
            help_filter: String::new(),
            help_scroll: 0,
            help_max_scroll: std::cell::Cell::new(0),
            palette_query: String::new(),
            palette_idx: 0,
            search_query: String::new(),
            key_buffer: String::new(),
            key_buffer_at: None,
            new_pr: None,
            new_issue: None,
            input_buffer: String::new(),
            should_quit: false,
            pending_suspend: None,
            pending_action: None,
            cd_file,
            show_closed: false,
            show_hidden: false,
            diff_view: None,
            needs_full_redraw: false,
            feed_seen_at,
            feed_unread_count,
            prefetch_due_at: None,
        })
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active_tab]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active_tab]
    }

    pub async fn handle_sync_event(&mut self, evt: SyncEvent) -> Result<()> {
        match evt {
            SyncEvent::Status(s) => {
                self.sync_status = s;
                if matches!(s, SyncStatus::Idle) {
                    self.last_synced = Some(Utc::now());
                }
            }
            SyncEvent::ReposUpdated => {
                let repos = self.cache.list_repos().await?;
                for tab in self.tabs.iter_mut() {
                    replace_repos_preserving_selection(tab, repos.clone());
                    tab.repos_loaded = true;
                }
                self.refresh_current_view().await?;
            }
            SyncEvent::PrsUpdated { repo_id, prs, end_cursor, has_more, total, append: _ } => {
                for tab in self.tabs.iter_mut() {
                    tab.prs_loaded.insert(repo_id);
                    let st = tab.pr_pages.entry(Some(repo_id)).or_default();
                    st.end_cursor = end_cursor.clone();
                    st.has_more = has_more;
                    st.loading = false;
                    st.total = total;
                }
                let matches = self.tab().current_repo().map(|r| r.id == repo_id).unwrap_or(false);
                self.refresh_detail_from(&prs, None);
                if matches {
                    // Use cache as source of truth: a single response page is
                    // sorted by updated_at and can omit older-but-still-open
                    // PRs when closed PRs were touched recently. The cache
                    // accumulates open + closed across syncs; reloading here
                    // keeps prior PRs from disappearing.
                    let cached = self.cache.list_prs(repo_id).await?;
                    replace_prs_preserving_selection(self.tab_mut(), cached);
                    self.snap_pr_to_visible();
                }
            }
            SyncEvent::IssuesUpdated { repo_id, issues, end_cursor, has_more, total, append: _ } => {
                for tab in self.tabs.iter_mut() {
                    tab.issues_loaded.insert(repo_id);
                    let st = tab.issue_pages.entry(repo_id).or_default();
                    st.end_cursor = end_cursor.clone();
                    st.has_more = has_more;
                    st.loading = false;
                    st.total = total;
                }
                let matches = self.tab().current_repo().map(|r| r.id == repo_id).unwrap_or(false);
                self.refresh_detail_from(&[], Some(&issues));
                if matches {
                    let cached = self.cache.list_issues(repo_id).await?;
                    replace_issues_preserving_selection(self.tab_mut(), cached);
                    self.snap_issue_to_visible();
                }
            }
            SyncEvent::ReadmeUpdated(repo_id) => {
                for tab in self.tabs.iter_mut() {
                    tab.readme_loaded.insert(repo_id);
                }
                let matches = self.tab().current_repo().map(|r| r.id == repo_id).unwrap_or(false);
                if matches {
                    if let Some(rd) = self.cache.get_readme(repo_id).await? {
                        self.tab_mut().readme = rd.content;
                    } else {
                        self.tab_mut().readme.clear();
                    }
                }
            }
            SyncEvent::PrDiffLoaded { repo_full_name, number, diff } => {
                if let Some(view) = self.diff_view.as_mut() {
                    if view.repo_full_name == repo_full_name && view.number == number {
                        let raw_lines = diff.lines().count();
                        let files = crate::diff::parse(&diff);
                        view.file_collapsed = files
                            .iter()
                            .map(|f| {
                                f.binary
                                    || (f.additions() + f.deletions()) > DIFF_AUTO_COLLAPSE_LINES
                            })
                            .collect();
                        view.file_starts.replace(Vec::new());
                        view.status = DiffStatus::Loaded { files, raw_lines };
                        view.scroll = 0;
                    }
                }
            }
            SyncEvent::PrDiffError { repo_full_name, number, error } => {
                if let Some(view) = self.diff_view.as_mut() {
                    if view.repo_full_name == repo_full_name && view.number == number {
                        view.status = DiffStatus::Error(error);
                    }
                }
            }
            SyncEvent::PrCommentsLoaded { number, comments } => {
                if let Some(d) = self.tab_mut().detail.as_mut() {
                    let matches_pr = d
                        .pr
                        .as_ref()
                        .map(|p| p.number == number)
                        .unwrap_or(false);
                    let matches_issue = d
                        .issue
                        .as_ref()
                        .map(|i| i.number == number)
                        .unwrap_or(false);
                    if matches_pr || matches_issue {
                        d.comments = comments;
                        d.comments_loaded = true;
                    }
                }
            }
            SyncEvent::AllPrsUpdated { prs, end_cursor, has_more, total, append } => {
                self.refresh_detail_from(&prs, None);
                {
                    let tab = self.tab_mut();
                    // A fresh (non-append) refresh replaces the list so PRs
                    // that were closed elsewhere drop out instead of being
                    // merged back in from the stale copy.
                    let merged = if append {
                        merge_prs_append(tab.all_prs.clone(), prs)
                    } else {
                        prs
                    };
                    replace_all_prs_preserving_selection(tab, merged);
                    tab.all_prs_loaded = true;
                    let st = tab.pr_pages.entry(None).or_default();
                    st.end_cursor = end_cursor.clone();
                    st.has_more = has_more;
                    st.loading = false;
                    st.total = total;
                }
                if self.tab().is_all_view() {
                    self.snap_pr_to_visible();
                }
            }
            SyncEvent::ReleasesUpdated { repo_id } => {
                let entries = self.cache.list_releases(repo_id).await?;
                let matches = self.tab().current_repo().map(|r| r.id == repo_id).unwrap_or(false);
                for tab in self.tabs.iter_mut() {
                    tab.releases_loaded.insert(repo_id);
                }
                if matches && self.tab().view == RepoView::Releases {
                    replace_releases_preserving_selection(self.tab_mut(), entries);
                }
            }
            SyncEvent::FeedUpdated => {
                let feed = self.cache.list_feed(200).await?;
                for tab in self.tabs.iter_mut() {
                    tab.feed_loaded = true;
                }
                if self.tab().is_feed_view() {
                    replace_feed_preserving_selection(self.tab_mut(), feed);
                    // The user is actively looking — keep the badge zero
                    // while they're in this view; it'll reset on each new
                    // feed load.
                    self.mark_feed_seen().await;
                } else {
                    self.refresh_feed_unread().await;
                }
            }
            SyncEvent::Error(msg) => {
                self.last_error = Some(msg);
            }
        }
        Ok(())
    }

    fn refresh_detail_from(&mut self, prs: &[PullRequest], issues: Option<&[Issue]>) {
        for tab in self.tabs.iter_mut() {
            let Some(d) = tab.detail.as_mut() else { continue };
            if let Some(p) = d.pr.as_mut() {
                if let Some(fresh) = prs.iter().find(|x| x.id == p.id) {
                    *p = fresh.clone();
                }
            }
            if let Some(i) = d.issue.as_mut() {
                if let Some(list) = issues {
                    if let Some(fresh) = list.iter().find(|x| x.id == i.id) {
                        *i = fresh.clone();
                    }
                }
            }
        }
    }

    pub async fn refresh_current_view(&mut self) -> Result<()> {
        if self.tab().is_feed_view() {
            let feed = self.cache.list_feed(200).await?;
            let tab = self.tab_mut();
            if !feed.is_empty() {
                tab.feed_loaded = true;
            }
            replace_feed_preserving_selection(tab, feed);
            return Ok(());
        }
        if self.tab().is_all_view() {
            let prs = self.cache.list_all_open_prs().await?;
            {
                let tab = self.tab_mut();
                if !prs.is_empty() {
                    tab.all_prs_loaded = true;
                }
                replace_all_prs_preserving_selection(tab, prs);
            }
            self.snap_pr_to_visible();
            return Ok(());
        }
        let Some(repo) = self.tab().current_repo().cloned() else { return Ok(()) };
        let view = self.tab().view;
        match view {
            RepoView::Prs => {
                let prs = self.cache.list_prs(repo.id).await?;
                {
                    let tab = self.tab_mut();
                    if !prs.is_empty() {
                        tab.prs_loaded.insert(repo.id);
                    }
                    replace_prs_preserving_selection(tab, prs);
                }
                self.snap_pr_to_visible();
            }
            RepoView::Issues => {
                let issues = self.cache.list_issues(repo.id).await?;
                {
                    let tab = self.tab_mut();
                    if !issues.is_empty() {
                        tab.issues_loaded.insert(repo.id);
                    }
                    replace_issues_preserving_selection(tab, issues);
                }
                self.snap_issue_to_visible();
            }
            RepoView::Releases => {
                let entries = self.cache.list_releases(repo.id).await?;
                let tab = self.tab_mut();
                if !entries.is_empty() {
                    tab.releases_loaded.insert(repo.id);
                }
                replace_releases_preserving_selection(tab, entries);
            }
            RepoView::Readme => {
                let readme = self.cache.get_readme(repo.id).await?;
                let tab = self.tab_mut();
                if let Some(rd) = readme {
                    if !rd.content.is_empty() {
                        tab.readme_loaded.insert(repo.id);
                    }
                    tab.readme = rd.content;
                } else {
                    tab.readme.clear();
                }
            }
        }
        Ok(())
    }

    async fn filter_type(&mut self, c: char) -> Result<()> {
        if self.tab().pane != Pane::Middle {
            self.search_query.push(c);
            self.snap_to_first_match().await?;
            return Ok(());
        }
        let view = self.tab().view;
        let mut committed = false;
        if c == ' ' {
            if let Some(f) = self.current_filter_mut() {
                let balanced = f.query.chars().filter(|ch| *ch == '"').count() % 2 == 0;
                if balanced {
                    let last_space = f.query.rfind(' ').map(|i| i + 1).unwrap_or(0);
                    let token = f.query[last_space..].to_string();
                    if let Some(pill) = parse_token(&token, view) {
                        let head: String = f.query[..last_space].trim_end().into();
                        f.query = head;
                        f.pills.push(pill);
                        committed = true;
                    }
                }
            }
        }
        if !committed {
            if let Some(f) = self.current_filter_mut() {
                f.query.push(c);
            }
        }
        if committed {
            self.invalidate_filter_state().await?;
        } else {
            self.snap_to_first_match().await?;
        }
        Ok(())
    }

    async fn filter_backspace(&mut self) -> Result<()> {
        if self.tab().pane != Pane::Middle {
            self.search_query.pop();
            self.snap_to_first_match().await?;
            return Ok(());
        }
        let mut popped_pill = false;
        if let Some(f) = self.current_filter_mut() {
            if f.query.is_empty() {
                if f.pop_pill().is_some() {
                    popped_pill = true;
                }
            } else {
                f.query.pop();
            }
        }
        if popped_pill {
            self.invalidate_filter_state().await?;
        } else {
            self.snap_to_first_match().await?;
        }
        Ok(())
    }

    async fn filter_shortcut(&mut self, c: char) -> Result<()> {
        if self.tab().pane != Pane::Middle {
            return Ok(());
        }
        let view = self.tab().view;
        let pill = match c {
            'a' => Some(Pill::new("author", "@me")),
            'r' if matches!(view, RepoView::Prs) => Some(Pill::new("review-requested", "@me")),
            'm' => Some(Pill::new("milestone", "")),
            'd' if matches!(view, RepoView::Prs) => Some(Pill::new("draft", "true")),
            'u' => {
                let date = (Utc::now() - chrono::Duration::days(30)).format("%Y-%m-%d").to_string();
                Some(Pill::new("updated", format!(">={}", date)))
            }
            'l' => Some(Pill::new("label", "")),
            _ => None,
        };
        let Some(pill) = pill else { return Ok(()) };
        let needs_value = pill.value.is_empty();
        if let Some(f) = self.current_filter_mut() {
            if needs_value {
                if !f.query.is_empty() && !f.query.ends_with(' ') {
                    f.query.push(' ');
                }
                f.query.push_str(&pill.qualifier);
                f.query.push(':');
            } else {
                f.pills.push(pill);
            }
        }
        if !needs_value {
            self.invalidate_filter_state().await?;
        }
        Ok(())
    }

    async fn invalidate_filter_state(&mut self) -> Result<()> {
        let key_pr = self.current_pr_selection_key();
        self.tab_mut().pr_pages.remove(&key_pr);
        if self.tab().is_all_view() {
            self.tab_mut().all_prs.clear();
        } else {
            self.tab_mut().prs.clear();
            self.tab_mut().issues.clear();
            if let Some(repo_id) = self.tab().current_repo().map(|r| r.id) {
                self.tab_mut().issue_pages.remove(&repo_id);
            }
        }
        self.request_view_data().await?;
        Ok(())
    }

    pub fn current_pr_page(&self) -> Option<&PageState> {
        self.tab().pr_pages.get(&self.current_pr_selection_key())
    }

    pub fn current_issue_page(&self) -> Option<&PageState> {
        let repo_id = self.tab().current_repo().map(|r| r.id)?;
        self.tab().issue_pages.get(&repo_id)
    }

    pub async fn request_load_more(&mut self) -> Result<()> {
        if self.tab().is_all_view() {
            let st = self.tab().pr_pages.get(&None).cloned().unwrap_or_default();
            if !st.has_more || st.loading {
                return Ok(());
            }
            let Some(cursor) = st.end_cursor.clone() else { return Ok(()) };
            let source = self.all_prs_source();
            self.tab_mut().pr_pages.entry(None).or_default().loading = true;
            self.flash("loading more PRs…");
            let _ = self
                .sync_tx
                .send(SyncRequest::LoadMoreAllPrs { source, cursor })
                .await;
            return Ok(());
        }
        let Some(repo) = self.tab().current_repo().cloned() else { return Ok(()) };
        match self.tab().view {
            RepoView::Prs => {
                let st = self.tab().pr_pages.get(&Some(repo.id)).cloned().unwrap_or_default();
                if !st.has_more || st.loading {
                    return Ok(());
                }
                let Some(cursor) = st.end_cursor.clone() else { return Ok(()) };
                let source = self.pr_list_source(&repo);
                self.tab_mut().pr_pages.entry(Some(repo.id)).or_default().loading = true;
                self.flash(&format!("loading more PRs from {}…", repo.full_name()));
                let _ = self
                    .sync_tx
                    .send(SyncRequest::LoadMorePrs { repo_id: repo.id, source, cursor })
                    .await;
            }
            RepoView::Issues => {
                let st = self.tab().issue_pages.get(&repo.id).cloned().unwrap_or_default();
                if !st.has_more || st.loading {
                    return Ok(());
                }
                let Some(cursor) = st.end_cursor.clone() else { return Ok(()) };
                let source = self.issue_list_source(&repo);
                self.tab_mut().issue_pages.entry(repo.id).or_default().loading = true;
                self.flash(&format!("loading more issues from {}…", repo.full_name()));
                let _ = self
                    .sync_tx
                    .send(SyncRequest::LoadMoreIssues { repo_id: repo.id, source, cursor })
                    .await;
            }
            RepoView::Releases | RepoView::Readme => {}
        }
        Ok(())
    }

    pub async fn request_view_data(&mut self) -> Result<()> {
        if self.tab().is_feed_view() {
            let _ = self.sync_tx.send(SyncRequest::RefreshFeed).await;
            return Ok(());
        }
        if self.tab().is_all_view() {
            self.ensure_filter_seeded(RepoView::Prs);
            let source = self.all_prs_source();
            let _ = self.sync_tx.send(SyncRequest::RefreshAllPrs { source }).await;
            return Ok(());
        }
        let view = self.tab().view;
        let Some(repo) = self.tab().current_repo().cloned() else { return Ok(()) };
        match view {
            RepoView::Prs => {
                self.ensure_filter_seeded(RepoView::Prs);
                let source = self.pr_list_source(&repo);
                let _ = self
                    .sync_tx
                    .send(SyncRequest::RefreshPrs { repo_id: repo.id, source })
                    .await;
            }
            RepoView::Issues => {
                self.ensure_filter_seeded(RepoView::Issues);
                let source = self.issue_list_source(&repo);
                let _ = self
                    .sync_tx
                    .send(SyncRequest::RefreshIssues { repo_id: repo.id, source })
                    .await;
            }
            RepoView::Releases => {
                let _ = self
                    .sync_tx
                    .send(SyncRequest::RefreshReleases {
                        repo_id: repo.id,
                        owner: repo.owner.clone(),
                        name: repo.name.clone(),
                        allow_commits: true,
                    })
                    .await;
            }
            RepoView::Readme => {
                let _ = self
                    .sync_tx
                    .send(SyncRequest::RefreshReadme {
                        repo_id: repo.id,
                        owner: repo.owner.clone(),
                        name: repo.name.clone(),
                    })
                    .await;
            }
        }
        Ok(())
    }

    fn build_search_query(&self, view: RepoView, repo: Option<&Repo>) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(r) = repo {
            parts.push(format!("repo:{}", r.full_name()));
        } else {
            parts.push("author:@me".into());
        }
        match view {
            RepoView::Issues => parts.push("is:issue".into()),
            _ => parts.push("is:pr".into()),
        }
        let filter = match view {
            RepoView::Issues => repo.and_then(|r| self.tab().issue_filter.get(&r.id)),
            _ => self.tab().pr_filter.get(&self.current_pr_selection_key()),
        };
        let pill_part = filter.map(|f| f.search_query()).unwrap_or_default();
        let has_state_pill = filter
            .map(|f| f.pills.iter().any(|p| p.qualifier == "is" && (p.value == "open" || p.value == "closed" || p.value == "merged")))
            .unwrap_or(false);
        let has_sort_pill = filter
            .map(|f| f.pills.iter().any(|p| p.qualifier == "sort"))
            .unwrap_or(false);
        if !pill_part.is_empty() {
            parts.push(pill_part);
        }
        if !self.show_closed && !has_state_pill {
            parts.push("is:open".into());
        }
        if !has_sort_pill {
            parts.push("sort:updated-desc".into());
        }
        parts.join(" ")
    }

    /// True when the user has attached filter pills to the current view, in
    /// which case only the search API can express the query.
    fn has_filter_pills(&self, view: RepoView, repo: Option<&Repo>) -> bool {
        let filter = match view {
            RepoView::Issues => repo.and_then(|r| self.tab().issue_filter.get(&r.id)),
            _ => self.tab().pr_filter.get(&self.current_pr_selection_key()),
        };
        filter.map(|f| !f.pills.is_empty()).unwrap_or(false)
    }

    /// Pick how to fetch a repo's PR list. The plain (unfiltered) view uses
    /// the direct repository listing so results are immediately consistent
    /// and the cache can be reconciled; filter pills force the search API.
    fn pr_list_source(&self, repo: &Repo) -> ListSource {
        if self.has_filter_pills(RepoView::Prs, Some(repo)) {
            ListSource::Search { query: self.build_search_query(RepoView::Prs, Some(repo)) }
        } else {
            ListSource::Repo {
                owner: repo.owner.clone(),
                name: repo.name.clone(),
                include_closed: self.show_closed,
            }
        }
    }

    fn issue_list_source(&self, repo: &Repo) -> ListSource {
        if self.has_filter_pills(RepoView::Issues, Some(repo)) {
            ListSource::Search { query: self.build_search_query(RepoView::Issues, Some(repo)) }
        } else {
            ListSource::Repo {
                owner: repo.owner.clone(),
                name: repo.name.clone(),
                include_closed: self.show_closed,
            }
        }
    }

    fn all_prs_source(&self) -> AllSource {
        if self.has_filter_pills(RepoView::Prs, None) {
            AllSource::Search { query: self.build_search_query(RepoView::Prs, None) }
        } else {
            AllSource::Viewer { include_closed: self.show_closed }
        }
    }

    pub fn bootstrap_all_prs_source(&mut self) -> AllSource {
        self.ensure_filter_seeded(RepoView::Prs);
        self.all_prs_source()
    }

    fn ensure_filter_seeded(&mut self, view: RepoView) {
        const SEED_THRESHOLD: i64 = 200;
        let date = (Utc::now() - chrono::Duration::days(30)).format("%Y-%m-%d").to_string();
        let seeded_pill = Pill::new("updated", format!(">={}", date));
        match view {
            RepoView::Prs => {
                let key = self.current_pr_selection_key();
                if !self.tab_mut().pr_filter_seeded.insert(key) {
                    return;
                }
                let should_seed = self
                    .tab()
                    .current_repo()
                    .map(|r| r.open_pr_count > SEED_THRESHOLD)
                    .unwrap_or(false);
                if should_seed {
                    let entry = self.tab_mut().pr_filter.entry(key).or_default();
                    if !entry.pills.iter().any(|p| p.qualifier == "updated") {
                        entry.pills.push(seeded_pill);
                    }
                }
            }
            RepoView::Issues => {
                let Some(repo) = self.tab().current_repo().cloned() else { return };
                if !self.tab_mut().issue_filter_seeded.insert(repo.id) {
                    return;
                }
                if repo.open_issue_count > SEED_THRESHOLD {
                    let entry = self.tab_mut().issue_filter.entry(repo.id).or_default();
                    if !entry.pills.iter().any(|p| p.qualifier == "updated") {
                        entry.pills.push(seeded_pill);
                    }
                }
            }
            RepoView::Releases | RepoView::Readme => {}
        }
    }

    pub async fn handle_key(&mut self, k: KeyEvent) -> Result<()> {
        if k.kind != KeyEventKind::Press {
            return Ok(());
        }
        if matches!(k.code, KeyCode::Char('c')) && k.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return Ok(());
        }
        if self.diff_view.is_some() {
            self.handle_diff_key(k).await?;
            return Ok(());
        }
        if !matches!(self.overlay, Overlay::None) {
            self.handle_overlay_key(k).await?;
            return Ok(());
        }
        if self.tab().detail.is_some() {
            self.handle_detail_key(k).await?;
            return Ok(());
        }
        self.handle_main_key(k).await
    }

    async fn handle_diff_key(&mut self, k: KeyEvent) -> Result<()> {
        let Some(view) = self.diff_view.as_mut() else { return Ok(()) };
        // Only structural changes (mode toggle, collapse, refetch) force a
        // full redraw — scrolling alone is handled cleanly by the row
        // painter so we avoid the visual flicker.
        let mut need_clear = false;
        match (k.code, k.modifiers) {
            (KeyCode::PageDown, _) | (KeyCode::Char('d'), KeyModifiers::CONTROL) => {
                let max = view.max_scroll.get();
                view.scroll = view.scroll.saturating_add(15).min(max);
            }
            (KeyCode::PageUp, _) | (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                view.scroll = view.scroll.saturating_sub(15);
            }
            (KeyCode::Char('q'), _) | (KeyCode::Esc, _) | (KeyCode::Char('d'), _) => {
                self.diff_view = None;
                need_clear = true;
            }
            (KeyCode::Tab, _) => {
                view.mode = match view.mode {
                    DiffMode::Unified => DiffMode::Split,
                    DiffMode::Split => DiffMode::Unified,
                };
                view.h_scroll = 0;
                need_clear = true;
            }
            (KeyCode::Char('w'), _) => {
                view.word_diff = !view.word_diff;
                need_clear = true;
            }
            (KeyCode::Char('j'), _) | (KeyCode::Down, _) => {
                let max = view.max_scroll.get();
                view.scroll = view.scroll.saturating_add(1).min(max);
            }
            (KeyCode::Char('k'), _) | (KeyCode::Up, _) => {
                view.scroll = view.scroll.saturating_sub(1);
            }
            (KeyCode::Char('g'), _) => {
                view.scroll = 0;
            }
            (KeyCode::Char('G'), _) => {
                view.scroll = view.max_scroll.get();
            }
            (KeyCode::Char('h'), _) | (KeyCode::Left, _) => {
                view.h_scroll = view.h_scroll.saturating_sub(8);
            }
            (KeyCode::Char('l'), _) | (KeyCode::Right, _) => {
                view.h_scroll = view.h_scroll.saturating_add(8);
            }
            (KeyCode::Char('0'), _) => {
                view.h_scroll = 0;
            }
            (KeyCode::Char(']'), _) | (KeyCode::Char('}'), _) => {
                let starts: Vec<u16> = view.file_starts.borrow().clone();
                if !starts.is_empty() {
                    let cur = starts.iter().rposition(|&s| s <= view.scroll).unwrap_or(0);
                    if cur + 1 < starts.len() {
                        view.scroll = starts[cur + 1];
                    } else {
                        view.scroll = view.max_scroll.get();
                    }
                }
            }
            (KeyCode::Char('['), _) | (KeyCode::Char('{'), _) => {
                let starts: Vec<u16> = view.file_starts.borrow().clone();
                if !starts.is_empty() {
                    let cur = starts.iter().rposition(|&s| s <= view.scroll).unwrap_or(0);
                    if cur > 0 {
                        view.scroll = starts[cur - 1];
                    } else {
                        view.scroll = 0;
                    }
                }
            }
            (KeyCode::Enter, _) | (KeyCode::Char(' '), _) => {
                let starts: Vec<u16> = view.file_starts.borrow().clone();
                if !starts.is_empty() {
                    let cur = starts.iter().rposition(|&s| s <= view.scroll).unwrap_or(0);
                    if let Some(c) = view.file_collapsed.get_mut(cur) {
                        *c = !*c;
                        view.scroll = starts[cur];
                        need_clear = true;
                    }
                }
            }
            (KeyCode::Char('z'), _) => {
                let any_open = view.file_collapsed.iter().any(|c| !*c);
                for c in view.file_collapsed.iter_mut() {
                    *c = any_open;
                }
                view.scroll = 0;
                need_clear = true;
            }
            (KeyCode::Char('R'), _) => {
                let (rfn, num) = (view.repo_full_name.clone(), view.number);
                view.status = DiffStatus::Loading;
                let (owner, name, _) = parse_repo(&rfn, num as u64);
                let _ = self
                    .sync_tx
                    .send(crate::sync::SyncRequest::FetchPrDiff { owner, name, number: num })
                    .await;
                need_clear = true;
            }
            _ => {}
        }
        if need_clear {
            self.needs_full_redraw = true;
        }
        Ok(())
    }

    async fn handle_main_key(&mut self, k: KeyEvent) -> Result<()> {
        let buf_active = self
            .key_buffer_at
            .map(|t| t.elapsed() < Duration::from_millis(700))
            .unwrap_or(false);
        if !buf_active {
            self.key_buffer.clear();
        }
        match (k.code, k.modifiers) {
            (KeyCode::Char('q'), _) => self.should_quit = true,
            (KeyCode::Char('?'), _) | (KeyCode::Char('~'), _) => self.overlay = Overlay::Help,
            (KeyCode::Char(':'), _) => {
                self.overlay = Overlay::Palette;
                self.palette_query.clear();
                self.palette_idx = 0;
            }
            (KeyCode::Char('/'), _) | (KeyCode::Char('f'), _) => {
                self.overlay = Overlay::Search;
            }
            (KeyCode::Esc, _) if !self.search_query.is_empty() => {
                self.search_query.clear();
            }
            (KeyCode::Char('t'), _) => self.new_tab().await?,
            (KeyCode::Char('x'), _) => self.close_tab(),
            (KeyCode::Char(c), _) if c.is_ascii_digit() && c != '0' => {
                let n = (c as u8 - b'0') as usize - 1;
                if n < self.tabs.len() {
                    self.active_tab = n;
                }
            }
            (KeyCode::Char('R'), _) => {
                {
                    let tab = self.tab_mut();
                    tab.all_prs.clear();
                    tab.prs.clear();
                    tab.issues.clear();
                    tab.releases.clear();
                    tab.feed.clear();
                    tab.pr_pages.clear();
                    tab.issue_pages.clear();
                }
                let _ = self.sync_tx.send(SyncRequest::RefreshRepos).await;
                if self.tab().is_feed_view() {
                    let _ = self.sync_tx.send(SyncRequest::RefreshFeed).await;
                }
                self.request_view_data().await?;
                self.flash("refreshing");
            }
            (KeyCode::Char('L'), _) if self.tab().pane == Pane::Middle => {
                self.request_load_more().await?;
            }
            (KeyCode::Tab, _) => {
                self.cycle_view();
                self.refresh_current_view().await?;
                self.request_view_data().await?;
            }
            (KeyCode::Char('p'), _) => {
                self.tab_mut().view = RepoView::Prs;
                self.refresh_current_view().await?;
                self.request_view_data().await?;
            }
            (KeyCode::Char('i'), _) => {
                self.tab_mut().view = RepoView::Issues;
                self.refresh_current_view().await?;
                self.request_view_data().await?;
            }
            (KeyCode::Char('v'), _) => {
                self.tab_mut().view = RepoView::Releases;
                self.refresh_current_view().await?;
                self.request_view_data().await?;
            }
            (KeyCode::Char('j'), _) | (KeyCode::Down, _) => self.move_down().await?,
            (KeyCode::Char('k'), _) | (KeyCode::Up, _) => self.move_up().await?,
            (KeyCode::PageDown, _) | (KeyCode::Char('d'), KeyModifiers::CONTROL) => {
                self.move_page_down().await?
            }
            (KeyCode::PageUp, _) | (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                self.move_page_up().await?
            }
            (KeyCode::Char('h'), _) | (KeyCode::Left, _) => self.move_left(),
            (KeyCode::Char('l'), _) | (KeyCode::Right, _) | (KeyCode::Enter, _) => {
                self.move_right_or_open().await?
            }
            (KeyCode::Char('G'), _) => self.move_bottom().await?,
            (KeyCode::Char('g'), _) => {
                if self.key_buffer == "g" {
                    self.move_top().await?;
                    self.key_buffer.clear();
                } else {
                    self.key_buffer = "g".into();
                    self.key_buffer_at = Some(Instant::now());
                }
            }
            (KeyCode::Char('o'), _) => self.open_in_browser(),
            (KeyCode::Char('y'), _) => self.yank_url(),
            (KeyCode::Char('s'), _) if self.tab().pane == Pane::Repos => self.toggle_star().await?,
            (KeyCode::Char(','), _) if self.tab().pane == Pane::Repos => self.toggle_pin().await?,
            (KeyCode::Char('H'), _) if self.tab().pane == Pane::Repos => self.toggle_hidden_repo().await?,
            (KeyCode::Char('.'), _) if self.tab().pane == Pane::Repos => self.toggle_show_hidden(),
            (KeyCode::Char('.'), _) => self.toggle_show_closed().await?,
            (KeyCode::Char('c'), _) if self.tab().pane == Pane::Repos => {
                if self.key_buffer == "c" {
                    self.print_cd_path();
                    self.key_buffer.clear();
                } else {
                    self.key_buffer = "c".into();
                    self.key_buffer_at = Some(Instant::now());
                }
            }
            (KeyCode::Char('d'), _) if self.tab().pane == Pane::Repos => {
                if self.key_buffer == "c" {
                    self.print_cd_path();
                    self.key_buffer.clear();
                }
            }
            (KeyCode::Char('c'), _) if self.tab().pane == Pane::Middle => {
                if let Some(t) = self.target_any() {
                    self.start_comment(t);
                }
            }
            (KeyCode::Char('a'), _) if self.tab().pane == Pane::Middle => {
                if let Some(pr) = self.target_pr().filter(|p| is_open(&p.state)) {
                    self.flash(&format!("approving #{}…", pr.number));
                    self.pending_action = Some(PendingAction::Approve(pr));
                }
            }
            (KeyCode::Char('A'), _) if self.tab().pane == Pane::Middle => {
                if let Some(pr) = self.target_pr().filter(|p| is_open(&p.state)) {
                    self.start_request_changes(pr);
                }
            }
            (KeyCode::Char('m'), _) if self.tab().pane == Pane::Middle => {
                if let Some(pr) = self.target_pr().filter(|p| is_open(&p.state)) {
                    self.overlay = Overlay::Confirm(ConfirmKind::Merge {
                        pr,
                        method: MergeMethodChoice::Squash,
                    });
                }
            }
            (KeyCode::Char('d'), _) if self.tab().pane == Pane::Middle => {
                if let Some(pr) = self.target_pr() {
                    self.show_diff_for(&pr).await;
                }
            }
            (KeyCode::Char('D'), _) if self.tab().pane == Pane::Middle => {
                if let Some(t) = self.target_any().filter(|t| is_open(target_state(t))) {
                    self.overlay = Overlay::Confirm(ConfirmKind::Close { target: t, choice: ConfirmChoice::Yes });
                }
            }
            (KeyCode::Char('U'), _) if self.tab().pane == Pane::Middle => {
                if let Some(t) = self.target_any().filter(|t| is_closed_not_merged(target_state(t))) {
                    self.flash(&format!("reopening #{}…", t.number()));
                    self.pending_action = Some(PendingAction::Reopen(t));
                }
            }
            (KeyCode::Char('r'), _) if self.tab().pane == Pane::Middle => {
                if let Some(t) = self.target_any() {
                    self.start_rename(t);
                }
            }
            (KeyCode::Char('n'), _) => match self.tab().view {
                RepoView::Prs => self.start_new_pr().await?,
                RepoView::Issues => self.start_new_issue().await?,
                RepoView::Releases | RepoView::Readme => {}
            },
            _ => {}
        }
        Ok(())
    }

    async fn handle_detail_key(&mut self, k: KeyEvent) -> Result<()> {
        match (k.code, k.modifiers) {
            (KeyCode::Char('q'), _) | (KeyCode::Esc, _) | (KeyCode::Char('h'), _) | (KeyCode::Left, _) => {
                self.tab_mut().detail = None;
                self.tab_mut().detail_scroll = 0;
            }
            (KeyCode::Char('j'), _) | (KeyCode::Down, _) => {
                let max = self.tab().detail_max_scroll.get();
                self.tab_mut().detail_scroll = self.tab().detail_scroll.saturating_add(1).min(max);
            }
            (KeyCode::Char('k'), _) | (KeyCode::Up, _) => {
                self.tab_mut().detail_scroll = self.tab().detail_scroll.saturating_sub(1);
            }
            (KeyCode::PageDown, _) | (KeyCode::Char('d'), KeyModifiers::CONTROL) => {
                let max = self.tab().detail_max_scroll.get();
                self.tab_mut().detail_scroll = self.tab().detail_scroll.saturating_add(10).min(max);
            }
            (KeyCode::PageUp, _) | (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                self.tab_mut().detail_scroll = self.tab().detail_scroll.saturating_sub(10);
            }
            (KeyCode::Char('o'), _) => self.open_in_browser(),
            (KeyCode::Char('y'), _) => self.yank_url(),
            (KeyCode::Char('m'), _) => {
                if let Some(pr) = self.target_pr().filter(|p| is_open(&p.state)) {
                    self.overlay = Overlay::Confirm(ConfirmKind::Merge {
                        pr,
                        method: MergeMethodChoice::Squash,
                    });
                }
            }
            (KeyCode::Char('a'), _) => {
                if let Some(pr) = self.target_pr().filter(|p| is_open(&p.state)) {
                    self.flash(&format!("approving #{}…", pr.number));
                    self.pending_action = Some(PendingAction::Approve(pr));
                }
            }
            (KeyCode::Char('A'), _) => {
                if let Some(pr) = self.target_pr().filter(|p| is_open(&p.state)) {
                    self.start_request_changes(pr);
                }
            }
            (KeyCode::Char('c'), _) => {
                if let Some(t) = self.target_any() {
                    self.start_comment(t);
                }
            }
            (KeyCode::Char('d'), _) => {
                if let Some(pr) = self.target_pr() {
                    self.show_diff_for(&pr).await;
                }
            }
            (KeyCode::Char('r'), _) => {
                if let Some(t) = self.target_any() {
                    self.start_rename(t);
                }
            }
            (KeyCode::Char('D'), _) | (KeyCode::Char('C'), _) => {
                if let Some(t) = self.target_any().filter(|t| is_open(target_state(t))) {
                    self.overlay = Overlay::Confirm(ConfirmKind::Close { target: t, choice: ConfirmChoice::Yes });
                }
            }
            (KeyCode::Char('U'), _) => {
                if let Some(t) = self.target_any().filter(|t| is_closed_not_merged(target_state(t))) {
                    self.flash(&format!("reopening #{}…", t.number()));
                    self.pending_action = Some(PendingAction::Reopen(t));
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn handle_overlay_key(&mut self, k: KeyEvent) -> Result<()> {
        match self.overlay.clone() {
            Overlay::Help => match (k.code, k.modifiers) {
                (KeyCode::Esc, _) | (KeyCode::Char('?'), _) | (KeyCode::Char('~'), _) => {
                    self.overlay = Overlay::None;
                    self.help_filter.clear();
                    self.help_scroll = 0;
                }
                (KeyCode::Down, _) => {
                    let max = self.help_max_scroll.get();
                    self.help_scroll = self.help_scroll.saturating_add(1).min(max);
                }
                (KeyCode::Up, _) => {
                    self.help_scroll = self.help_scroll.saturating_sub(1);
                }
                (KeyCode::PageDown, _) => {
                    let max = self.help_max_scroll.get();
                    self.help_scroll = self.help_scroll.saturating_add(PAGE_JUMP as u16).min(max);
                }
                (KeyCode::PageUp, _) => {
                    self.help_scroll = self.help_scroll.saturating_sub(PAGE_JUMP as u16);
                }
                (KeyCode::Home, _) => self.help_scroll = 0,
                (KeyCode::End, _) => self.help_scroll = self.help_max_scroll.get(),
                (KeyCode::Backspace, _) => {
                    self.help_filter.pop();
                    self.help_scroll = 0;
                }
                (KeyCode::Char(c), _) => {
                    self.help_filter.push(c);
                    self.help_scroll = 0;
                }
                _ => {}
            },
            Overlay::Search => match (k.code, k.modifiers) {
                (KeyCode::Esc, _) => {
                    self.overlay = Overlay::None;
                    self.search_query.clear();
                }
                (KeyCode::Enter, _) => self.overlay = Overlay::None,
                (KeyCode::Down, _) => self.move_down().await?,
                (KeyCode::Up, _) => self.move_up().await?,
                (KeyCode::PageDown, _) => self.move_page_down().await?,
                (KeyCode::PageUp, _) => self.move_page_up().await?,
                (KeyCode::Right, _) => {
                    self.overlay = Overlay::None;
                    self.move_right_or_open().await?;
                }
                (KeyCode::Backspace, _) => self.filter_backspace().await?,
                (KeyCode::Char(c), KeyModifiers::CONTROL) => {
                    self.filter_shortcut(c).await?;
                }
                (KeyCode::Char(c), _) => self.filter_type(c).await?,
                _ => {}
            },
            Overlay::Palette => match (k.code, k.modifiers) {
                (KeyCode::Esc, _) => {
                    self.overlay = Overlay::None;
                    self.palette_query.clear();
                }
                (KeyCode::Backspace, _) => {
                    self.palette_query.pop();
                }
                (KeyCode::Down, _) => self.palette_idx += 1,
                (KeyCode::Up, _) => self.palette_idx = self.palette_idx.saturating_sub(1),
                (KeyCode::Enter, _) => {
                    let cmd = crate::ui::palette::execute(self).await;
                    self.overlay = Overlay::None;
                    self.palette_query.clear();
                    if let Err(e) = cmd {
                        self.last_error = Some(e.to_string());
                    }
                }
                (KeyCode::Char(c), _) => {
                    self.palette_query.push(c);
                    self.palette_idx = 0;
                }
                _ => {}
            },
            Overlay::NewPr => crate::ui::new_pr::handle_key(self, k).await?,
            Overlay::NewIssue => crate::ui::new_issue::handle_key(self, k).await?,
            Overlay::Confirm(kind) => self.handle_confirm_key(k, kind).await?,
            Overlay::Input(kind) => self.handle_input_key(k, kind).await?,
            Overlay::None => {}
        }
        Ok(())
    }

    async fn handle_confirm_key(&mut self, k: KeyEvent, kind: ConfirmKind) -> Result<()> {
        match k.code {
            KeyCode::Esc => self.overlay = Overlay::None,
            KeyCode::Char('n') | KeyCode::Char('N') => self.overlay = Overlay::None,
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.overlay = Overlay::None;
                self.queue_confirm_action(kind);
            }
            KeyCode::Enter => {
                self.overlay = Overlay::None;
                match &kind {
                    ConfirmKind::Merge { .. } => self.queue_confirm_action(kind),
                    ConfirmKind::Close { choice, .. } => {
                        if matches!(choice, ConfirmChoice::Yes) {
                            self.queue_confirm_action(kind);
                        }
                    }
                }
            }
            KeyCode::Left | KeyCode::Char('h') => {
                if let ConfirmKind::Close { target, .. } = kind {
                    self.overlay = Overlay::Confirm(ConfirmKind::Close {
                        target,
                        choice: ConfirmChoice::Yes,
                    });
                }
            }
            KeyCode::Right | KeyCode::Char('l') => {
                if let ConfirmKind::Close { target, .. } = kind {
                    self.overlay = Overlay::Confirm(ConfirmKind::Close {
                        target,
                        choice: ConfirmChoice::No,
                    });
                }
            }
            KeyCode::Tab => {
                if let ConfirmKind::Close { target, choice } = kind {
                    let next = match choice {
                        ConfirmChoice::Yes => ConfirmChoice::No,
                        ConfirmChoice::No => ConfirmChoice::Yes,
                    };
                    self.overlay = Overlay::Confirm(ConfirmKind::Close { target, choice: next });
                }
            }
            KeyCode::Char('s') => {
                if let ConfirmKind::Merge { pr, .. } = kind {
                    self.overlay = Overlay::Confirm(ConfirmKind::Merge {
                        pr,
                        method: MergeMethodChoice::Squash,
                    });
                }
            }
            KeyCode::Char('m') => {
                if let ConfirmKind::Merge { pr, .. } = kind {
                    self.overlay = Overlay::Confirm(ConfirmKind::Merge {
                        pr,
                        method: MergeMethodChoice::Merge,
                    });
                }
            }
            KeyCode::Char('r') => {
                if let ConfirmKind::Merge { pr, .. } = kind {
                    self.overlay = Overlay::Confirm(ConfirmKind::Merge {
                        pr,
                        method: MergeMethodChoice::Rebase,
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn queue_confirm_action(&mut self, kind: ConfirmKind) {
        match kind {
            ConfirmKind::Merge { pr, method } => {
                self.flash(&format!("merging #{} ({})…", pr.number, method.label()));
                self.pending_action = Some(PendingAction::Merge { pr, method });
            }
            ConfirmKind::Close { target, .. } => {
                self.flash(&format!("closing #{}…", target.number()));
                self.pending_action = Some(PendingAction::Close(target));
            }
        }
    }

    async fn handle_input_key(&mut self, k: KeyEvent, kind: InputKind) -> Result<()> {
        match k.code {
            KeyCode::Esc => {
                self.overlay = Overlay::None;
                self.input_buffer.clear();
            }
            KeyCode::Enter => {
                let body = std::mem::take(&mut self.input_buffer);
                self.overlay = Overlay::None;
                match kind {
                    InputKind::Comment(t) => {
                        if !body.trim().is_empty() {
                            self.flash(&format!("commenting on #{}…", t.number()));
                            self.pending_action = Some(PendingAction::Comment { target: t, body });
                        }
                    }
                    InputKind::RequestChanges(pr) => {
                        self.flash(&format!("requesting changes on #{}…", pr.number));
                        self.pending_action =
                            Some(PendingAction::RequestChanges { pr, body });
                    }
                    InputKind::Rename(t) => {
                        if !body.trim().is_empty() {
                            self.flash(&format!("renaming #{}…", t.number()));
                            self.pending_action =
                                Some(PendingAction::Rename { target: t, title: body });
                        }
                    }
                }
            }
            KeyCode::Backspace => {
                self.input_buffer.pop();
            }
            KeyCode::Char(c) => self.input_buffer.push(c),
            _ => {}
        }
        Ok(())
    }

    pub fn cycle_view(&mut self) {
        let v = match self.tab().view {
            RepoView::Prs => RepoView::Issues,
            RepoView::Issues => RepoView::Releases,
            RepoView::Releases => RepoView::Readme,
            RepoView::Readme => RepoView::Prs,
        };
        self.tab_mut().view = v;
    }

    pub fn filtered_repo_indices(&self) -> Vec<usize> {
        let base: Vec<usize> = self
            .tab()
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| self.show_hidden || !r.hidden)
            .map(|(i, _)| i)
            .collect();
        if self.search_query.is_empty() || self.tab().pane != Pane::Repos {
            return base;
        }
        fuzzy_filter(
            base.iter().map(|&i| (i, &self.tab().repos[i])),
            &self.search_query,
            |(_, r)| format!("{}/{}", r.owner, r.name),
        )
        .into_iter()
        .map(|(i, _)| i)
        .collect()
    }

    pub fn filtered_pr_indices(&self) -> Vec<usize> {
        let list = if self.tab().is_all_view() { &self.tab().all_prs } else { &self.tab().prs };
        let pre: Vec<usize> = list
            .iter()
            .enumerate()
            .filter(|(_, p)| self.show_closed || p.state.eq_ignore_ascii_case("open"))
            .map(|(i, _)| i)
            .collect();
        let q = self.current_pr_filter_query();
        if q.is_empty() {
            return pre;
        }
        let m = SkimMatcherV2::default().smart_case();
        let mut scored: Vec<(usize, i64)> = pre
            .into_iter()
            .filter_map(|i| {
                let p = &list[i];
                let key = format!("{} {} {} #{}", p.repo_full_name, p.title, p.author, p.number);
                m.fuzzy_match(&key, &q).map(|score| (i, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.cmp(&a.1));
        scored.into_iter().map(|(i, _)| i).collect()
    }

    pub fn filtered_issue_indices(&self) -> Vec<usize> {
        let list = &self.tab().issues;
        let pre: Vec<usize> = list
            .iter()
            .enumerate()
            .filter(|(_, it)| self.show_closed || it.state.eq_ignore_ascii_case("open"))
            .map(|(i, _)| i)
            .collect();
        let q = self.current_issue_filter_query();
        if q.is_empty() {
            return pre;
        }
        let m = SkimMatcherV2::default().smart_case();
        let mut scored: Vec<(usize, i64)> = pre
            .into_iter()
            .filter_map(|i| {
                let it = &list[i];
                let key = format!("{} {} #{}", it.title, it.author, it.number);
                m.fuzzy_match(&key, &q).map(|score| (i, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.cmp(&a.1));
        scored.into_iter().map(|(i, _)| i).collect()
    }

    fn current_pr_filter_query(&self) -> String {
        if self.tab().pane != Pane::Middle {
            return String::new();
        }
        self.tab()
            .pr_filter
            .get(&self.current_pr_selection_key())
            .map(|f| f.query.clone())
            .unwrap_or_default()
    }

    fn current_issue_filter_query(&self) -> String {
        if self.tab().pane != Pane::Middle {
            return String::new();
        }
        let Some(repo_id) = self.tab().current_repo().map(|r| r.id) else {
            return String::new();
        };
        self.tab()
            .issue_filter
            .get(&repo_id)
            .map(|f| f.query.clone())
            .unwrap_or_default()
    }

    pub fn current_pr_filter(&self) -> Option<&FilterState> {
        self.tab().pr_filter.get(&self.current_pr_selection_key())
    }

    pub fn current_issue_filter(&self) -> Option<&FilterState> {
        let repo_id = self.tab().current_repo().map(|r| r.id)?;
        self.tab().issue_filter.get(&repo_id)
    }

    pub fn current_filter(&self) -> Option<&FilterState> {
        if self.tab().pane != Pane::Middle {
            return None;
        }
        if self.tab().is_feed_view() {
            return None;
        }
        match self.tab().view {
            RepoView::Prs => self.current_pr_filter(),
            RepoView::Issues => self.current_issue_filter(),
            RepoView::Releases | RepoView::Readme => None,
        }
    }

    pub fn current_filter_mut(&mut self) -> Option<&mut FilterState> {
        if self.tab().pane != Pane::Middle {
            return None;
        }
        if self.tab().is_feed_view() {
            return None;
        }
        match self.tab().view {
            RepoView::Prs => {
                let key = self.current_pr_selection_key();
                Some(self.tab_mut().pr_filter.entry(key).or_default())
            }
            RepoView::Issues => {
                let repo_id = self.tab().current_repo().map(|r| r.id)?;
                Some(self.tab_mut().issue_filter.entry(repo_id).or_default())
            }
            RepoView::Releases | RepoView::Readme => None,
        }
    }

    fn current_pr_selection_key(&self) -> Option<i64> {
        if self.tab().is_all_view() {
            None
        } else {
            self.tab().current_repo().map(|r| r.id)
        }
    }

    pub fn save_repo_selections(&mut self) {
        let key = self.current_pr_selection_key();
        let pr_id = self.tab().current_pr().map(|p| p.id);
        if let Some(id) = pr_id {
            self.tab_mut().pr_selection.insert(key, id);
        } else {
            self.tab_mut().pr_selection.remove(&key);
        }
        if let Some(repo_id) = self.tab().current_repo().map(|r| r.id) {
            let issue_id = self.tab().current_issue().map(|i| i.id);
            if let Some(id) = issue_id {
                self.tab_mut().issue_selection.insert(repo_id, id);
            } else {
                self.tab_mut().issue_selection.remove(&repo_id);
            }
        }
    }

    pub fn restore_repo_selections(&mut self) {
        let key = self.current_pr_selection_key();
        let saved_pr_id = self.tab().pr_selection.get(&key).copied();
        let pr_idx = if let Some(id) = saved_pr_id {
            let list = if self.tab().is_all_view() {
                &self.tab().all_prs
            } else {
                &self.tab().prs
            };
            list.iter().position(|p| p.id == id).unwrap_or(0)
        } else {
            0
        };
        self.tab_mut().pr_idx = pr_idx;

        let issue_idx = if let Some(repo_id) = self.tab().current_repo().map(|r| r.id) {
            let saved = self.tab().issue_selection.get(&repo_id).copied();
            if let Some(id) = saved {
                self.tab().issues.iter().position(|i| i.id == id).unwrap_or(0)
            } else {
                0
            }
        } else {
            0
        };
        self.tab_mut().issue_idx = issue_idx;
    }

    pub fn current_visible_pr(&self) -> Option<&PullRequest> {
        let visible = self.filtered_pr_indices();
        let idx = self.tab().pr_idx;
        if !visible.contains(&idx) {
            return None;
        }
        self.tab().current_pr()
    }

    pub fn current_visible_issue(&self) -> Option<&Issue> {
        let visible = self.filtered_issue_indices();
        let idx = self.tab().issue_idx;
        if !visible.contains(&idx) {
            return None;
        }
        self.tab().current_issue()
    }

    pub fn snap_repo_to_visible(&mut self) {
        if self.tab().is_feed_view() || self.tab().repo_idx == 0 {
            return;
        }
        let visible = self.filtered_repo_indices();
        let cur = self.tab().repo_idx - 1;
        if visible.contains(&cur) {
            return;
        }
        let new = visible
            .iter()
            .copied()
            .min_by_key(|&i| (i as isize - cur as isize).abs());
        let tab = self.tab_mut();
        match new {
            Some(i) => tab.repo_idx = i + 1,
            None => tab.repo_idx = 0,
        }
    }

    pub fn snap_pr_to_visible(&mut self) {
        let visible = self.filtered_pr_indices();
        let cur = self.tab().pr_idx;
        if visible.is_empty() {
            self.tab_mut().pr_idx = 0;
            return;
        }
        if visible.contains(&cur) {
            return;
        }
        let new = visible
            .iter()
            .copied()
            .min_by_key(|&i| (i as isize - cur as isize).abs())
            .unwrap_or(visible[0]);
        self.tab_mut().pr_idx = new;
    }

    pub fn snap_issue_to_visible(&mut self) {
        let visible = self.filtered_issue_indices();
        let cur = self.tab().issue_idx;
        if visible.is_empty() {
            self.tab_mut().issue_idx = 0;
            return;
        }
        if visible.contains(&cur) {
            return;
        }
        let new = visible
            .iter()
            .copied()
            .min_by_key(|&i| (i as isize - cur as isize).abs())
            .unwrap_or(visible[0]);
        self.tab_mut().issue_idx = new;
    }

    fn nav_repo(&mut self, delta: isize, page: bool) {
        let filtered = self.filtered_repo_indices();
        // Display rows: All (0), Feed (1), filtered repos (2..)
        let display_len = filtered.len() + 2;
        let cur_pos = self.repo_display_position(&filtered);
        let new_pos = step_pos(cur_pos, display_len, delta, page);
        let tab = self.tab_mut();
        match new_pos {
            0 => {
                tab.feed_view = false;
                tab.repo_idx = 0;
            }
            1 => {
                tab.feed_view = true;
                tab.repo_idx = 0;
            }
            n => {
                tab.feed_view = false;
                tab.repo_idx = filtered[n - 2] + 1;
            }
        }
    }

    fn repo_display_position(&self, filtered: &[usize]) -> usize {
        if self.tab().is_feed_view() {
            return 1;
        }
        if self.tab().repo_idx == 0 {
            return 0;
        }
        let target = self.tab().repo_idx - 1;
        filtered.iter().position(|&i| i == target).map(|p| p + 2).unwrap_or(0)
    }

    fn nav_pr(&mut self, delta: isize, page: bool) {
        let filtered = self.filtered_pr_indices();
        if filtered.is_empty() {
            return;
        }
        let cur = filtered.iter().position(|&i| i == self.tab().pr_idx).unwrap_or(0);
        let new = step_pos(cur, filtered.len(), delta, page);
        self.tab_mut().pr_idx = filtered[new];
    }

    fn nav_issue(&mut self, delta: isize, page: bool) {
        let filtered = self.filtered_issue_indices();
        if filtered.is_empty() {
            return;
        }
        let cur = filtered.iter().position(|&i| i == self.tab().issue_idx).unwrap_or(0);
        let new = step_pos(cur, filtered.len(), delta, page);
        self.tab_mut().issue_idx = filtered[new];
    }

    async fn move_down(&mut self) -> Result<()> {
        self.move_by(1, false).await
    }

    async fn move_up(&mut self) -> Result<()> {
        self.move_by(-1, false).await
    }

    async fn move_page_down(&mut self) -> Result<()> {
        self.move_by(1, true).await
    }

    async fn move_page_up(&mut self) -> Result<()> {
        self.move_by(-1, true).await
    }

    async fn move_by(&mut self, delta: isize, page: bool) -> Result<()> {
        match self.tab().pane {
            Pane::Repos => {
                self.save_repo_selections();
                self.nav_repo(delta, page);
                self.refresh_current_view().await?;
                self.restore_repo_selections();
                self.snap_pr_to_visible();
                self.snap_issue_to_visible();
                self.defer_prefetch();
            }
            Pane::Middle => {
                if self.tab().is_feed_view() {
                    self.nav_feed(delta, page);
                    return Ok(());
                }
                match self.tab().view {
                    RepoView::Prs => self.nav_pr(delta, page),
                    RepoView::Issues => self.nav_issue(delta, page),
                    RepoView::Releases => self.nav_release(delta, page),
                    RepoView::Readme => {
                        let step = if page { (PAGE_JUMP as i32) * delta as i32 } else { delta as i32 };
                        let max = self.tab().readme_max_scroll.get() as i32;
                        let s = (self.tab().readme_scroll as i32 + step).clamp(0, max);
                        self.tab_mut().readme_scroll = s as u16;
                    }
                }
            }
        }
        Ok(())
    }

    fn nav_release(&mut self, delta: isize, page: bool) {
        let len = self.tab().releases.len();
        if len == 0 {
            return;
        }
        let cur = self.tab().release_idx;
        let new = step_pos(cur, len, delta, page);
        self.tab_mut().release_idx = new;
    }

    fn nav_feed(&mut self, delta: isize, page: bool) {
        let len = self.tab().feed.len();
        if len == 0 {
            return;
        }
        let cur = self.tab().feed_idx;
        let new = step_pos(cur, len, delta, page);
        self.tab_mut().feed_idx = new;
    }

    async fn move_top(&mut self) -> Result<()> {
        match self.tab().pane {
            Pane::Repos => {
                self.save_repo_selections();
                self.tab_mut().feed_view = false;
                self.tab_mut().repo_idx = 0;
                self.refresh_current_view().await?;
                self.restore_repo_selections();
                self.snap_pr_to_visible();
                self.snap_issue_to_visible();
            }
            Pane::Middle => {
                if self.tab().is_feed_view() {
                    self.tab_mut().feed_idx = 0;
                    return Ok(());
                }
                match self.tab().view {
                    RepoView::Prs => {
                        let f = self.filtered_pr_indices();
                        if let Some(&i) = f.first() {
                            self.tab_mut().pr_idx = i;
                        }
                    }
                    RepoView::Issues => {
                        let f = self.filtered_issue_indices();
                        if let Some(&i) = f.first() {
                            self.tab_mut().issue_idx = i;
                        }
                    }
                    RepoView::Releases => self.tab_mut().release_idx = 0,
                    RepoView::Readme => self.tab_mut().readme_scroll = 0,
                }
            }
        }
        Ok(())
    }

    async fn move_bottom(&mut self) -> Result<()> {
        match self.tab().pane {
            Pane::Repos => {
                self.save_repo_selections();
                let f = self.filtered_repo_indices();
                let tab = self.tab_mut();
                tab.feed_view = false;
                tab.repo_idx = f.last().map(|&i| i + 1).unwrap_or(0);
                self.refresh_current_view().await?;
                self.restore_repo_selections();
                self.snap_pr_to_visible();
                self.snap_issue_to_visible();
            }
            Pane::Middle => {
                if self.tab().is_feed_view() {
                    let last = self.tab().feed.len().saturating_sub(1);
                    self.tab_mut().feed_idx = last;
                    return Ok(());
                }
                match self.tab().view {
                    RepoView::Prs => {
                        let f = self.filtered_pr_indices();
                        if let Some(&i) = f.last() {
                            self.tab_mut().pr_idx = i;
                        }
                    }
                    RepoView::Issues => {
                        let f = self.filtered_issue_indices();
                        if let Some(&i) = f.last() {
                            self.tab_mut().issue_idx = i;
                        }
                    }
                    RepoView::Releases => {
                        let last = self.tab().releases.len().saturating_sub(1);
                        self.tab_mut().release_idx = last;
                    }
                    RepoView::Readme => {
                        self.tab_mut().readme_scroll = self.tab().readme_max_scroll.get();
                    }
                }
            }
        }
        Ok(())
    }

    fn move_left(&mut self) {
        if self.tab().pane == Pane::Middle {
            self.tab_mut().pane = Pane::Repos;
        }
    }

    async fn move_right_or_open(&mut self) -> Result<()> {
        match self.tab().pane {
            Pane::Repos => {
                self.tab_mut().pane = Pane::Middle;
                self.refresh_current_view().await?;
                self.request_view_data().await?;
                if self.tab().is_feed_view() {
                    self.mark_feed_seen().await;
                }
            }
            Pane::Middle => {
                if self.tab().is_feed_view() {
                    if let Some(e) = self.tab().feed.get(self.tab().feed_idx).cloned() {
                        self.open_release_detail(e);
                    }
                    return Ok(());
                }
                match self.tab().view {
                    RepoView::Prs => {
                        if let Some(pr) = self.current_visible_pr().cloned() {
                            self.open_pr_detail(pr).await;
                        }
                    }
                    RepoView::Issues => {
                        if let Some(issue) = self.current_visible_issue().cloned() {
                            self.tab_mut().detail = Some(Detail {
                                kind: DetailKind::Issue,
                                pr: None,
                                issue: Some(issue),
                                release: None,
                                comments: Vec::new(),
                                comments_loaded: false,
                            });
                            self.tab_mut().detail_scroll = 0;
                            self.tab().detail_max_scroll.set(0);
                            self.fetch_detail_comments().await;
                        }
                    }
                    RepoView::Releases => {
                        if let Some(e) = self.tab().current_release().cloned() {
                            self.open_release_detail(e);
                        }
                    }
                    RepoView::Readme => {}
                }
            }
        }
        Ok(())
    }

    fn open_release_detail(&mut self, e: ReleaseEntry) {
        self.tab_mut().detail = Some(Detail {
            kind: DetailKind::Release,
            pr: None,
            issue: None,
            release: Some(e),
            comments: Vec::new(),
            comments_loaded: true,
        });
        self.tab_mut().detail_scroll = 0;
        self.tab().detail_max_scroll.set(0);
    }

    async fn mark_feed_seen(&mut self) {
        let now = Utc::now();
        let _ = self
            .cache
            .set_kv("feed_seen_at", &now.to_rfc3339())
            .await;
        self.feed_seen_at = Some(now);
        self.feed_unread_count = 0;
    }

    async fn refresh_feed_unread(&mut self) {
        if let Ok(c) = self.cache.count_feed_unread(self.feed_seen_at).await {
            self.feed_unread_count = c;
        }
    }

    async fn open_pr_detail(&mut self, pr: PullRequest) {
        self.tab_mut().detail = Some(Detail {
            kind: DetailKind::Pr,
            pr: Some(pr),
            issue: None,
            release: None,
            comments: Vec::new(),
            comments_loaded: false,
        });
        self.tab_mut().detail_scroll = 0;
        self.tab().detail_max_scroll.set(0);
        self.fetch_detail_comments().await;
    }

    async fn fetch_detail_comments(&mut self) {
        let Some(d) = self.tab().detail.as_ref() else { return };
        let (full, number) = if let Some(pr) = &d.pr {
            (pr.repo_full_name.clone(), pr.number)
        } else if let Some(is) = &d.issue {
            (is.repo_full_name.clone(), is.number)
        } else {
            return;
        };
        let (owner, name, _) = parse_repo(&full, number as u64);
        let _ = self
            .sync_tx
            .send(SyncRequest::FetchPrComments { owner, name, number })
            .await;
    }

    pub fn defer_prefetch(&mut self) {
        let delay = Duration::from_millis(self.config.prefetch_delay_ms);
        self.prefetch_due_at = Some(tokio::time::Instant::now() + delay);
    }

    pub async fn run_pending_prefetch(&mut self) {
        self.prefetch_due_at = None;
        self.schedule_prefetch().await;
    }

    async fn schedule_prefetch(&mut self) {
        if self.tab().is_feed_view() {
            let _ = self.sync_tx.try_send(SyncRequest::RefreshFeed);
            return;
        }
        if self.tab().is_all_view() {
            self.ensure_filter_seeded(RepoView::Prs);
            let source = self.all_prs_source();
            let _ = self.sync_tx.try_send(SyncRequest::RefreshAllPrs { source });
            return;
        }
        let view = self.tab().view;
        let Some(repo) = self.tab().current_repo().cloned() else {
            return;
        };
        let req = match view {
            RepoView::Prs => {
                self.ensure_filter_seeded(RepoView::Prs);
                let source = self.pr_list_source(&repo);
                SyncRequest::RefreshPrs { repo_id: repo.id, source }
            }
            RepoView::Issues => {
                self.ensure_filter_seeded(RepoView::Issues);
                let source = self.issue_list_source(&repo);
                SyncRequest::RefreshIssues { repo_id: repo.id, source }
            }
            RepoView::Releases => SyncRequest::RefreshReleases {
                repo_id: repo.id,
                owner: repo.owner.clone(),
                name: repo.name.clone(),
                allow_commits: true,
            },
            RepoView::Readme => SyncRequest::RefreshReadme {
                repo_id: repo.id,
                owner: repo.owner.clone(),
                name: repo.name.clone(),
            },
        };
        let _ = self.sync_tx.try_send(req);
    }

    async fn new_tab(&mut self) -> Result<()> {
        let mut tab = Tab::new();
        let repos = self.cache.list_repos().await?;
        let all_prs = self.cache.list_all_open_prs().await?;
        if !repos.is_empty() {
            tab.repos_loaded = true;
        }
        if !all_prs.is_empty() {
            tab.all_prs_loaded = true;
        }
        tab.repos = repos;
        tab.all_prs = all_prs;
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        Ok(())
    }

    fn close_tab(&mut self) {
        if self.tabs.len() <= 1 {
            self.should_quit = true;
            return;
        }
        self.tabs.remove(self.active_tab);
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
    }

    fn open_in_browser(&mut self) {
        let url = self.url_for_focus();
        if let Some(u) = url {
            let _ = open::that(&u);
            self.flash(&format!("opened {}", u));
        }
    }

    fn yank_url(&mut self) {
        if let Some(u) = self.url_for_focus() {
            if let Ok(mut cb) = arboard::Clipboard::new() {
                let _ = cb.set_text(u.clone());
                self.flash(&format!("yanked {}", u));
            }
        }
    }

    fn url_for_focus(&self) -> Option<String> {
        if let Some(d) = &self.tab().detail {
            if let Some(pr) = &d.pr {
                return Some(pr.html_url());
            }
            if let Some(is) = &d.issue {
                return Some(is.html_url());
            }
            if let Some(r) = &d.release {
                return Some(r.url.clone()).filter(|u| !u.is_empty());
            }
        }
        match self.tab().pane {
            Pane::Repos => self.tab().current_repo().map(|r| r.html_url()),
            Pane::Middle => {
                if self.tab().is_feed_view() {
                    return self
                        .tab()
                        .feed
                        .get(self.tab().feed_idx)
                        .map(|e| e.url.clone())
                        .filter(|u| !u.is_empty());
                }
                match self.tab().view {
                    RepoView::Prs => self.current_visible_pr().map(|p| p.html_url()),
                    RepoView::Issues => self.current_visible_issue().map(|i| i.html_url()),
                    RepoView::Releases => self
                        .tab()
                        .current_release()
                        .map(|e| e.url.clone())
                        .filter(|u| !u.is_empty()),
                    RepoView::Readme => self.tab().current_repo().map(|r| r.html_url()),
                }
            }
        }
    }

    async fn toggle_show_closed(&mut self) -> Result<()> {
        self.show_closed = !self.show_closed;
        self.flash(if self.show_closed {
            "showing closed"
        } else {
            "hiding closed"
        });
        {
            let tab = self.tab_mut();
            tab.pr_pages.clear();
            tab.issue_pages.clear();
            tab.all_prs_loaded = false;
            tab.prs_loaded.clear();
            tab.issues_loaded.clear();
        }
        // Reload the visible list from cache so the user keeps seeing the
        // PRs/issues they had during the refetch; the show_closed flag
        // changes the filter immediately, and any PRs newly relevant under
        // the new mode will be merged in once sync responds.
        self.refresh_current_view().await?;
        self.request_view_data().await?;
        Ok(())
    }

    async fn toggle_pin(&mut self) -> Result<()> {
        let Some(repo) = self.tab().current_repo().cloned() else { return Ok(()) };
        let new_pinned = !repo.pinned;
        self.cache.set_pinned(repo.id, new_pinned).await?;
        self.flash(if new_pinned { "pinned" } else { "unpinned" });
        let repos = self.cache.list_repos().await?;
        for tab in self.tabs.iter_mut() {
            replace_repos_preserving_selection(tab, repos.clone());
        }
        Ok(())
    }

    async fn toggle_hidden_repo(&mut self) -> Result<()> {
        let Some(repo) = self.tab().current_repo().cloned() else { return Ok(()) };
        let new_hidden = !repo.hidden;
        self.cache.set_hidden(repo.id, new_hidden).await?;
        let msg = if new_hidden {
            format!("hid {}", repo.full_name())
        } else {
            format!("unhid {}", repo.full_name())
        };
        self.flash(&msg);
        let repos = self.cache.list_repos().await?;
        for tab in self.tabs.iter_mut() {
            replace_repos_preserving_selection(tab, repos.clone());
        }
        if !self.show_hidden {
            self.snap_repo_to_visible();
        }
        Ok(())
    }

    fn toggle_show_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.flash(if self.show_hidden {
            "showing hidden repos"
        } else {
            "hiding hidden repos"
        });
        if !self.show_hidden {
            self.snap_repo_to_visible();
        }
    }

    async fn toggle_star(&mut self) -> Result<()> {
        if let Some(repo) = self.tab().current_repo().cloned() {
            if repo.starred {
                self.gh.unstar(&repo.owner, &repo.name).await?;
                self.flash(&format!("unstarred {}", repo.full_name()));
            } else {
                self.gh.star(&repo.owner, &repo.name).await?;
                self.flash(&format!("starred {}", repo.full_name()));
            }
            let _ = self.sync_tx.send(SyncRequest::RefreshRepos).await;
        }
        Ok(())
    }

    fn print_cd_path(&mut self) {
        let Some(repo) = self.tab().current_repo() else { return };
        let root = self.config.local_repos_root_expanded();
        let candidates = [
            root.join(&repo.name),
            root.join(format!("{}-{}", repo.owner, repo.name)),
            root.join(&repo.owner).join(&repo.name),
        ];
        let path = candidates.iter().find(|p| p.exists()).cloned();
        if let Some(path) = path {
            if let Some(file) = &self.cd_file {
                let _ = std::fs::write(file, path.to_string_lossy().as_bytes());
                self.should_quit = true;
            } else {
                self.flash(&format!("path: {}", path.display()));
            }
        } else {
            self.flash(&format!("local repo not found under {}", root.display()));
        }
    }

    pub fn target_pr(&self) -> Option<PullRequest> {
        if let Some(d) = &self.tab().detail {
            if let Some(pr) = &d.pr {
                return Some(pr.clone());
            }
        }
        if self.tab().pane == Pane::Middle && self.tab().view == RepoView::Prs {
            return self.current_visible_pr().cloned();
        }
        None
    }

    pub fn target_issue(&self) -> Option<Issue> {
        if let Some(d) = &self.tab().detail {
            if let Some(is) = &d.issue {
                return Some(is.clone());
            }
        }
        if self.tab().pane == Pane::Middle && self.tab().view == RepoView::Issues {
            return self.current_visible_issue().cloned();
        }
        None
    }

    pub fn target_any(&self) -> Option<Target> {
        if let Some(pr) = self.target_pr() {
            return Some(Target::Pr(pr));
        }
        if let Some(is) = self.target_issue() {
            return Some(Target::Issue(is));
        }
        None
    }

    pub async fn execute_pending_action(&mut self) -> Result<()> {
        let Some(action) = self.pending_action.take() else { return Ok(()) };
        match action {
            PendingAction::Merge { pr, method } => self.do_merge(&pr, method).await,
            PendingAction::Close(t) => self.do_close(&t).await,
            PendingAction::Reopen(t) => self.do_reopen(&t).await,
            PendingAction::Approve(pr) => self.do_approve(&pr).await,
            PendingAction::Comment { target, body } => self.do_comment(&target, &body).await,
            PendingAction::RequestChanges { pr, body } => {
                self.do_request_changes(&pr, &body).await
            }
            PendingAction::Rename { target, title } => self.do_rename(&target, &title).await,
        }
    }

    async fn do_merge(&mut self, pr: &PullRequest, method: MergeMethodChoice) -> Result<()> {
        let (owner, name, number) = parse_repo(&pr.repo_full_name, pr.number as u64);
        self.gh.merge_pr(&owner, &name, number, method.to_method()).await?;
        // Reflect the merge immediately instead of waiting for the next sync.
        let mut merged = pr.clone();
        merged.state = "merged".into();
        self.cache.upsert_prs(pr.repo_id, &[merged], false, false).await?;
        let pr_id = pr.id;
        for tab in self.tabs.iter_mut() {
            for p in tab.prs.iter_mut().chain(tab.all_prs.iter_mut()) {
                if p.id == pr_id {
                    p.state = "merged".into();
                }
            }
        }
        self.flash(&format!("merged #{} ({})", pr.number, method.label()));
        self.tab_mut().detail = None;
        self.snap_pr_to_visible();
        self.request_view_data().await?;
        Ok(())
    }

    async fn do_approve(&mut self, pr: &PullRequest) -> Result<()> {
        let (owner, name, number) = parse_repo(&pr.repo_full_name, pr.number as u64);
        self.gh
            .submit_review(&owner, &name, number, ReviewEvent::Approve, "")
            .await?;
        self.flash(&format!("approved #{}", pr.number));
        Ok(())
    }

    async fn do_comment(&mut self, t: &Target, body: &str) -> Result<()> {
        if body.trim().is_empty() {
            return Ok(());
        }
        let (owner, name, number) = parse_repo(t.full_name(), t.number() as u64);
        self.gh.comment_issue(&owner, &name, number, body).await?;
        self.flash(&format!("commented on #{}", t.number()));
        if let Some(d) = self.tab().detail.as_ref() {
            let n = d
                .pr
                .as_ref()
                .map(|p| p.number)
                .or_else(|| d.issue.as_ref().map(|i| i.number));
            if n == Some(t.number()) {
                let _ = self
                    .sync_tx
                    .send(SyncRequest::FetchPrComments {
                        owner,
                        name,
                        number: t.number(),
                    })
                    .await;
            }
        }
        Ok(())
    }

    async fn do_request_changes(&mut self, pr: &PullRequest, body: &str) -> Result<()> {
        let (owner, name, number) = parse_repo(&pr.repo_full_name, pr.number as u64);
        self.gh
            .submit_review(&owner, &name, number, ReviewEvent::RequestChanges, body)
            .await?;
        self.flash(&format!("changes requested on #{}", pr.number));
        Ok(())
    }

    async fn do_rename(&mut self, t: &Target, title: &str) -> Result<()> {
        if title.trim().is_empty() {
            return Ok(());
        }
        let (owner, name, number) = parse_repo(t.full_name(), t.number() as u64);
        self.gh
            .update_title(t.kind_path(), &owner, &name, number, title)
            .await?;
        self.flash(&format!("renamed #{}", t.number()));
        self.request_view_data().await?;
        Ok(())
    }

    async fn do_reopen(&mut self, t: &Target) -> Result<()> {
        let (owner, name, number) = parse_repo(t.full_name(), t.number() as u64);
        match t {
            Target::Pr(pr) => {
                self.gh.reopen_pr(&owner, &name, number).await?;
                let pr_id = pr.id;
                for tab in self.tabs.iter_mut() {
                    for p in tab.prs.iter_mut() {
                        if p.id == pr_id {
                            p.state = "open".into();
                        }
                    }
                    for p in tab.all_prs.iter_mut() {
                        if p.id == pr_id {
                            p.state = "open".into();
                        }
                    }
                }
                if let Some(d) = self.tab_mut().detail.as_mut() {
                    if let Some(p) = d.pr.as_mut() {
                        if p.id == pr_id {
                            p.state = "open".into();
                        }
                    }
                }
                self.flash(&format!("reopened PR #{}", pr.number));
                self.request_view_data().await?;
            }
            Target::Issue(is) => {
                self.gh.reopen_issue(&owner, &name, number).await?;
                let issue_id = is.id;
                for tab in self.tabs.iter_mut() {
                    for i in tab.issues.iter_mut() {
                        if i.id == issue_id {
                            i.state = "open".into();
                        }
                    }
                }
                if let Some(d) = self.tab_mut().detail.as_mut() {
                    if let Some(i) = d.issue.as_mut() {
                        if i.id == issue_id {
                            i.state = "open".into();
                        }
                    }
                }
                self.flash(&format!("reopened issue #{}", is.number));
                self.request_view_data().await?;
            }
        }
        Ok(())
    }

    async fn do_close(&mut self, t: &Target) -> Result<()> {
        let (owner, name, number) = parse_repo(t.full_name(), t.number() as u64);
        match t {
            Target::Pr(pr) => {
                self.gh.close_pr(&owner, &name, number).await?;
                self.cache.delete_pr(pr.id).await?;
                let pr_id = pr.id;
                for tab in self.tabs.iter_mut() {
                    tab.prs.retain(|p| p.id != pr_id);
                    tab.all_prs.retain(|p| p.id != pr_id);
                    let list_len = if tab.is_all_view() { tab.all_prs.len() } else { tab.prs.len() };
                    if tab.pr_idx >= list_len {
                        tab.pr_idx = list_len.saturating_sub(1);
                    }
                }
                self.flash(&format!("closed PR #{}", pr.number));
                self.snap_pr_to_visible();
            }
            Target::Issue(is) => {
                self.gh.close_issue(&owner, &name, number).await?;
                self.cache.delete_issue(is.id).await?;
                let issue_id = is.id;
                for tab in self.tabs.iter_mut() {
                    tab.issues.retain(|i| i.id != issue_id);
                    if tab.issue_idx >= tab.issues.len() {
                        tab.issue_idx = tab.issues.len().saturating_sub(1);
                    }
                }
                self.flash(&format!("closed issue #{}", is.number));
                self.snap_issue_to_visible();
            }
        }
        self.tab_mut().detail = None;
        Ok(())
    }

    fn start_comment(&mut self, t: Target) {
        // PLAN: `c` opens $EDITOR with a temp file (like `git commit`). On
        // editor exit, the file's contents become the comment body. If
        // writing the temp file fails, fall back to the inline tui-input
        // overlay so the action is still possible.
        let stamp = chrono::Utc::now().timestamp_millis();
        let path = std::env::temp_dir().join(format!(
            "ghtui-comment-{}-{}.md",
            std::process::id(),
            stamp
        ));
        let header = format!(
            "\n\n# commenting on #{} {} — lines starting with '#' are ignored\n",
            t.number(),
            t.title()
        );
        if std::fs::write(&path, header.as_bytes()).is_err() {
            self.input_buffer.clear();
            self.overlay = Overlay::Input(InputKind::Comment(t));
            return;
        }
        self.pending_suspend = Some(SuspendCommand {
            program: self.config.editor.clone(),
            args: vec![path.to_string_lossy().into_owned()],
            follow_up: Some(SuspendFollowUp::Comment { target: t, file: path }),
        });
    }

    pub async fn complete_suspend(&mut self, cmd: &SuspendCommand) -> Result<()> {
        let Some(follow_up) = cmd.follow_up.clone() else { return Ok(()) };
        match follow_up {
            SuspendFollowUp::Comment { target, file } => {
                let raw = std::fs::read_to_string(&file).unwrap_or_default();
                let _ = std::fs::remove_file(&file);
                let body = strip_comment_lines(&raw);
                if body.trim().is_empty() {
                    self.flash("comment cancelled (empty body)");
                    return Ok(());
                }
                self.flash(&format!("commenting on #{}…", target.number()));
                self.pending_action =
                    Some(PendingAction::Comment { target, body });
            }
        }
        Ok(())
    }

    fn start_request_changes(&mut self, pr: PullRequest) {
        self.input_buffer.clear();
        self.overlay = Overlay::Input(InputKind::RequestChanges(pr));
    }

    fn start_rename(&mut self, t: Target) {
        self.input_buffer = t.title().to_string();
        self.overlay = Overlay::Input(InputKind::Rename(t));
    }

    async fn show_diff_for(&mut self, pr: &PullRequest) {
        let (owner, name, _number) = parse_repo(&pr.repo_full_name, pr.number as u64);
        let title = format!("#{} {}", pr.number, pr.title);

        // Preserve view preferences (mode, word_diff) when reopening the same PR.
        let preserved = self
            .diff_view
            .as_ref()
            .filter(|v| v.repo_full_name == pr.repo_full_name && v.number == pr.number)
            .map(|v| (v.mode, v.word_diff));

        let mut view = DiffView::new(pr.repo_full_name.clone(), pr.number, title);
        if let Some((mode, word)) = preserved {
            view.mode = mode;
            view.word_diff = word;
        }
        self.diff_view = Some(view);
        self.needs_full_redraw = true;

        let _ = self
            .sync_tx
            .send(crate::sync::SyncRequest::FetchPrDiff {
                owner,
                name,
                number: pr.number,
            })
            .await;
    }

    async fn start_new_pr(&mut self) -> Result<()> {
        let Some(repo) = self.tab().current_repo().cloned() else { return Ok(()) };
        self.new_pr = Some(NewPrState::new(repo));
        self.overlay = Overlay::NewPr;
        Ok(())
    }

    async fn start_new_issue(&mut self) -> Result<()> {
        let Some(repo) = self.tab().current_repo().cloned() else { return Ok(()) };
        self.new_issue = Some(NewIssueState::new(repo));
        self.overlay = Overlay::NewIssue;
        Ok(())
    }

    pub fn flash(&mut self, msg: &str) {
        self.status_message = Some((msg.to_string(), Instant::now()));
    }

    async fn snap_to_first_match(&mut self) -> Result<()> {
        match self.tab().pane {
            Pane::Repos => {
                let f = self.filtered_repo_indices();
                if let Some(&i) = f.first() {
                    self.save_repo_selections();
                    self.tab_mut().repo_idx = i + 1;
                    self.refresh_current_view().await?;
                    self.restore_repo_selections();
                    self.snap_pr_to_visible();
                    self.snap_issue_to_visible();
                    self.defer_prefetch();
                }
            }
            Pane::Middle => match self.tab().view {
                RepoView::Prs => {
                    let f = self.filtered_pr_indices();
                    if let Some(&i) = f.first() {
                        self.tab_mut().pr_idx = i;
                    }
                }
                RepoView::Issues => {
                    let f = self.filtered_issue_indices();
                    if let Some(&i) = f.first() {
                        self.tab_mut().issue_idx = i;
                    }
                }
                RepoView::Releases | RepoView::Readme => {}
            },
        }
        Ok(())
    }
}

fn parse_repo(full: &str, number: u64) -> (String, String, u64) {
    let mut it = full.splitn(2, '/');
    let owner = it.next().unwrap_or("").to_string();
    let name = it.next().unwrap_or("").to_string();
    (owner, name, number)
}

/// Drop lines beginning with `#` (after optional whitespace) so the editor
/// header isn't submitted as part of the comment. Mirrors `git commit`.
fn strip_comment_lines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

pub fn is_open(state: &str) -> bool {
    state.eq_ignore_ascii_case("open")
}

pub fn is_closed_not_merged(state: &str) -> bool {
    state.eq_ignore_ascii_case("closed")
}

pub fn is_merged(state: &str) -> bool {
    state.eq_ignore_ascii_case("merged")
}

pub fn target_state(t: &Target) -> &str {
    match t {
        Target::Pr(p) => &p.state,
        Target::Issue(i) => &i.state,
    }
}

fn fuzzy_filter<I, T, F>(iter: I, query: &str, key: F) -> Vec<(usize, i64)>
where
    I: Iterator<Item = (usize, T)>,
    F: Fn(&(usize, T)) -> String,
{
    let m = SkimMatcherV2::default().smart_case();
    let mut scored: Vec<(usize, i64)> = iter
        .filter_map(|item| {
            let s = key(&item);
            m.fuzzy_match(&s, query).map(|score| (item.0, score))
        })
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1));
    scored
}

pub fn wrap_idx(value: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let m = len as isize;
    let r = ((value % m) + m) % m;
    r as usize
}

pub fn step_pos(cur: usize, len: usize, delta: isize, page: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let last = len - 1;
    if !page {
        let new = cur as isize + delta;
        return wrap_idx(new, len);
    }
    if delta > 0 {
        if cur == last {
            0
        } else {
            (cur + PAGE_JUMP).min(last)
        }
    } else {
        if cur == 0 {
            last
        } else {
            cur.saturating_sub(PAGE_JUMP)
        }
    }
}
