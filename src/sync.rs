use std::collections::HashSet;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::interval;

use crate::cache::Cache;
use crate::error::Result;
use crate::github::Github;
use crate::models::{Comment, ReleaseEntry, ReleaseKind, ReleaseSource, SyncStatus};

pub const PAGE_SIZE: i32 = 50;
pub const ALL_PAGE_SIZE: i32 = 100;
pub const ALL_MAX_PAGES: usize = 20;

/// How to fetch a repo's PR/issue list.
///
/// `Repo` hits the repository GraphQL listing directly: it is
/// read-after-write consistent (a just-created PR appears immediately) and
/// covers the full set of items in the requested states, so the cache can be
/// reconciled against it. `Search` goes through GitHub's search index, which
/// lags writes by up to a minute and only returns matching items, so its
/// results are merged into the cache without deleting anything.
#[derive(Debug, Clone)]
pub enum ListSource {
    Repo { owner: String, name: String, include_closed: bool },
    Search { query: String },
}

impl ListSource {
    fn key(&self) -> String {
        match self {
            ListSource::Repo { owner, name, include_closed } => {
                format!("repo:{}/{}:{}", owner, name, include_closed)
            }
            ListSource::Search { query } => format!("search:{}", query),
        }
    }
}

/// Same split for the cross-repo "All PRs" view: `Viewer` lists the viewer's
/// own PRs via GraphQL (consistent), `Search` uses the lagging search index.
#[derive(Debug, Clone)]
pub enum AllSource {
    Viewer { include_closed: bool },
    Search { query: String },
}

impl AllSource {
    fn key(&self) -> String {
        match self {
            AllSource::Viewer { include_closed } => format!("viewer:{}", include_closed),
            AllSource::Search { query } => format!("search:{}", query),
        }
    }
}

#[derive(Debug, Clone)]
pub enum SyncRequest {
    RefreshRepos,
    RefreshPrs { repo_id: i64, source: ListSource },
    RefreshIssues { repo_id: i64, source: ListSource },
    RefreshReadme { repo_id: i64, owner: String, name: String },
    FetchPrComments { owner: String, name: String, number: i64 },
    FetchPrDiff { owner: String, name: String, number: i64 },
    RefreshAllPrs { source: AllSource },
    LoadMorePrs { repo_id: i64, source: ListSource, cursor: String },
    LoadMoreIssues { repo_id: i64, source: ListSource, cursor: String },
    LoadMoreAllPrs { source: AllSource, cursor: String },
    RefreshReleases { repo_id: i64, owner: String, name: String, allow_commits: bool },
    RefreshFeed,
    Tick,
}

#[derive(Debug, Clone)]
pub enum SyncEvent {
    Status(SyncStatus),
    ReposUpdated,
    PrsUpdated {
        repo_id: i64,
        prs: Vec<crate::models::PullRequest>,
        end_cursor: Option<String>,
        has_more: bool,
        total: i64,
        append: bool,
    },
    IssuesUpdated {
        repo_id: i64,
        issues: Vec<crate::models::Issue>,
        end_cursor: Option<String>,
        has_more: bool,
        total: i64,
        append: bool,
    },
    ReadmeUpdated(i64),
    PrCommentsLoaded { number: i64, comments: Vec<Comment> },
    PrDiffLoaded { repo_full_name: String, number: i64, diff: String },
    PrDiffError { repo_full_name: String, number: i64, error: String },
    AllPrsUpdated {
        prs: Vec<crate::models::PullRequest>,
        end_cursor: Option<String>,
        has_more: bool,
        total: i64,
        append: bool,
    },
    ReleasesUpdated { repo_id: i64 },
    FeedUpdated,
    Error(String),
}

pub struct Syncer {
    cache: Cache,
    gh: Github,
    rx: mpsc::Receiver<SyncRequest>,
    events: mpsc::Sender<SyncEvent>,
    interval_secs: u64,
}

