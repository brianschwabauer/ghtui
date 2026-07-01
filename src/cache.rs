use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use tokio::sync::Mutex;

use crate::error::Result;
use crate::models::{
    CiState, Issue, PullRequest, Readme, ReleaseEntry, ReleaseKind, ReleaseSource, Repo,
    ReviewState, Section,
};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS repos (
    id INTEGER PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL,
    default_branch TEXT NOT NULL DEFAULT 'main',
    is_private INTEGER NOT NULL DEFAULT 0,
    starred INTEGER NOT NULL DEFAULT 0,
    pinned INTEGER NOT NULL DEFAULT 0,
    pinned_at TEXT,
    hidden INTEGER NOT NULL DEFAULT 0,
    section TEXT NOT NULL DEFAULT 'active',
    pushed_at TEXT,
    updated_at TEXT,
    last_activity_at TEXT,
    open_pr_count INTEGER NOT NULL DEFAULT 0,
    open_issue_count INTEGER NOT NULL DEFAULT 0,
    score REAL NOT NULL DEFAULT 0,
    etag TEXT,
    fetched_at TEXT,
    UNIQUE(owner, name)
);
CREATE INDEX IF NOT EXISTS repos_section_score ON repos (section, score DESC);

CREATE TABLE IF NOT EXISTS pull_requests (
    id INTEGER PRIMARY KEY,
    repo_id INTEGER NOT NULL,
    number INTEGER NOT NULL,
    title TEXT NOT NULL,
    author TEXT NOT NULL,
    state TEXT NOT NULL,
    draft INTEGER NOT NULL DEFAULT 0,
    mergeable TEXT,
    ci_state TEXT NOT NULL DEFAULT 'none',
    review_state TEXT NOT NULL DEFAULT 'none',
    head_ref TEXT NOT NULL DEFAULT '',
    base_ref TEXT NOT NULL DEFAULT '',
    additions INTEGER,
    deletions INTEGER,
    changed_files INTEGER,
    comments_count INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT,
    body TEXT,
    etag TEXT,
    fetched_at TEXT,
    UNIQUE(repo_id, number),
    FOREIGN KEY (repo_id) REFERENCES repos(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS pr_repo_state ON pull_requests (repo_id, state);
CREATE INDEX IF NOT EXISTS pr_repo_updated ON pull_requests (repo_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS issues (
    id INTEGER PRIMARY KEY,
    repo_id INTEGER NOT NULL,
    number INTEGER NOT NULL,
    title TEXT NOT NULL,
    author TEXT NOT NULL,
    state TEXT NOT NULL,
    labels TEXT NOT NULL DEFAULT '[]',
    comments_count INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT,
    body TEXT,
    etag TEXT,
    fetched_at TEXT,
    UNIQUE(repo_id, number),
    FOREIGN KEY (repo_id) REFERENCES repos(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS issue_repo_state ON issues (repo_id, state);

CREATE TABLE IF NOT EXISTS readmes (
    repo_id INTEGER PRIMARY KEY,
    content TEXT NOT NULL DEFAULT '',
    etag TEXT,
    fetched_at TEXT,
    FOREIGN KEY (repo_id) REFERENCES repos(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS sync_log (
    resource TEXT PRIMARY KEY,
    last_synced_at TEXT,
    last_status TEXT
);

CREATE TABLE IF NOT EXISTS kv (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS releases (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    repo_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    version TEXT,
    title TEXT,
    body TEXT NOT NULL DEFAULT '',
    published_at TEXT,
    url TEXT NOT NULL DEFAULT '',
    external_id TEXT NOT NULL DEFAULT '',
    is_prerelease INTEGER NOT NULL DEFAULT 0,
    fetched_at TEXT,
    UNIQUE(repo_id, kind, external_id),
    FOREIGN KEY (repo_id) REFERENCES repos(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS releases_repo_published ON releases (repo_id, published_at DESC);
CREATE INDEX IF NOT EXISTS releases_published ON releases (published_at DESC);
"#;

#[derive(Clone)]
pub struct Cache {
    inner: Arc<Mutex<Connection>>,
}

impl Cache {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.exists() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        run_migrations(&conn)?;
        // The cache stores PR/issue bodies and READMEs from private repos.
        // Restrict it to the current user. Best-effort on non-Unix.
        restrict_to_owner(path);
        Ok(Cache { inner: Arc::new(Mutex::new(conn)) })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        run_migrations(&conn)?;
        Ok(Cache { inner: Arc::new(Mutex::new(conn)) })
    }

    pub async fn list_repos(&self) -> Result<Vec<Repo>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Vec<Repo>> {
            let mut stmt = conn.prepare(
                "SELECT id, owner, name, default_branch, is_private, starred, pinned, hidden, section,
                        pushed_at, updated_at, last_activity_at, open_pr_count, open_issue_count, score,
                        node_id, release_source, release_source_path, releases_fetched_at
                 FROM repos
                 ORDER BY
                   pinned DESC,
                   pinned_at DESC,
                   CASE section WHEN 'active' THEN 0 WHEN 'org' THEN 1 WHEN 'starred' THEN 2 ELSE 3 END,
                   score DESC,
                   lower(owner||'/'||name) ASC",
            )?;
            let rows = stmt.query_map([], repo_from_row)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub async fn set_pinned(&self, repo_id: i64, pinned: bool) -> Result<()> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            if pinned {
                conn.execute(
                    "UPDATE repos SET pinned = 1, pinned_at = ?1 WHERE id = ?2",
                    params![Utc::now().to_rfc3339(), repo_id],
                )?;
            } else {
                conn.execute(
                    "UPDATE repos SET pinned = 0, pinned_at = NULL WHERE id = ?1",
                    params![repo_id],
                )?;
            }
            Ok(())
        })
    }

    pub async fn set_hidden(&self, repo_id: i64, hidden: bool) -> Result<()> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            conn.execute(
                "UPDATE repos SET hidden = ?1 WHERE id = ?2",
                params![hidden as i64, repo_id],
            )?;
            Ok(())
        })
    }

    pub async fn upsert_repos(&self, repos: &[Repo]) -> Result<()> {
        let mut conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            let tx = conn.transaction()?;
            for r in repos {
                tx.execute(
                    "INSERT INTO repos
                        (id, owner, name, default_branch, is_private, starred, section,
                         pushed_at, updated_at, last_activity_at,
                         open_pr_count, open_issue_count, score, fetched_at, node_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                     ON CONFLICT(id) DO UPDATE SET
                        owner=excluded.owner,
                        name=excluded.name,
                        default_branch=excluded.default_branch,
                        is_private=excluded.is_private,
                        starred=excluded.starred,
                        section=excluded.section,
                        pushed_at=excluded.pushed_at,
                        updated_at=excluded.updated_at,
                        last_activity_at=excluded.last_activity_at,
                        open_pr_count=excluded.open_pr_count,
                        open_issue_count=excluded.open_issue_count,
                        score=excluded.score,
                        fetched_at=excluded.fetched_at,
                        node_id=COALESCE(excluded.node_id, repos.node_id)",
                    params![
                        r.id,
                        r.owner,
                        r.name,
                        r.default_branch,
                        r.is_private as i64,
                        r.starred as i64,
                        section_str(r.section),
                        r.pushed_at.map(|d| d.to_rfc3339()),
                        r.updated_at.map(|d| d.to_rfc3339()),
                        r.last_activity_at.map(|d| d.to_rfc3339()),
                        r.open_pr_count,
                        r.open_issue_count,
                        r.score,
                        Utc::now().to_rfc3339(),
                        r.node_id,
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub async fn set_release_source(
        &self,
        repo_id: i64,
        source: ReleaseSource,
        path: Option<&str>,
    ) -> Result<()> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            conn.execute(
                "UPDATE repos SET release_source = ?1, release_source_path = ?2,
                                  releases_fetched_at = ?3
                 WHERE id = ?4",
                params![source.as_str(), path, Utc::now().to_rfc3339(), repo_id],
            )?;
            Ok(())
        })
    }

    pub async fn list_releases(&self, repo_id: i64) -> Result<Vec<ReleaseEntry>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Vec<ReleaseEntry>> {
            let full_name = repo_full_name(&conn, repo_id)?.unwrap_or_default();
            let mut stmt = conn.prepare(
                "SELECT repo_id, kind, version, title, body, published_at, url,
                        external_id, is_prerelease
                 FROM releases
                 WHERE repo_id = ?1
                 ORDER BY published_at DESC, id DESC",
            )?;
            let rows = stmt.query_map(params![repo_id], |r| release_from_row(r, &full_name))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub async fn list_feed(&self, limit: i64) -> Result<Vec<ReleaseEntry>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Vec<ReleaseEntry>> {
            let mut stmt = conn.prepare(
                "SELECT rl.repo_id, rl.kind, rl.version, rl.title, rl.body, rl.published_at,
                        rl.url, rl.external_id, rl.is_prerelease,
                        r.owner, r.name
                 FROM releases rl
                 JOIN repos r ON r.id = rl.repo_id
                 WHERE rl.kind != 'commit'
                 ORDER BY rl.published_at DESC, rl.id DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit], |row| {
                let owner: String = row.get(9)?;
                let name: String = row.get(10)?;
                let full = format!("{}/{}", owner, name);
                release_from_row(row, &full)
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub async fn count_feed_unread(&self, since: Option<DateTime<Utc>>) -> Result<i64> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<i64> {
            let count: i64 = if let Some(s) = since {
                conn.query_row(
                    "SELECT COUNT(*) FROM releases
                     WHERE kind != 'commit' AND published_at IS NOT NULL AND published_at > ?1",
                    params![s.to_rfc3339()],
                    |r| r.get(0),
                )?
            } else {
                conn.query_row(
                    "SELECT COUNT(*) FROM releases WHERE kind != 'commit'",
                    [],
                    |r| r.get(0),
                )?
            };
            Ok(count)
        })
    }

    pub async fn upsert_releases(
        &self,
        repo_id: i64,
        entries: &[ReleaseEntry],
        reconcile_kind: Option<ReleaseKind>,
    ) -> Result<()> {
        let mut conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            let tx = conn.transaction()?;
            if let Some(kind) = reconcile_kind {
                tx.execute(
                    "DELETE FROM releases WHERE repo_id = ?1 AND kind = ?2",
                    params![repo_id, kind.as_str()],
                )?;
            }
            for e in entries {
                tx.execute(
                    "INSERT INTO releases
                        (repo_id, kind, version, title, body, published_at, url,
                         external_id, is_prerelease, fetched_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(repo_id, kind, external_id) DO UPDATE SET
                        version=excluded.version,
                        title=excluded.title,
                        body=excluded.body,
                        published_at=excluded.published_at,
                        url=excluded.url,
                        is_prerelease=excluded.is_prerelease,
                        fetched_at=excluded.fetched_at",
                    params![
                        repo_id,
                        e.kind.as_str(),
                        e.version,
                        e.title,
                        e.body,
                        e.published_at.map(|d| d.to_rfc3339()),
                        e.url,
                        e.external_id,
                        e.is_prerelease as i64,
                        Utc::now().to_rfc3339(),
                    ],
                )?;
            }
            tx.execute(
                "UPDATE repos SET releases_fetched_at = ?1 WHERE id = ?2",
                params![Utc::now().to_rfc3339(), repo_id],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub async fn get_kv(&self, key: &str) -> Result<Option<String>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Option<String>> {
            let v = conn
                .query_row("SELECT value FROM kv WHERE key = ?1", params![key], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?;
            Ok(v)
        })
    }

    pub async fn set_kv(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            conn.execute(
                "INSERT INTO kv (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, value],
            )?;
            Ok(())
        })
    }

    pub async fn list_prs(&self, repo_id: i64) -> Result<Vec<PullRequest>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Vec<PullRequest>> {
            let full_name = repo_full_name(&conn, repo_id)?.unwrap_or_default();
            let mut stmt = conn.prepare(
                "SELECT id, repo_id, number, title, author, state, draft, mergeable,
                        ci_state, review_state, head_ref, base_ref,
                        additions, deletions, changed_files, comments_count, updated_at, body
                 FROM pull_requests
                 WHERE repo_id = ?1
                 ORDER BY (state='open') DESC, updated_at DESC",
            )?;
            let rows = stmt.query_map(params![repo_id], |r| pr_from_row(r, &full_name))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub async fn list_all_open_prs(&self) -> Result<Vec<PullRequest>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Vec<PullRequest>> {
            let mut stmt = conn.prepare(
                "SELECT p.id, p.repo_id, p.number, p.title, p.author, p.state, p.draft, p.mergeable,
                        p.ci_state, p.review_state, p.head_ref, p.base_ref,
                        p.additions, p.deletions, p.changed_files, p.comments_count, p.updated_at, p.body,
                        r.owner, r.name
                 FROM pull_requests p
                 JOIN repos r ON r.id = p.repo_id
                 WHERE r.section IN ('active', 'org')
                 ORDER BY (p.state='open') DESC, p.updated_at DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                let owner: String = row.get(18)?;
                let name: String = row.get(19)?;
                let full = format!("{}/{}", owner, name);
                pr_from_row(row, &full)
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub async fn delete_pr(&self, pr_id: i64) -> Result<()> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            conn.execute("DELETE FROM pull_requests WHERE id = ?1", params![pr_id])?;
            Ok(())
        })
    }

    pub async fn delete_issue(&self, issue_id: i64) -> Result<()> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            conn.execute("DELETE FROM issues WHERE id = ?1", params![issue_id])?;
            Ok(())
        })
    }

    pub async fn upsert_prs(
        &self,
        repo_id: i64,
        prs: &[PullRequest],
        include_closed: bool,
        reconcile: bool,
    ) -> Result<()> {
        let mut conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
        let tx = conn.transaction()?;
        if reconcile {
            let keep: std::collections::HashSet<i64> = prs.iter().map(|p| p.id).collect();
            let mut to_delete: Vec<i64> = Vec::new();
            {
                let sql = if include_closed {
                    "SELECT id FROM pull_requests WHERE repo_id = ?1"
                } else {
                    "SELECT id FROM pull_requests WHERE repo_id = ?1 AND state = 'open'"
                };
                let mut stmt = tx.prepare(sql)?;
                let rows = stmt.query_map(params![repo_id], |r| r.get::<_, i64>(0))?;
                for row in rows {
                    let id = row?;
                    if !keep.contains(&id) {
                        to_delete.push(id);
                    }
                }
            }
            for id in to_delete {
                tx.execute("DELETE FROM pull_requests WHERE id = ?1", params![id])?;
            }
        }
        for p in prs {
            tx.execute(
                "INSERT INTO pull_requests
                    (id, repo_id, number, title, author, state, draft, mergeable,
                     ci_state, review_state, head_ref, base_ref,
                     additions, deletions, changed_files, comments_count, updated_at, body, fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
                 ON CONFLICT(id) DO UPDATE SET
                    title=excluded.title,
                    author=excluded.author,
                    state=excluded.state,
                    draft=excluded.draft,
                    mergeable=excluded.mergeable,
                    ci_state=excluded.ci_state,
                    review_state=excluded.review_state,
                    head_ref=excluded.head_ref,
                    base_ref=excluded.base_ref,
                    additions=COALESCE(excluded.additions, pull_requests.additions),
                    deletions=COALESCE(excluded.deletions, pull_requests.deletions),
                    changed_files=COALESCE(excluded.changed_files, pull_requests.changed_files),
                    comments_count=excluded.comments_count,
                    updated_at=excluded.updated_at,
                    body=COALESCE(excluded.body, pull_requests.body),
                    fetched_at=excluded.fetched_at",
                params![
                    p.id,
                    repo_id,
                    p.number,
                    p.title,
                    p.author,
                    p.state,
                    p.draft as i64,
                    p.mergeable,
                    p.ci_state.as_str(),
                    review_state_str(p.review_state),
                    p.head_ref,
                    p.base_ref,
                    p.additions,
                    p.deletions,
                    p.changed_files,
                    p.comments_count,
                    p.updated_at.map(|d| d.to_rfc3339()),
                    p.body,
                    Utc::now().to_rfc3339(),
                ],
            )?;
        }
        tx.execute(
            "UPDATE repos SET open_pr_count = (
                SELECT COUNT(*) FROM pull_requests WHERE repo_id = ?1 AND state = 'open'
             ) WHERE id = ?1",
            params![repo_id],
        )?;
        tx.commit()?;
        Ok(())
        })
    }

    pub async fn list_issues(&self, repo_id: i64) -> Result<Vec<Issue>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Vec<Issue>> {
            let full_name = repo_full_name(&conn, repo_id)?.unwrap_or_default();
            let mut stmt = conn.prepare(
                "SELECT id, repo_id, number, title, author, state, labels, comments_count, updated_at, body
                 FROM issues
                 WHERE repo_id = ?1
                 ORDER BY (state='open') DESC, updated_at DESC",
            )?;
            let rows = stmt.query_map(params![repo_id], |r| issue_from_row(r, &full_name))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub async fn upsert_issues(
        &self,
        repo_id: i64,
        issues: &[Issue],
        include_closed: bool,
        reconcile: bool,
    ) -> Result<()> {
        let mut conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
        let tx = conn.transaction()?;
        if reconcile {
            let keep: std::collections::HashSet<i64> = issues.iter().map(|i| i.id).collect();
            let mut to_delete: Vec<i64> = Vec::new();
            {
                let sql = if include_closed {
                    "SELECT id FROM issues WHERE repo_id = ?1"
                } else {
                    "SELECT id FROM issues WHERE repo_id = ?1 AND state = 'open'"
                };
                let mut stmt = tx.prepare(sql)?;
                let rows = stmt.query_map(params![repo_id], |r| r.get::<_, i64>(0))?;
                for row in rows {
                    let id = row?;
                    if !keep.contains(&id) {
                        to_delete.push(id);
                    }
                }
            }
            for id in to_delete {
                tx.execute("DELETE FROM issues WHERE id = ?1", params![id])?;
            }
        }
        for i in issues {
            tx.execute(
                "INSERT INTO issues
                    (id, repo_id, number, title, author, state, labels, comments_count, updated_at, body, fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(id) DO UPDATE SET
                    title=excluded.title,
                    author=excluded.author,
                    state=excluded.state,
                    labels=excluded.labels,
                    comments_count=excluded.comments_count,
                    updated_at=excluded.updated_at,
                    body=COALESCE(excluded.body, issues.body),
                    fetched_at=excluded.fetched_at",
                params![
                    i.id,
                    repo_id,
                    i.number,
                    i.title,
                    i.author,
                    i.state,
                    serde_json::to_string(&i.labels).unwrap_or_else(|_| "[]".into()),
                    i.comments_count,
                    i.updated_at.map(|d| d.to_rfc3339()),
                    i.body,
                    Utc::now().to_rfc3339(),
                ],
            )?;
        }
        tx.execute(
            "UPDATE repos SET open_issue_count = (
                SELECT COUNT(*) FROM issues WHERE repo_id = ?1 AND state = 'open'
             ) WHERE id = ?1",
            params![repo_id],
        )?;
        tx.commit()?;
        Ok(())
        })
    }

    pub async fn get_readme(&self, repo_id: i64) -> Result<Option<Readme>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Option<Readme>> {
            let row = conn
                .query_row(
                    "SELECT repo_id, content, fetched_at FROM readmes WHERE repo_id = ?1",
                    params![repo_id],
                    |r| {
                        let id: i64 = r.get(0)?;
                        let content: String = r.get(1)?;
                        let fetched: String = r.get(2)?;
                        Ok((id, content, fetched))
                    },
                )
                .optional()?;
            Ok(row.map(|(id, c, f)| Readme {
                repo_id: id,
                content: c,
                fetched_at: parse_dt(&f).unwrap_or_else(Utc::now),
            }))
        })
    }

    pub async fn upsert_readme(
        &self,
        repo_id: i64,
        content: &str,
        etag: Option<&str>,
    ) -> Result<()> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            conn.execute(
                "INSERT INTO readmes (repo_id, content, etag, fetched_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(repo_id) DO UPDATE SET
                    content=excluded.content,
                    etag=excluded.etag,
                    fetched_at=excluded.fetched_at",
                params![repo_id, content, etag, Utc::now().to_rfc3339()],
            )?;
            Ok(())
        })
    }

    pub async fn get_readme_etag(&self, repo_id: i64) -> Result<Option<String>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Option<String>> {
            let v = conn
                .query_row(
                    "SELECT etag FROM readmes WHERE repo_id = ?1",
                    params![repo_id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?;
            Ok(v.flatten())
        })
    }

    /// Bump the readme row's `fetched_at` to "now" without touching content
    /// or etag. Used after a conditional 304 response so subsequent stale
    /// checks back off.
    pub async fn touch_readme(&self, repo_id: i64) -> Result<()> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            conn.execute(
                "UPDATE readmes SET fetched_at = ?1 WHERE repo_id = ?2",
                params![Utc::now().to_rfc3339(), repo_id],
            )?;
            Ok(())
        })
    }

    pub async fn list_sync_log(&self) -> Result<Vec<(String, Option<String>, Option<String>)>> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<Vec<(String, Option<String>, Option<String>)>> {
            let mut stmt = conn.prepare(
                "SELECT resource, last_synced_at, last_status FROM sync_log
                 ORDER BY resource ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub async fn record_sync(&self, resource: &str, status: &str) -> Result<()> {
        let conn = self.inner.lock().await;
        tokio::task::block_in_place(move || -> Result<()> {
            conn.execute(
                "INSERT INTO sync_log (resource, last_synced_at, last_status)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(resource) DO UPDATE SET last_synced_at=excluded.last_synced_at, last_status=excluded.last_status",
                params![resource, Utc::now().to_rfc3339(), status],
            )?;
            Ok(())
        })
    }
}

#[cfg(unix)]
fn restrict_to_owner(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    // Apply to the main DB and its WAL/SHM siblings; SQLite creates these
    // alongside the .db file when WAL mode is enabled.
    let parent = path.parent();
    let stem = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    for candidate in [
        path.to_path_buf(),
        parent
            .map(|p| p.join(format!("{stem}-wal")))
            .unwrap_or_default(),
        parent
            .map(|p| p.join(format!("{stem}-shm")))
            .unwrap_or_default(),
    ] {
        if candidate.as_os_str().is_empty() || !candidate.exists() {
            continue;
        }
        let _ = std::fs::set_permissions(
            &candidate,
            std::fs::Permissions::from_mode(0o600),
        );
    }
}

#[cfg(not(unix))]
fn restrict_to_owner(_path: &Path) {}

fn run_migrations(conn: &Connection) -> Result<()> {
    let _ = conn.execute(
        "ALTER TABLE repos ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute("ALTER TABLE repos ADD COLUMN pinned_at TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE repos ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE repos ADD COLUMN release_source TEXT NOT NULL DEFAULT 'unknown'",
        [],
    );
    let _ = conn.execute("ALTER TABLE repos ADD COLUMN release_source_path TEXT", []);
    let _ = conn.execute("ALTER TABLE repos ADD COLUMN node_id TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE repos ADD COLUMN releases_fetched_at TEXT",
        [],
    );
    Ok(())
}

fn section_str(s: Section) -> &'static str {
    match s {
        Section::Active => "active",
        Section::Org => "org",
        Section::Starred => "starred",
    }
}

