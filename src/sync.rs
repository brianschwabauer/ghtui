use std::collections::HashSet;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::interval;

use crate::cache::Cache;
use crate::error::Result;
use crate::github::Github;
use crate::models::{Comment, SyncStatus};

#[derive(Debug, Clone)]
pub enum SyncRequest {
    RefreshRepos,
    RefreshPrs { repo_id: i64, owner: String, name: String, include_closed: bool },
    RefreshIssues { repo_id: i64, owner: String, name: String, include_closed: bool },
    RefreshReadme { repo_id: i64, owner: String, name: String },
    FetchPrComments { owner: String, name: String, number: i64 },
    RefreshAllPrs { include_closed: bool },
    Tick,
}

#[derive(Debug, Clone)]
pub enum SyncEvent {
    Status(SyncStatus),
    ReposUpdated,
    PrsUpdated(i64),
    IssuesUpdated(i64),
    ReadmeUpdated(i64),
    PrCommentsLoaded { number: i64, comments: Vec<Comment> },
    AllPrsUpdated,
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
            SyncRequest::RefreshPrs { repo_id, owner, name, include_closed } => {
                self.refresh_prs(*repo_id, owner, name, *include_closed).await
            }
            SyncRequest::RefreshIssues { repo_id, owner, name, include_closed } => {
                self.refresh_issues(*repo_id, owner, name, *include_closed).await
            }
            SyncRequest::RefreshReadme { repo_id, owner, name } => {
                self.refresh_readme(*repo_id, owner, name).await
            }
            SyncRequest::FetchPrComments { owner, name, number } => {
                self.fetch_pr_comments(owner, name, *number).await
            }
            SyncRequest::RefreshAllPrs { include_closed } => {
                self.refresh_all_prs(*include_closed).await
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

    async fn refresh_prs(
        &self,
        repo_id: i64,
        owner: &str,
        name: &str,
        include_closed: bool,
    ) -> Result<()> {
        let prs = self.gh.list_prs(owner, name, include_closed).await?;
        self.cache.upsert_prs(repo_id, &prs, include_closed, true).await?;
        self.cache.record_sync(&format!("prs:{}", repo_id), "ok").await?;
        let _ = self.events.send(SyncEvent::PrsUpdated(repo_id)).await;
        Ok(())
    }

    async fn refresh_issues(
        &self,
        repo_id: i64,
        owner: &str,
        name: &str,
        include_closed: bool,
    ) -> Result<()> {
        let mut issues = self.gh.list_issues(owner, name, include_closed).await?;
        for i in issues.iter_mut() {
            i.repo_id = repo_id;
        }
        self.cache.upsert_issues(repo_id, &issues, include_closed).await?;
        self.cache.record_sync(&format!("issues:{}", repo_id), "ok").await?;
        let _ = self.events.send(SyncEvent::IssuesUpdated(repo_id)).await;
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

    async fn refresh_all_prs(&self, include_closed: bool) -> Result<()> {
        let prs = self.gh.list_all_prs_for_viewer(include_closed).await?;
        let mut by_repo: std::collections::HashMap<i64, Vec<crate::models::PullRequest>> =
            std::collections::HashMap::new();
        for p in prs {
            by_repo.entry(p.repo_id).or_default().push(p);
        }
        for (repo_id, list) in by_repo {
            if repo_id != 0 {
                let _ = self.cache.upsert_prs(repo_id, &list, include_closed, false).await;
            }
        }
        self.cache.record_sync("all_prs", "ok").await?;
        let _ = self.events.send(SyncEvent::AllPrsUpdated).await;
        Ok(())
    }
}

fn req_key(r: &SyncRequest) -> String {
    match r {
        SyncRequest::RefreshRepos | SyncRequest::Tick => "repos".into(),
        SyncRequest::RefreshPrs { repo_id, .. } => format!("prs:{}", repo_id),
        SyncRequest::RefreshIssues { repo_id, .. } => format!("issues:{}", repo_id),
        SyncRequest::RefreshReadme { repo_id, .. } => format!("readme:{}", repo_id),
        SyncRequest::FetchPrComments { number, .. } => format!("comments:{}", number),
        SyncRequest::RefreshAllPrs { .. } => "all_prs".into(),
    }
}