impl Syncer {
    pub fn spawn(
        cache: Cache,
        gh: Github,
        interval_secs: u64,
    ) -> (mpsc::Sender<SyncRequest>, mpsc::Receiver<SyncEvent>) {
        let (req_tx, req_rx) = mpsc::channel(64);
        let (evt_tx, evt_rx) = mpsc::channel(64);
        let s = Syncer { cache, gh, rx: req_rx, events: evt_tx, interval_secs };
        tokio::spawn(async move { s.run().await });
        (req_tx, evt_rx)
    }

    async fn run(mut self) {
        let _ = self.events.send(SyncEvent::Status(SyncStatus::Syncing)).await;
        // Best-effort initial rate-limit fetch; the /rate_limit endpoint
        // itself does not consume quota, so this is free.
        let _ = self.gh.refresh_rate_limit().await;
        if let Err(e) = self.refresh_repos().await {
            let _ = self.events.send(SyncEvent::Error(e.to_string())).await;
        }
        let _ = self.events.send(SyncEvent::Status(SyncStatus::Idle)).await;

        let mut tick = interval(Duration::from_secs(self.interval_secs));
        tick.tick().await;
        let mut in_flight: HashSet<String> = HashSet::new();

        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let _ = self.gh.refresh_rate_limit().await;
                    self.handle(SyncRequest::Tick, &mut in_flight).await;
                }
                Some(req) = self.rx.recv() => {
                    self.handle(req, &mut in_flight).await;
                }
                else => break,
            }
        }
    }

    async fn handle(&mut self, req: SyncRequest, in_flight: &mut HashSet<String>) {
        let key = req_key(&req);
        if !in_flight.insert(key.clone()) {
            return;
        }
        let _ = self.events.send(SyncEvent::Status(SyncStatus::Syncing)).await;
        let res = match &req {
            SyncRequest::RefreshRepos | SyncRequest::Tick => self.refresh_repos().await,
            SyncRequest::RefreshPrs { repo_id, source } => {
                self.fetch_prs(*repo_id, source, None).await
            }
            SyncRequest::RefreshIssues { repo_id, source } => {
                self.fetch_issues(*repo_id, source, None).await
            }
            SyncRequest::RefreshReadme { repo_id, owner, name } => {
                self.refresh_readme(*repo_id, owner, name).await
            }
            SyncRequest::FetchPrComments { owner, name, number } => {
                self.fetch_pr_comments(owner, name, *number).await
            }
            SyncRequest::FetchPrDiff { owner, name, number } => {
                self.fetch_pr_diff(owner, name, *number).await
            }
            SyncRequest::RefreshAllPrs { source } => self.fetch_all_prs(source, None).await,
            SyncRequest::LoadMorePrs { repo_id, source, cursor } => {
                self.fetch_prs(*repo_id, source, Some(cursor.clone())).await
            }
            SyncRequest::LoadMoreIssues { repo_id, source, cursor } => {
                self.fetch_issues(*repo_id, source, Some(cursor.clone())).await
            }
            SyncRequest::LoadMoreAllPrs { source, cursor } => {
                self.fetch_all_prs(source, Some(cursor.clone())).await
            }
            SyncRequest::RefreshReleases { repo_id, owner, name, allow_commits } => {
                self.refresh_releases(*repo_id, owner, name, *allow_commits).await
            }
            SyncRequest::RefreshFeed => self.refresh_feed().await,
        };
        in_flight.remove(&key);
        match res {
            Ok(()) => {
                let _ = self.events.send(SyncEvent::Status(SyncStatus::Idle)).await;
            }
            Err(e) => {
                let _ = self.events.send(SyncEvent::Error(e.to_string())).await;
                let _ = self.events.send(SyncEvent::Status(SyncStatus::Error)).await;
            }
        }
    }

    async fn refresh_repos(&self) -> Result<()> {
        let mut all = self.gh.list_my_repos().await?;
        let starred = self.gh.list_starred().await?;
        for s in starred {
            if !all.iter().any(|r| r.id == s.id) {
                all.push(s);
            }
        }
        self.cache.upsert_repos(&all).await?;
        self.cache.record_sync("repos", "ok").await?;
        let _ = self.events.send(SyncEvent::ReposUpdated).await;
        Ok(())
    }

    async fn fetch_prs(
        &self,
        repo_id: i64,
        source: &ListSource,
        cursor: Option<String>,
    ) -> Result<()> {
        let append = cursor.is_some();
        let (mut page, include_closed, authoritative) = match source {
            ListSource::Repo { owner, name, include_closed } => {
                let page = self
                    .gh
                    .list_prs_page(owner, name, *include_closed, cursor.as_deref(), PAGE_SIZE)
                    .await?;
                (page, *include_closed, true)
            }
            ListSource::Search { query } => {
                let page = self.gh.search_prs(query, cursor.as_deref(), PAGE_SIZE).await?;
                (page, false, false)
            }
        };
        for p in page.items.iter_mut() {
            p.repo_id = repo_id;
        }
        // A single-page authoritative listing covers every PR in the
        // requested states, so drop cached rows GitHub no longer reports
        // (e.g. PRs closed outside this app that a state-filtered fetch
        // would otherwise never see again).
        let reconcile = authoritative && !append && !page.has_next;
        self.cache.upsert_prs(repo_id, &page.items, include_closed, reconcile).await?;
        self.cache.record_sync(&format!("prs:{}", repo_id), "ok").await?;
        let _ = self
            .events
            .send(SyncEvent::PrsUpdated {
                repo_id,
                prs: page.items,
                end_cursor: page.end_cursor,
                has_more: page.has_next,
                total: page.total_count,
                append,
            })
            .await;
        Ok(())
    }

    async fn fetch_issues(
        &self,
        repo_id: i64,
        source: &ListSource,
        cursor: Option<String>,
    ) -> Result<()> {
        let append = cursor.is_some();
        let (mut page, include_closed, authoritative) = match source {
            ListSource::Repo { owner, name, include_closed } => {
                let page = self
                    .gh
                    .list_issues_page(owner, name, *include_closed, cursor.as_deref(), PAGE_SIZE)
                    .await?;
                (page, *include_closed, true)
            }
            ListSource::Search { query } => {
                let page = self.gh.search_issues(query, cursor.as_deref(), PAGE_SIZE).await?;
                (page, false, false)
            }
        };
        for i in page.items.iter_mut() {
            i.repo_id = repo_id;
        }
        let reconcile = authoritative && !append && !page.has_next;
        self.cache.upsert_issues(repo_id, &page.items, include_closed, reconcile).await?;
        self.cache.record_sync(&format!("issues:{}", repo_id), "ok").await?;
        let _ = self
            .events
            .send(SyncEvent::IssuesUpdated {
                repo_id,
                issues: page.items,
                end_cursor: page.end_cursor,
                has_more: page.has_next,
                total: page.total_count,
                append,
            })
            .await;
        Ok(())
    }

    async fn refresh_readme(&self, repo_id: i64, owner: &str, name: &str) -> Result<()> {
        let etag = self.cache.get_readme_etag(repo_id).await.ok().flatten();
        match self.gh.get_readme(owner, name, etag.as_deref()).await? {
            crate::github::ReadmeFetch::NotModified => {
                let _ = self.cache.touch_readme(repo_id).await;
            }
            crate::github::ReadmeFetch::Modified { content, etag } => {
                self.cache
                    .upsert_readme(repo_id, &content, etag.as_deref())
                    .await?;
            }
        }
        let _ = self.events.send(SyncEvent::ReadmeUpdated(repo_id)).await;
        Ok(())
    }

    async fn fetch_pr_comments(&self, owner: &str, name: &str, number: i64) -> Result<()> {
        let comments = self.gh.list_issue_comments(owner, name, number as u64).await?;
        let _ = self
            .events
            .send(SyncEvent::PrCommentsLoaded { number, comments })
            .await;
        Ok(())
    }

    async fn fetch_pr_diff(&self, owner: &str, name: &str, number: i64) -> Result<()> {
        let repo_full_name = format!("{}/{}", owner, name);
        match self.gh.pr_diff(owner, name, number as u64).await {
            Ok(diff) => {
                let _ = self
                    .events
                    .send(SyncEvent::PrDiffLoaded { repo_full_name, number, diff })
                    .await;
            }
            Err(e) => {
                let _ = self
                    .events
                    .send(SyncEvent::PrDiffError {
                        repo_full_name,
                        number,
                        error: e.to_string(),
                    })
                    .await;
            }
        }
        Ok(())
    }

    async fn refresh_releases(
        &self,
        repo_id: i64,
        owner: &str,
        name: &str,
        allow_commits: bool,
    ) -> Result<()> {
        // Resolve or detect the source.
        let mut source = self.lookup_release_source(repo_id).await;
        let mut path = self.lookup_release_source_path(repo_id).await;
        if matches!(source, ReleaseSource::Unknown) {
            if let Ok((s, p)) = self.gh.detect_release_source(owner, name).await {
                source = s;
                path = p;
                let _ = self.cache.set_release_source(repo_id, source, path.as_deref()).await;
            }
        }

        let entries: Vec<ReleaseEntry> = match source {
            ReleaseSource::Releases => {
                let mut entries = self.gh.list_releases(owner, name, 50).await?;
                for e in entries.iter_mut() {
                    e.repo_id = repo_id;
                }
                entries
            }
            ReleaseSource::Tags => {
                let mut entries = self.gh.list_tags(owner, name, 50).await?;
                for e in entries.iter_mut() {
                    e.repo_id = repo_id;
                }
                entries
            }
            ReleaseSource::Changelog => {
                let p = path.clone().unwrap_or_default();
                if p.is_empty() {
                    Vec::new()
                } else {
                    let md = self.gh.get_file_content(owner, name, &p).await?;
                    let url = format!(
                        "https://github.com/{}/{}/blob/HEAD/{}",
                        owner, name, p
                    );
                    let full = format!("{}/{}", owner, name);
                    crate::changelog::parse(repo_id, &full, &url, &md)
                }
            }
            ReleaseSource::Commits if allow_commits => {
                let mut entries = self.gh.list_recent_commits(owner, name, 30).await?;
                for e in entries.iter_mut() {
                    e.repo_id = repo_id;
                }
                entries
            }
            ReleaseSource::None if allow_commits => {
                // Last-ditch: show recent commits per the user's "per-repo
                // fallback" preference.
                let mut entries = self.gh.list_recent_commits(owner, name, 30).await?;
                for e in entries.iter_mut() {
                    e.repo_id = repo_id;
                }
                if !entries.is_empty() {
                    let _ = self
                        .cache
                        .set_release_source(repo_id, ReleaseSource::Commits, None)
                        .await;
                }
                entries
            }
            _ => Vec::new(),
        };

        let kind = entries.first().map(|e| e.kind);
        self.cache.upsert_releases(repo_id, &entries, kind).await?;
        self.cache
            .record_sync(&format!("releases:{}", repo_id), "ok")
            .await?;
        let _ = self
            .events
            .send(SyncEvent::ReleasesUpdated { repo_id })
            .await;
        Ok(())
    }

    async fn lookup_release_source(&self, repo_id: i64) -> ReleaseSource {
        let repos = self.cache.list_repos().await.unwrap_or_default();
        repos
            .into_iter()
            .find(|r| r.id == repo_id)
            .map(|r| r.release_source)
            .unwrap_or(ReleaseSource::Unknown)
    }

    async fn lookup_release_source_path(&self, repo_id: i64) -> Option<String> {
        let repos = self.cache.list_repos().await.unwrap_or_default();
        repos
            .into_iter()
            .find(|r| r.id == repo_id)
            .and_then(|r| r.release_source_path)
    }

    async fn refresh_feed(&self) -> Result<()> {
        let repos = self.cache.list_repos().await?;
        // Owned + org + starred — every repo we know about.
        let with_node: Vec<(i64, String)> = repos
            .iter()
            .filter_map(|r| r.node_id.clone().map(|n| (r.id, n)))
            .collect();
        if with_node.is_empty() {
            return Ok(());
        }
        let by_repo = self.gh.fetch_feed_releases(&with_node, 5).await?;
        for (repo_id, mut entries) in by_repo {
            for e in entries.iter_mut() {
                e.repo_id = repo_id;
            }
            // Always reconcile the GhRelease slice for feed sync — keeps our
            // copy aligned with the upstream "latest few".
            self.cache
                .upsert_releases(repo_id, &entries, Some(ReleaseKind::GhRelease))
                .await?;
            if !entries.is_empty() {
                let _ = self
                    .cache
                    .set_release_source(repo_id, ReleaseSource::Releases, None)
                    .await;
            }
        }
        self.cache.record_sync("feed", "ok").await?;
        let _ = self.events.send(SyncEvent::FeedUpdated).await;
        Ok(())
    }

    async fn fetch_all_prs(&self, source: &AllSource, cursor: Option<String>) -> Result<()> {
        let initial_user_request = cursor.is_none();
        let mut current_cursor = cursor;
        for iteration in 0..ALL_MAX_PAGES {
            let page = match source {
                AllSource::Viewer { include_closed } => {
                    self.gh
                        .list_all_prs_page(*include_closed, current_cursor.as_deref(), ALL_PAGE_SIZE)
                        .await?
                }
                AllSource::Search { query } => {
                    self.gh
                        .search_prs(query, current_cursor.as_deref(), ALL_PAGE_SIZE)
                        .await?
                }
            };
            let mut by_repo: std::collections::HashMap<i64, Vec<crate::models::PullRequest>> =
                std::collections::HashMap::new();
            for p in &page.items {
                by_repo.entry(p.repo_id).or_default().push(p.clone());
            }
            for (repo_id, list) in by_repo {
                if repo_id != 0 {
                    let _ = self.cache.upsert_prs(repo_id, &list, false, false).await;
                }
            }
            let append = !(initial_user_request && iteration == 0);
            let _ = self
                .events
                .send(SyncEvent::AllPrsUpdated {
                    prs: page.items,
                    end_cursor: page.end_cursor.clone(),
                    has_more: page.has_next,
                    total: page.total_count,
                    append,
                })
                .await;
            if !page.has_next {
                break;
            }
            current_cursor = page.end_cursor;
            if current_cursor.is_none() {
                break;
            }
        }
        self.cache.record_sync("all_prs", "ok").await?;
        Ok(())
    }
}