fn section_from_str(s: &str) -> Section {
    match s {
        "starred" => Section::Starred,
        "org" => Section::Org,
        _ => Section::Active,
    }
}

fn review_state_str(s: ReviewState) -> &'static str {
    match s {
        ReviewState::Approved => "approved",
        ReviewState::ChangesRequested => "changes_requested",
        ReviewState::ReviewRequested => "review_requested",
        ReviewState::Commented => "commented",
        ReviewState::None => "none",
    }
}

fn review_state_from_str(s: &str) -> ReviewState {
    match s {
        "approved" => ReviewState::Approved,
        "changes_requested" => ReviewState::ChangesRequested,
        "review_requested" => ReviewState::ReviewRequested,
        "commented" => ReviewState::Commented,
        _ => ReviewState::None,
    }
}

fn parse_dt(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|d| d.with_timezone(&Utc))
}

fn parse_opt_dt(o: Option<String>) -> Option<DateTime<Utc>> {
    o.as_deref().and_then(parse_dt)
}

fn repo_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Repo> {
    let id: i64 = r.get(0)?;
    let owner: String = r.get(1)?;
    let name: String = r.get(2)?;
    let default_branch: String = r.get(3)?;
    let is_private: i64 = r.get(4)?;
    let starred: i64 = r.get(5)?;
    let pinned: i64 = r.get(6)?;
    let hidden: i64 = r.get(7)?;
    let section: String = r.get(8)?;
    let pushed_at: Option<String> = r.get(9)?;
    let updated_at: Option<String> = r.get(10)?;
    let last_activity_at: Option<String> = r.get(11)?;
    let open_pr_count: i64 = r.get(12)?;
    let open_issue_count: i64 = r.get(13)?;
    let score: f64 = r.get(14)?;
    let node_id: Option<String> = r.get(15)?;
    let release_source: String = r.get(16)?;
    let release_source_path: Option<String> = r.get(17)?;
    let releases_fetched_at: Option<String> = r.get(18)?;
    Ok(Repo {
        id,
        owner,
        name,
        default_branch,
        is_private: is_private != 0,
        starred: starred != 0,
        pinned: pinned != 0,
        hidden: hidden != 0,
        section: section_from_str(&section),
        pushed_at: parse_opt_dt(pushed_at),
        updated_at: parse_opt_dt(updated_at),
        last_activity_at: parse_opt_dt(last_activity_at),
        open_pr_count,
        open_issue_count,
        score,
        node_id,
        release_source: ReleaseSource::from_str(&release_source),
        release_source_path,
        releases_fetched_at: parse_opt_dt(releases_fetched_at),
    })
}

