use std::collections::HashSet;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::interval;

use crate::cache::Cache;
use crate::error::Result;
use crate::github::Github;
use crate::models::{Comment, SyncStatus};

pub const PAGE_SIZE: i32 = 50;
pub const ALL_PAGE_SIZE: i32 = 100;
pub const ALL_MAX_PAGES: usize = 20;

#[derive(Debug, Clone)]
pub enum SyncRequest {
    RefreshRepos,
    RefreshPrs { repo_id: i64, query: String },
    RefreshIssues { repo_id: i64, query: String },
    RefreshReadme { repo_id: i64, owner: String, name: String },
    FetchPrComments { owner: String, name: String, number: i64 },
    FetchPrDiff { owner: String, name: String, number: i64 },
    RefreshAllPrs { query: String },
    LoadMorePrs { repo_id: i64, query: String, cursor: String },
    LoadMoreIssues { repo_id: i64, query: String, cursor: String },
    LoadMoreAllPrs { query: String, cursor: String },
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
            SyncRequest::RefreshPrs { repo_id, query } => {
                self.fetch_prs(*repo_id, query, None).await
            }
            SyncRequest::RefreshIssues { repo_id, query } => {
                self.fetch_issues(*repo_id, query, None).await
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
            SyncRequest::RefreshAllPrs { query } => self.fetch_all_prs(query, None).await,
            SyncRequest::LoadMorePrs { repo_id, query, cursor } => {
                self.fetch_prs(*repo_id, query, Some(cursor.clone())).await
            }
            SyncRequest::LoadMoreIssues { repo_id, query, cursor } => {
                self.fetch_issues(*repo_id, query, Some(cursor.clone())).await
            }
            SyncRequest::LoadMoreAllPrs { query, cursor } => {
                self.fetch_all_prs(query, Some(cursor.clone())).await
            }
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
        query: &str,
        cursor: Option<String>,
    ) -> Result<()> {
        let append = cursor.is_some();
        let page = self.gh.search_prs(query, cursor.as_deref(), PAGE_SIZE).await?;
        self.cache.upsert_prs(repo_id, &page.items, false, false).await?;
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
        query: &str,
        cursor: Option<String>,
    ) -> Result<()> {
        let append = cursor.is_some();
        let mut page = self.gh.search_issues(query, cursor.as_deref(), PAGE_SIZE).await?;
        for i in page.items.iter_mut() {
            i.repo_id = repo_id;
        }
        self.cache.upsert_issues(repo_id, &page.items, false, false).await?;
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
        let content = self.gh.get_readme(owner, name).await?;
        self.cache.upsert_readme(repo_id, &content).await?;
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

    async fn fetch_all_prs(&self, query: &str, cursor: Option<String>) -> Result<()> {
        let initial_user_request = cursor.is_none();
        let mut current_cursor = cursor;
        for iteration in 0..ALL_MAX_PAGES {
            let page = self
                .gh
                .search_prs(query, current_cursor.as_deref(), ALL_PAGE_SIZE)
                .await?;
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
        SyncRequest::RefreshPrs { repo_id, query } => format!("prs:{}:{}", repo_id, query),
        SyncRequest::RefreshIssues { repo_id, query } => format!("issues:{}:{}", repo_id, query),
        SyncRequest::RefreshReadme { repo_id, .. } => format!("readme:{}", repo_id),
        SyncRequest::FetchPrComments { number, .. } => format!("comments:{}", number),
        SyncRequest::FetchPrDiff { owner, name, number } => format!("diff:{}/{}#{}", owner, name, number),
        SyncRequest::RefreshAllPrs { query } => format!("all_prs:{}", query),
        SyncRequest::LoadMorePrs { repo_id, cursor, query } => {
            format!("prs:more:{}:{}:{}", repo_id, cursor, query)
        }
        SyncRequest::LoadMoreIssues { repo_id, cursor, query } => {
            format!("issues:more:{}:{}:{}", repo_id, cursor, query)
        }
        SyncRequest::LoadMoreAllPrs { cursor, query } => {
            format!("all_prs:more:{}:{}", cursor, query)
        }
    }
}