fn req_key(r: &SyncRequest) -> String {
    match r {
        SyncRequest::RefreshRepos | SyncRequest::Tick => "repos".into(),
        SyncRequest::RefreshPrs { repo_id, source } => format!("prs:{}:{}", repo_id, source.key()),
        SyncRequest::RefreshIssues { repo_id, source } => {
            format!("issues:{}:{}", repo_id, source.key())
        }
        SyncRequest::RefreshReadme { repo_id, .. } => format!("readme:{}", repo_id),
        SyncRequest::FetchPrComments { number, .. } => format!("comments:{}", number),
        SyncRequest::FetchPrDiff { owner, name, number } => format!("diff:{}/{}#{}", owner, name, number),
        SyncRequest::RefreshAllPrs { source } => format!("all_prs:{}", source.key()),
        SyncRequest::LoadMorePrs { repo_id, cursor, source } => {
            format!("prs:more:{}:{}:{}", repo_id, cursor, source.key())
        }
        SyncRequest::LoadMoreIssues { repo_id, cursor, source } => {
            format!("issues:more:{}:{}:{}", repo_id, cursor, source.key())
        }
        SyncRequest::LoadMoreAllPrs { cursor, source } => {
            format!("all_prs:more:{}:{}", cursor, source.key())
        }
        SyncRequest::RefreshReleases { repo_id, allow_commits, .. } => {
            format!("releases:{}:{}", repo_id, allow_commits)
        }
        SyncRequest::RefreshFeed => "feed".into(),
    }
}