fn release_from_row(r: &rusqlite::Row<'_>, repo_full: &str) -> rusqlite::Result<ReleaseEntry> {
    let repo_id: i64 = r.get(0)?;
    let kind: String = r.get(1)?;
    let version: Option<String> = r.get(2)?;
    let title: Option<String> = r.get(3)?;
    let body: String = r.get(4)?;
    let published_at: Option<String> = r.get(5)?;
    let url: String = r.get(6)?;
    let external_id: String = r.get(7)?;
    let is_prerelease: i64 = r.get(8)?;
    Ok(ReleaseEntry {
        repo_id,
        repo_full_name: repo_full.to_string(),
        kind: ReleaseKind::from_str(&kind),
        version,
        title,
        body,
        published_at: parse_opt_dt(published_at),
        url,
        external_id,
        is_prerelease: is_prerelease != 0,
    })
}

fn pr_from_row(r: &rusqlite::Row<'_>, repo_full: &str) -> rusqlite::Result<PullRequest> {
    let id: i64 = r.get(0)?;
    let repo_id: i64 = r.get(1)?;
    let number: i64 = r.get(2)?;
    let title: String = r.get(3)?;
    let author: String = r.get(4)?;
    let state: String = r.get(5)?;
    let draft: i64 = r.get(6)?;
    let mergeable: Option<String> = r.get(7)?;
    let ci_state: String = r.get(8)?;
    let review_state: String = r.get(9)?;
    let head_ref: String = r.get(10)?;
    let base_ref: String = r.get(11)?;
    let additions: Option<i64> = r.get(12)?;
    let deletions: Option<i64> = r.get(13)?;
    let changed_files: Option<i64> = r.get(14)?;
    let comments_count: i64 = r.get(15)?;
    let updated_at: Option<String> = r.get(16)?;
    let body: Option<String> = r.get(17)?;
    Ok(PullRequest {
        id,
        repo_id,
        repo_full_name: repo_full.to_string(),
        number,
        title,
        author,
        state,
        draft: draft != 0,
        mergeable,
        ci_state: CiState::from_str(&ci_state),
        review_state: review_state_from_str(&review_state),
        head_ref,
        base_ref,
        additions,
        deletions,
        changed_files,
        comments_count,
        updated_at: parse_opt_dt(updated_at),
        body,
    })
}

fn issue_from_row(r: &rusqlite::Row<'_>, repo_full: &str) -> rusqlite::Result<Issue> {
    let id: i64 = r.get(0)?;
    let repo_id: i64 = r.get(1)?;
    let number: i64 = r.get(2)?;
    let title: String = r.get(3)?;
    let author: String = r.get(4)?;
    let state: String = r.get(5)?;
    let labels_json: String = r.get(6)?;
    let comments_count: i64 = r.get(7)?;
    let updated_at: Option<String> = r.get(8)?;
    let body: Option<String> = r.get(9)?;
    Ok(Issue {
        id,
        repo_id,
        repo_full_name: repo_full.to_string(),
        number,
        title,
        author,
        state,
        labels: serde_json::from_str(&labels_json).unwrap_or_default(),
        comments_count,
        updated_at: parse_opt_dt(updated_at),
        body,
    })
}

fn repo_full_name(conn: &Connection, repo_id: i64) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT owner||'/'||name FROM repos WHERE id = ?1",
        params![repo_id],
        |r| r.get::<_, String>(0),
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_repo() -> Repo {
        Repo {
            id: 1,
            owner: "me".into(),
            name: "proj".into(),
            default_branch: "main".into(),
            is_private: false,
            starred: false,
            pinned: false,
            hidden: false,
            section: Section::Active,
            pushed_at: None,
            updated_at: None,
            last_activity_at: None,
            open_pr_count: 0,
            open_issue_count: 0,
            score: 0.0,
            node_id: None,
            release_source: ReleaseSource::Unknown,
            release_source_path: None,
            releases_fetched_at: None,
        }
    }

    fn test_pr(id: i64, number: i64, state: &str) -> PullRequest {
        PullRequest {
            id,
            repo_id: 1,
            repo_full_name: "me/proj".into(),
            number,
            title: format!("pr {}", number),
            author: "me".into(),
            state: state.into(),
            draft: false,
            mergeable: None,
            ci_state: CiState::None,
            review_state: ReviewState::None,
            head_ref: "feat".into(),
            base_ref: "main".into(),
            additions: None,
            deletions: None,
            changed_files: None,
            comments_count: 0,
            updated_at: Some(Utc::now()),
            body: None,
        }
    }

    /// A PR closed on GitHub drops out of an open-only listing; an
    /// authoritative (reconciling) upsert must remove its stale open row.
    #[tokio::test(flavor = "multi_thread")]
    async fn reconcile_drops_prs_closed_upstream() {
        let cache = Cache::open_in_memory().unwrap();
        cache.upsert_repos(&[test_repo()]).await.unwrap();

        // Initial sync: two open PRs.
        cache
            .upsert_prs(1, &[test_pr(10, 1, "open"), test_pr(11, 2, "open")], false, false)
            .await
            .unwrap();

        // PR #2 was closed on github.com; a fresh open-only listing only
        // returns #1. Reconcile should drop the zombie row for #2.
        cache.upsert_prs(1, &[test_pr(10, 1, "open")], false, true).await.unwrap();
        let prs = cache.list_prs(1).await.unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].number, 1);
    }

    /// Non-authoritative (search) upserts must NOT delete anything.
    #[tokio::test(flavor = "multi_thread")]
    async fn merge_only_upsert_keeps_existing_rows() {
        let cache = Cache::open_in_memory().unwrap();
        cache.upsert_repos(&[test_repo()]).await.unwrap();
        cache
            .upsert_prs(1, &[test_pr(10, 1, "open"), test_pr(11, 2, "open")], false, false)
            .await
            .unwrap();
        cache.upsert_prs(1, &[test_pr(10, 1, "open")], false, false).await.unwrap();
        assert_eq!(cache.list_prs(1).await.unwrap().len(), 2);
    }

    /// Reconciling an open-only listing must preserve cached closed/merged
    /// rows (they can't appear in the fetched set by definition).
    #[tokio::test(flavor = "multi_thread")]
    async fn open_only_reconcile_preserves_closed_rows() {
        let cache = Cache::open_in_memory().unwrap();
        cache.upsert_repos(&[test_repo()]).await.unwrap();
        cache
            .upsert_prs(1, &[test_pr(10, 1, "open"), test_pr(11, 2, "merged")], false, false)
            .await
            .unwrap();
        cache.upsert_prs(1, &[test_pr(10, 1, "open")], false, true).await.unwrap();
        let prs = cache.list_prs(1).await.unwrap();
        assert_eq!(prs.len(), 2);
    }
}
