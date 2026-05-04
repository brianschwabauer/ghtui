use std::sync::{Arc, RwLock};

use chrono::{DateTime, Utc};
use octocrab::Octocrab;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::models::{
    CiState, Comment, Issue, PullRequest, ReleaseEntry, ReleaseKind, Repo, ReviewState, Section,
};

#[derive(Clone, Debug)]
pub struct RateLimitSnapshot {
    pub core_remaining: u64,
    pub core_limit: u64,
    pub core_reset_at: DateTime<Utc>,
    pub graphql_remaining: u64,
    pub graphql_limit: u64,
    pub graphql_reset_at: DateTime<Utc>,
    pub search_remaining: u64,
    pub search_limit: u64,
    pub search_reset_at: DateTime<Utc>,
    pub fetched_at: DateTime<Utc>,
}

impl RateLimitSnapshot {
    /// Remaining count across the *long-window* buckets that ghtui can
    /// actually exhaust under sustained use. The search bucket is
    /// deliberately excluded: search has a 30-per-minute cap, so 30
    /// remaining is its healthy ceiling, not a near-empty state — using it
    /// for the low-quota warning would make the warning permanent.
    pub fn warn_remaining(&self) -> u64 {
        self.graphql_remaining.min(self.core_remaining)
    }

    /// Reset time of whichever long-window bucket has the fewer remaining
    /// requests — i.e. the one the warning is referring to. This means the
    /// "resets in N minutes" message lines up with the bucket the user is
    /// being warned about, not the always-resetting-every-minute search
    /// bucket.
    pub fn warn_reset_at(&self) -> DateTime<Utc> {
        if self.graphql_remaining <= self.core_remaining {
            self.graphql_reset_at
        } else {
            self.core_reset_at
        }
    }
}

#[derive(Clone, Debug)]
pub enum ReadmeFetch {
    /// Server returned a fresh body — write it to the cache and remember the
    /// new ETag for the next conditional request.
    Modified { content: String, etag: Option<String> },
    /// Server replied 304 Not Modified — the cached copy is still valid.
    NotModified,
}

const SEARCH_PR_QUERY: &str = r#"
query($q: String!, $cursor: String, $first: Int!) {
    search(query: $q, type: ISSUE, first: $first, after: $cursor) {
        issueCount
        pageInfo { endCursor hasNextPage }
        nodes {
            ... on PullRequest {
                databaseId number title isDraft state
                author { login }
                headRefName baseRefName
                mergeable updatedAt
                body
                additions deletions changedFiles
                comments { totalCount }
                reviewDecision
                repository { nameWithOwner databaseId }
                commits(last: 1) {
                    nodes { commit { statusCheckRollup { state } } }
                }
            }
        }
    }
}"#;

const SEARCH_ISSUE_QUERY: &str = r#"
query($q: String!, $cursor: String, $first: Int!) {
    search(query: $q, type: ISSUE, first: $first, after: $cursor) {
        issueCount
        pageInfo { endCursor hasNextPage }
        nodes {
            ... on Issue {
                databaseId number title body state
                author { login }
                updatedAt
                comments { totalCount }
                labels(first: 10) { nodes { name } }
                repository { nameWithOwner databaseId }
            }
        }
    }
}"#;

#[derive(Clone)]
pub struct Github {
    octo: Arc<Octocrab>,
    pub viewer: String,
    rate_limit: Arc<RwLock<Option<RateLimitSnapshot>>>,
    /// Held privately so we can issue conditional REST requests (e.g. README
    /// fetch with `If-None-Match`) that octocrab's typed wrappers don't
    /// expose.
    token: String,
    http: reqwest::Client,
}

impl Github {
    pub async fn new(token: &str, known_viewer: Option<&str>) -> Result<Self> {
        let octo = Octocrab::builder()
            .personal_token(token.to_string())
            .build()?;
        // Skip the viewer GraphQL roundtrip on the boot path when we already
        // know the login (e.g. from `gh`'s hosts.yml). Saves ~500ms before
        // the TUI first paints.
        let viewer = match known_viewer {
            Some(v) if !v.is_empty() => v.to_string(),
            _ => octo.current().user().await?.login,
        };
        let http = reqwest::Client::builder()
            .user_agent(concat!("ghtui/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Github {
            octo: Arc::new(octo),
            viewer,
            rate_limit: Arc::new(RwLock::new(None)),
            token: token.to_string(),
            http,
        })
    }

    /// Read the current cached rate-limit snapshot. Updated by
    /// [`Self::refresh_rate_limit`] from the sync task.
    pub fn rate_limit(&self) -> Option<RateLimitSnapshot> {
        self.rate_limit.read().ok().and_then(|g| g.clone())
    }

    /// Fetch /rate_limit (this endpoint itself does not consume quota) and
    /// update the cached snapshot. Call from the background sync task.
    pub async fn refresh_rate_limit(&self) -> Result<()> {
        let r = self.octo.ratelimit().get().await?;
        let core = &r.resources.core;
        let search = &r.resources.search;
        let graphql = r.resources.graphql.as_ref().unwrap_or(&r.rate);
        let snap = RateLimitSnapshot {
            core_remaining: core.remaining as u64,
            core_limit: core.limit as u64,
            core_reset_at: epoch_to_dt(core.reset),
            graphql_remaining: graphql.remaining as u64,
            graphql_limit: graphql.limit as u64,
            graphql_reset_at: epoch_to_dt(graphql.reset),
            search_remaining: search.remaining as u64,
            search_limit: search.limit as u64,
            search_reset_at: epoch_to_dt(search.reset),
            fetched_at: Utc::now(),
        };
        if let Ok(mut w) = self.rate_limit.write() {
            *w = Some(snap);
        }
        Ok(())
    }

    pub async fn list_my_repos(&self) -> Result<Vec<Repo>> {
        let query = r#"
        query($cursor: String) {
            viewer {
                repositories(first: 100, after: $cursor,
                             affiliations: [OWNER, COLLABORATOR, ORGANIZATION_MEMBER],
                             ownerAffiliations: [OWNER, COLLABORATOR, ORGANIZATION_MEMBER],
                             orderBy: {field: PUSHED_AT, direction: DESC}) {
                    pageInfo { hasNextPage endCursor }
                    nodes {
                        id databaseId name owner { login } isPrivate
                        defaultBranchRef { name }
                        pushedAt updatedAt
                        pullRequests(states: OPEN) { totalCount }
                        issues(states: OPEN) { totalCount }
                    }
                }
            }
        }"#;
        let viewer = self.viewer.clone();
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let body = json!({ "query": query, "variables": { "cursor": cursor } });
            let resp: Value = self.octo.graphql(&body).await?;
            let nodes = resp
                .pointer("/data/viewer/repositories/nodes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for n in nodes {
                if let Some(repo) = parse_repo_node(&n, &viewer, false) {
                    out.push(repo);
                }
            }
            let page = resp.pointer("/data/viewer/repositories/pageInfo").cloned();
            let has_next = page
                .as_ref()
                .and_then(|p| p.get("hasNextPage"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !has_next {
                break;
            }
            cursor = page
                .and_then(|p| p.get("endCursor").cloned())
                .and_then(|v| v.as_str().map(String::from));
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }

    pub async fn list_starred(&self) -> Result<Vec<Repo>> {
        let query = r#"
        query($cursor: String) {
            viewer {
                starredRepositories(first: 100, after: $cursor,
                                    orderBy: {field: STARRED_AT, direction: DESC}) {
                    pageInfo { hasNextPage endCursor }
                    nodes {
                        id databaseId name owner { login } isPrivate
                        defaultBranchRef { name }
                        pushedAt updatedAt
                        pullRequests(states: OPEN) { totalCount }
                        issues(states: OPEN) { totalCount }
                    }
                }
            }
        }"#;
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        let mut page_count = 0;
        loop {
            page_count += 1;
            if page_count > 5 {
                break;
            }
            let body = json!({ "query": query, "variables": { "cursor": cursor } });
            let resp: Value = self.octo.graphql(&body).await?;
            let nodes = resp
                .pointer("/data/viewer/starredRepositories/nodes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for n in nodes {
                if let Some(repo) = parse_repo_node(&n, &self.viewer, true) {
                    out.push(repo);
                }
            }
            let page = resp.pointer("/data/viewer/starredRepositories/pageInfo").cloned();
            let has_next = page
                .as_ref()
                .and_then(|p| p.get("hasNextPage"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !has_next {
                break;
            }
            cursor = page
                .and_then(|p| p.get("endCursor").cloned())
                .and_then(|v| v.as_str().map(String::from));
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }

    pub async fn list_prs_page(
        &self,
        owner: &str,
        name: &str,
        include_closed: bool,
        after: Option<&str>,
        page_size: i32,
    ) -> Result<PrsPage> {
        let states = if include_closed { "[OPEN, CLOSED, MERGED]" } else { "[OPEN]" };
        let query = format!(
            r#"
        query($owner: String!, $name: String!, $cursor: String, $first: Int!) {{
            repository(owner: $owner, name: $name) {{
                pullRequests(first: $first, after: $cursor, states: {states}, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{
                    pageInfo {{ endCursor hasNextPage }}
                    totalCount
                    nodes {{
                        databaseId number title isDraft state
                        author {{ login }}
                        headRefName baseRefName
                        mergeable updatedAt
                        body
                        additions deletions changedFiles
                        comments {{ totalCount }}
                        reviewDecision
                        commits(last: 1) {{
                            nodes {{ commit {{ statusCheckRollup {{ state }} }} }}
                        }}
                    }}
                }}
            }}
        }}"#
        );
        let body = json!({
            "query": query,
            "variables": { "owner": owner, "name": name, "cursor": after, "first": page_size }
        });
        let resp: Value = self.octo.graphql(&body).await?;
        let nodes = resp
            .pointer("/data/repository/pullRequests/nodes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let full = format!("{}/{}", owner, name);
        let mut items = Vec::new();
        for n in nodes {
            if let Some(pr) = parse_pr_node(&n, &full, 0) {
                items.push(pr);
            }
        }
        let page = resp.pointer("/data/repository/pullRequests/pageInfo");
        let end_cursor = page
            .and_then(|p| p.get("endCursor"))
            .and_then(|v| v.as_str().map(String::from));
        let has_next = page
            .and_then(|p| p.get("hasNextPage"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let total_count = resp
            .pointer("/data/repository/pullRequests/totalCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        Ok(PrsPage { items, end_cursor, has_next, total_count })
    }

    pub async fn list_all_prs_page(
        &self,
        include_closed: bool,
        after: Option<&str>,
        page_size: i32,
    ) -> Result<PrsPage> {
        let states = if include_closed { "[OPEN, CLOSED, MERGED]" } else { "[OPEN]" };
        let query = format!(
            r#"
        query($cursor: String, $first: Int!) {{
            viewer {{
                pullRequests(first: $first, after: $cursor, states: {states}, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{
                    pageInfo {{ endCursor hasNextPage }}
                    totalCount
                    nodes {{
                        databaseId number title isDraft state
                        author {{ login }}
                        headRefName baseRefName
                        mergeable updatedAt
                        body
                        additions deletions changedFiles
                        comments {{ totalCount }}
                        reviewDecision
                        repository {{ nameWithOwner databaseId }}
                        commits(last: 1) {{
                            nodes {{ commit {{ statusCheckRollup {{ state }} }} }}
                        }}
                    }}
                }}
            }}
        }}"#
        );
        let body = json!({
            "query": query,
            "variables": { "cursor": after, "first": page_size }
        });
        let resp: Value = self.octo.graphql(&body).await?;
        let nodes = resp
            .pointer("/data/viewer/pullRequests/nodes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut items = Vec::new();
        for n in nodes {
            let full = n
                .pointer("/repository/nameWithOwner")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let repo_id = n
                .pointer("/repository/databaseId")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if let Some(pr) = parse_pr_node(&n, &full, repo_id) {
                items.push(pr);
            }
        }
        let page = resp.pointer("/data/viewer/pullRequests/pageInfo");
        let end_cursor = page
            .and_then(|p| p.get("endCursor"))
            .and_then(|v| v.as_str().map(String::from));
        let has_next = page
            .and_then(|p| p.get("hasNextPage"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let total_count = resp
            .pointer("/data/viewer/pullRequests/totalCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        Ok(PrsPage { items, end_cursor, has_next, total_count })
    }

    pub async fn search_prs(
        &self,
        query: &str,
        after: Option<&str>,
        page_size: i32,
    ) -> Result<PrsPage> {
        let body = json!({
            "query": SEARCH_PR_QUERY,
            "variables": { "q": query, "cursor": after, "first": page_size }
        });
        let resp: Value = self.octo.graphql(&body).await?;
        let nodes = resp
            .pointer("/data/search/nodes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut items = Vec::new();
        for n in nodes {
            let full = n
                .pointer("/repository/nameWithOwner")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let repo_id = n
                .pointer("/repository/databaseId")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if let Some(pr) = parse_pr_node(&n, &full, repo_id) {
                items.push(pr);
            }
        }
        let page = resp.pointer("/data/search/pageInfo");
        let end_cursor = page
            .and_then(|p| p.get("endCursor"))
            .and_then(|v| v.as_str().map(String::from));
        let has_next = page
            .and_then(|p| p.get("hasNextPage"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let total_count = resp
            .pointer("/data/search/issueCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        Ok(PrsPage { items, end_cursor, has_next, total_count })
    }

    pub async fn search_issues(
        &self,
        query: &str,
        after: Option<&str>,
        page_size: i32,
    ) -> Result<IssuesPage> {
        let body = json!({
            "query": SEARCH_ISSUE_QUERY,
            "variables": { "q": query, "cursor": after, "first": page_size }
        });
        let resp: Value = self.octo.graphql(&body).await?;
        let nodes = resp
            .pointer("/data/search/nodes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut items = Vec::new();
        for n in nodes {
            let full = n
                .pointer("/repository/nameWithOwner")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if let Some(issue) = parse_issue_node(&n, &full) {
                items.push(issue);
            }
        }
        let page = resp.pointer("/data/search/pageInfo");
        let end_cursor = page
            .and_then(|p| p.get("endCursor"))
            .and_then(|v| v.as_str().map(String::from));
        let has_next = page
            .and_then(|p| p.get("hasNextPage"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let total_count = resp
            .pointer("/data/search/issueCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        Ok(IssuesPage { items, end_cursor, has_next, total_count })
    }

    pub async fn list_issues_page(
        &self,
        owner: &str,
        name: &str,
        include_closed: bool,
        after: Option<&str>,
        page_size: i32,
    ) -> Result<IssuesPage> {
        let states = if include_closed { "[OPEN, CLOSED]" } else { "[OPEN]" };
        let query = format!(
            r#"
        query($owner: String!, $name: String!, $cursor: String, $first: Int!) {{
            repository(owner: $owner, name: $name) {{
                issues(first: $first, after: $cursor, states: {states}, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{
                    pageInfo {{ endCursor hasNextPage }}
                    totalCount
                    nodes {{
                        databaseId number title body state
                        author {{ login }}
                        updatedAt
                        comments {{ totalCount }}
                        labels(first: 10) {{ nodes {{ name }} }}
                    }}
                }}
            }}
        }}"#
        );
        let body = json!({
            "query": query,
            "variables": { "owner": owner, "name": name, "cursor": after, "first": page_size }
        });
        let resp: Value = self.octo.graphql(&body).await?;
        let nodes = resp
            .pointer("/data/repository/issues/nodes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let full = format!("{}/{}", owner, name);
        let mut items = Vec::new();
        for n in nodes {
            if let Some(issue) = parse_issue_node(&n, &full) {
                items.push(issue);
            }
        }
        let page = resp.pointer("/data/repository/issues/pageInfo");
        let end_cursor = page
            .and_then(|p| p.get("endCursor"))
            .and_then(|v| v.as_str().map(String::from));
        let has_next = page
            .and_then(|p| p.get("hasNextPage"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let total_count = resp
            .pointer("/data/repository/issues/totalCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        Ok(IssuesPage { items, end_cursor, has_next, total_count })
    }

    /// Fetch a repository README. If `etag` is supplied, send `If-None-Match`
    /// so an unchanged README returns 304 and costs no quota.
    pub async fn get_readme(
        &self,
        owner: &str,
        name: &str,
        etag: Option<&str>,
    ) -> Result<ReadmeFetch> {
        let url = format!("https://api.github.com/repos/{}/{}/readme", owner, name);
        let mut req = self
            .http
            .get(&url)
            .header("Accept", "application/vnd.github.raw")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .bearer_auth(&self.token);
        if let Some(e) = etag {
            req = req.header("If-None-Match", e);
        }
        let resp = req.send().await?;
        let status = resp.status();
        if status.as_u16() == 304 {
            return Ok(ReadmeFetch::NotModified);
        }
        if status.as_u16() == 404 {
            // Repo with no README — treat as a known-empty result, not an
            // error, so the cache stops re-asking.
            return Ok(ReadmeFetch::Modified { content: String::new(), etag: None });
        }
        if !status.is_success() {
            return Err(Error::Other(format!("readme fetch: HTTP {}", status)));
        }
        let new_etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|h| h.to_str().ok())
            .map(String::from);
        let content = resp.text().await.unwrap_or_default();
        Ok(ReadmeFetch::Modified { content, etag: new_etag })
    }

    pub async fn get_pr_body(&self, owner: &str, name: &str, number: u64) -> Result<String> {
        let pr = self.octo.pulls(owner, name).get(number).await?;
        Ok(pr.body.unwrap_or_default())
    }

    pub async fn merge_pr(
        &self,
        owner: &str,
        name: &str,
        number: u64,
        method: MergeMethod,
    ) -> Result<()> {
        let route = format!("/repos/{owner}/{name}/pulls/{number}/merge");
        let body = json!({ "merge_method": method.as_str() });
        let _: Value = self.octo.put(route, Some(&body)).await?;
        Ok(())
    }

    pub async fn submit_review(
        &self,
        owner: &str,
        name: &str,
        number: u64,
        event: ReviewEvent,
        body: &str,
    ) -> Result<()> {
        let route = format!("/repos/{owner}/{name}/pulls/{number}/reviews");
        let payload = json!({ "event": event.as_str(), "body": body });
        let _: Value = self.octo.post(route, Some(&payload)).await?;
        Ok(())
    }

    pub async fn comment_issue(
        &self,
        owner: &str,
        name: &str,
        number: u64,
        body: &str,
    ) -> Result<()> {
        let route = format!("/repos/{owner}/{name}/issues/{number}/comments");
        let payload = json!({ "body": body });
        let _: Value = self.octo.post(route, Some(&payload)).await?;
        Ok(())
    }

    pub async fn create_pr(
        &self,
        owner: &str,
        name: &str,
        title: &str,
        head: &str,
        base: &str,
        body: &str,
        draft: bool,
    ) -> Result<u64> {
        let pr = self
            .octo
            .pulls(owner, name)
            .create(title, head, base)
            .body(body)
            .draft(draft)
            .send()
            .await?;
        Ok(pr.number)
    }

    pub async fn star(&self, owner: &str, name: &str) -> Result<()> {
        let route = format!("/user/starred/{owner}/{name}");
        let _: Value = self.octo.put(route, None::<&()>).await?;
        Ok(())
    }

    pub async fn unstar(&self, owner: &str, name: &str) -> Result<()> {
        let route = format!("/user/starred/{owner}/{name}");
        self.octo._delete(route, None::<&()>).await?;
        Ok(())
    }

    pub async fn close_issue(&self, owner: &str, name: &str, number: u64) -> Result<()> {
        let route = format!("/repos/{owner}/{name}/issues/{number}");
        let body = json!({ "state": "closed" });
        let _: Value = self.octo.patch(route, Some(&body)).await?;
        Ok(())
    }

    pub async fn create_issue(
        &self,
        owner: &str,
        name: &str,
        title: &str,
        body: &str,
    ) -> Result<u64> {
        let route = format!("/repos/{owner}/{name}/issues");
        let payload = json!({ "title": title, "body": body });
        let resp: Value = self.octo.post(route, Some(&payload)).await?;
        Ok(resp.get("number").and_then(|v| v.as_i64()).unwrap_or(0) as u64)
    }

    pub async fn close_pr(&self, owner: &str, name: &str, number: u64) -> Result<()> {
        let route = format!("/repos/{owner}/{name}/pulls/{number}");
        let body = json!({ "state": "closed" });
        let _: Value = self.octo.patch(route, Some(&body)).await?;
        Ok(())
    }

    pub async fn reopen_pr(&self, owner: &str, name: &str, number: u64) -> Result<()> {
        let route = format!("/repos/{owner}/{name}/pulls/{number}");
        let body = json!({ "state": "open" });
        let _: Value = self.octo.patch(route, Some(&body)).await?;
        Ok(())
    }

    pub async fn reopen_issue(&self, owner: &str, name: &str, number: u64) -> Result<()> {
        let route = format!("/repos/{owner}/{name}/issues/{number}");
        let body = json!({ "state": "open" });
        let _: Value = self.octo.patch(route, Some(&body)).await?;
        Ok(())
    }

    pub async fn update_title(
        &self,
        kind: &str,
        owner: &str,
        name: &str,
        number: u64,
        title: &str,
    ) -> Result<()> {
        let route = format!("/repos/{owner}/{name}/{kind}/{number}");
        let body = json!({ "title": title });
        let _: Value = self.octo.patch(route, Some(&body)).await?;
        Ok(())
    }

    pub async fn pr_diff(&self, owner: &str, name: &str, number: u64) -> Result<String> {
        use http::header::{HeaderMap, HeaderValue, ACCEPT};
        let route = format!("/repos/{owner}/{name}/pulls/{number}");
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/vnd.github.diff"));
        let resp = self.octo._get_with_headers(route, Some(headers)).await?;
        let resp = octocrab::map_github_error(resp).await?;
        let body = self.octo.body_to_string(resp).await?;
        Ok(body)
    }

    pub async fn list_releases(
        &self,
        owner: &str,
        name: &str,
        limit: i32,
    ) -> Result<Vec<ReleaseEntry>> {
        let query = r#"
        query($owner: String!, $name: String!, $first: Int!) {
            repository(owner: $owner, name: $name) {
                releases(first: $first, orderBy: {field: CREATED_AT, direction: DESC}) {
                    nodes {
                        id name tagName isDraft isPrerelease
                        publishedAt createdAt
                        descriptionHTML
                        description
                        url
                    }
                }
            }
        }"#;
        let body = json!({
            "query": query,
            "variables": { "owner": owner, "name": name, "first": limit }
        });
        let resp: Value = self.octo.graphql(&body).await?;
        let nodes = resp
            .pointer("/data/repository/releases/nodes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let full = format!("{}/{}", owner, name);
        let mut out = Vec::new();
        for n in nodes {
            if n.get("isDraft").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            if let Some(e) = parse_release_node(&n, 0, &full) {
                out.push(e);
            }
        }
        Ok(out)
    }

    pub async fn list_tags(
        &self,
        owner: &str,
        name: &str,
        limit: i32,
    ) -> Result<Vec<ReleaseEntry>> {
        let query = r#"
        query($owner: String!, $name: String!, $first: Int!) {
            repository(owner: $owner, name: $name) {
                refs(refPrefix: "refs/tags/", first: $first,
                     orderBy: {field: TAG_COMMIT_DATE, direction: DESC}) {
                    nodes {
                        name
                        target {
                            __typename
                            ... on Tag {
                                tagger { date }
                                target { ... on Commit { committedDate oid } }
                            }
                            ... on Commit { committedDate oid }
                        }
                    }
                }
            }
        }"#;
        let body = json!({
            "query": query,
            "variables": { "owner": owner, "name": name, "first": limit }
        });
        let resp: Value = self.octo.graphql(&body).await?;
        let nodes = resp
            .pointer("/data/repository/refs/nodes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let full = format!("{}/{}", owner, name);
        let mut out = Vec::new();
        for n in nodes {
            if let Some(e) = parse_tag_node(&n, &full) {
                out.push(e);
            }
        }
        Ok(out)
    }

    pub async fn find_changelog(&self, owner: &str, name: &str) -> Result<Option<String>> {
        let route = format!("/repos/{owner}/{name}/contents");
        let resp: Result<Value> =
            self.octo.get(&route, None::<&()>).await.map_err(Error::from);
        let arr = match resp {
            Ok(v) => v.as_array().cloned().unwrap_or_default(),
            Err(_) => return Ok(None),
        };
        let candidates = [
            "changelog.md",
            "changelog",
            "changelog.rst",
            "changelog.txt",
            "changes.md",
            "changes",
            "history.md",
            "history",
            "news.md",
            "news",
            "releases.md",
        ];
        for it in arr {
            let kind = it.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if kind != "file" {
                continue;
            }
            let path = it.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let lower = path.to_ascii_lowercase();
            if candidates.iter().any(|c| lower == *c) {
                return Ok(Some(path.to_string()));
            }
        }
        Ok(None)
    }

    pub async fn get_file_content(
        &self,
        owner: &str,
        name: &str,
        path: &str,
    ) -> Result<String> {
        let route = format!("/repos/{owner}/{name}/contents/{path}");
        let resp: Value = self.octo.get(&route, None::<&()>).await?;
        let encoded = resp.get("content").and_then(|v| v.as_str()).unwrap_or("");
        let cleaned: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = base64_decode(&cleaned).unwrap_or_default();
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub async fn list_recent_commits(
        &self,
        owner: &str,
        name: &str,
        limit: i32,
    ) -> Result<Vec<ReleaseEntry>> {
        let query = r#"
        query($owner: String!, $name: String!, $first: Int!) {
            repository(owner: $owner, name: $name) {
                defaultBranchRef {
                    target {
                        ... on Commit {
                            history(first: $first) {
                                nodes {
                                    oid abbreviatedOid messageHeadline messageBody
                                    committedDate
                                    author { name user { login } }
                                    url
                                }
                            }
                        }
                    }
                }
            }
        }"#;
        let body = json!({
            "query": query,
            "variables": { "owner": owner, "name": name, "first": limit }
        });
        let resp: Value = self.octo.graphql(&body).await?;
        let nodes = resp
            .pointer("/data/repository/defaultBranchRef/target/history/nodes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let full = format!("{}/{}", owner, name);
        let mut out = Vec::new();
        for n in nodes {
            if let Some(e) = parse_commit_node(&n, &full) {
                out.push(e);
            }
        }
        Ok(out)
    }

    pub async fn detect_release_source(
        &self,
        owner: &str,
        name: &str,
    ) -> Result<(crate::models::ReleaseSource, Option<String>)> {
        let query = r#"
        query($owner: String!, $name: String!) {
            repository(owner: $owner, name: $name) {
                releases(first: 1) { totalCount }
                refs(refPrefix: "refs/tags/", first: 1) { totalCount }
                object(expression: "HEAD:") {
                    ... on Tree {
                        entries { name type }
                    }
                }
            }
        }"#;
        let body = json!({
            "query": query,
            "variables": { "owner": owner, "name": name }
        });
        let resp: Value = self.octo.graphql(&body).await?;
        let release_count = resp
            .pointer("/data/repository/releases/totalCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if release_count > 0 {
            return Ok((crate::models::ReleaseSource::Releases, None));
        }
        let entries = resp
            .pointer("/data/repository/object/entries")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let candidates = [
            "changelog.md",
            "changelog",
            "changelog.rst",
            "changelog.txt",
            "changes.md",
            "changes",
            "history.md",
            "history",
            "news.md",
            "news",
            "releases.md",
        ];
        for e in &entries {
            if e.get("type").and_then(|v| v.as_str()) != Some("blob") {
                continue;
            }
            let n = e.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let lower = n.to_ascii_lowercase();
            if candidates.iter().any(|c| lower == *c) {
                return Ok((crate::models::ReleaseSource::Changelog, Some(n.to_string())));
            }
        }
        let tag_count = resp
            .pointer("/data/repository/refs/totalCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if tag_count > 0 {
            return Ok((crate::models::ReleaseSource::Tags, None));
        }
        Ok((crate::models::ReleaseSource::None, None))
    }

    /// Batched feed fetch. Takes a list of (repo_id, node_id) and fetches the
    /// most recent few releases for each. Returns a map of repo_id -> entries.
    pub async fn fetch_feed_releases(
        &self,
        repos: &[(i64, String)],
        per_repo: i32,
    ) -> Result<std::collections::HashMap<i64, Vec<ReleaseEntry>>> {
        let mut out: std::collections::HashMap<i64, Vec<ReleaseEntry>> =
            std::collections::HashMap::new();
        for chunk in repos.chunks(50) {
            let ids: Vec<&str> = chunk.iter().map(|(_, n)| n.as_str()).collect();
            let query = r#"
            query($ids: [ID!]!, $first: Int!) {
                nodes(ids: $ids) {
                    __typename
                    ... on Repository {
                        databaseId
                        nameWithOwner
                        releases(first: $first, orderBy: {field: CREATED_AT, direction: DESC}) {
                            nodes {
                                id name tagName isDraft isPrerelease
                                publishedAt createdAt description url
                            }
                        }
                    }
                }
            }"#;
            let body = json!({
                "query": query,
                "variables": { "ids": ids, "first": per_repo }
            });
            let resp: Value = self.octo.graphql(&body).await?;
            let nodes = resp
                .pointer("/data/nodes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for n in nodes {
                let repo_id = n
                    .get("databaseId")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let full = n
                    .get("nameWithOwner")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let release_nodes = n
                    .pointer("/releases/nodes")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let mut entries = Vec::new();
                for rn in release_nodes {
                    if rn.get("isDraft").and_then(|v| v.as_bool()).unwrap_or(false) {
                        continue;
                    }
                    if let Some(e) = parse_release_node(&rn, repo_id, &full) {
                        entries.push(e);
                    }
                }
                out.insert(repo_id, entries);
            }
        }
        Ok(out)
    }

    pub async fn list_issue_comments(
        &self,
        owner: &str,
        name: &str,
        number: u64,
    ) -> Result<Vec<Comment>> {
        let route = format!("/repos/{owner}/{name}/issues/{number}/comments");
        let resp: Value = self.octo.get(&route, None::<&()>).await?;
        let array = resp.as_array().cloned().unwrap_or_default();
        let mut out = Vec::new();
        for item in array {
            let author = item
                .pointer("/user/login")
                .and_then(|v| v.as_str())
                .unwrap_or("ghost")
                .to_string();
            let body = item
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let created_at = item
                .get("created_at")
                .and_then(|v| v.as_str())
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&Utc));
            out.push(Comment { author, body, created_at });
        }
        Ok(out)
    }
}

#[derive(Debug, Clone)]
pub struct PrsPage {
    pub items: Vec<PullRequest>,
    pub end_cursor: Option<String>,
    pub has_next: bool,
    pub total_count: i64,
}

#[derive(Debug, Clone)]
pub struct IssuesPage {
    pub items: Vec<Issue>,
    pub end_cursor: Option<String>,
    pub has_next: bool,
    pub total_count: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum ReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

impl ReviewEvent {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReviewEvent::Approve => "APPROVE",
            ReviewEvent::RequestChanges => "REQUEST_CHANGES",
            ReviewEvent::Comment => "COMMENT",
        }
    }
}

fn parse_dt(v: &Value) -> Option<DateTime<Utc>> {
    v.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc))
}

fn epoch_to_dt(secs: u64) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(secs as i64, 0).unwrap_or_else(Utc::now)
}

fn parse_repo_node(n: &Value, viewer: &str, starred: bool) -> Option<Repo> {
    let id = n.get("databaseId")?.as_i64()?;
    let node_id = n.get("id").and_then(|v| v.as_str()).map(|s| s.to_string());
    let name = n.get("name")?.as_str()?.to_string();
    let owner = n.pointer("/owner/login")?.as_str()?.to_string();
    let section = if starred {
        Section::Starred
    } else if owner.eq_ignore_ascii_case(viewer) {
        Section::Active
    } else {
        Section::Org
    };
    let default_branch = n
        .pointer("/defaultBranchRef/name")
        .and_then(|v| v.as_str())
        .unwrap_or("main")
        .to_string();
    let is_private = n.get("isPrivate").and_then(|v| v.as_bool()).unwrap_or(false);
    let pushed_at = n.get("pushedAt").and_then(parse_dt);
    let updated_at = n.get("updatedAt").and_then(parse_dt);
    let open_pr_count = n
        .pointer("/pullRequests/totalCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let open_issue_count = n
        .pointer("/issues/totalCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let last_activity_at = pushed_at.or(updated_at);
    let score = compute_score(pushed_at, updated_at, open_pr_count);
    Some(Repo {
        id,
        owner,
        name,
        default_branch,
        is_private,
        starred,
        pinned: false,
        hidden: false,
        section,
        pushed_at,
        updated_at,
        last_activity_at,
        open_pr_count,
        open_issue_count,
        score,
        node_id,
        release_source: crate::models::ReleaseSource::Unknown,
        release_source_path: None,
        releases_fetched_at: None,
    })
}

fn compute_score(pushed: Option<DateTime<Utc>>, updated: Option<DateTime<Utc>>, open_prs: i64) -> f64 {
    let now = Utc::now();
    let recency = |d: Option<DateTime<Utc>>| -> f64 {
        match d {
            Some(d) => {
                let secs = (now - d).num_seconds().max(1) as f64;
                let days = secs / 86_400.0;
                (-days / 30.0).exp()
            }
            None => 0.0,
        }
    };
    0.5 * recency(pushed) + 0.3 * recency(updated) + 0.2 * (open_prs as f64).min(5.0) / 5.0
}

fn parse_pr_node(n: &Value, repo_full: &str, repo_id: i64) -> Option<PullRequest> {
    let id = n.get("databaseId")?.as_i64()?;
    let number = n.get("number")?.as_i64()?;
    let title = n.get("title")?.as_str()?.to_string();
    let draft = n.get("isDraft").and_then(|v| v.as_bool()).unwrap_or(false);
    let author = n
        .pointer("/author/login")
        .and_then(|v| v.as_str())
        .unwrap_or("ghost")
        .to_string();
    let head_ref = n.get("headRefName").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let base_ref = n.get("baseRefName").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mergeable = n
        .get("mergeable")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let updated_at = n.get("updatedAt").and_then(parse_dt);
    let body = n.get("body").and_then(|v| v.as_str()).map(|s| s.to_string());
    let additions = n.get("additions").and_then(|v| v.as_i64());
    let deletions = n.get("deletions").and_then(|v| v.as_i64());
    let changed_files = n.get("changedFiles").and_then(|v| v.as_i64());
    let comments_count = n
        .pointer("/comments/totalCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let review_decision = n
        .get("reviewDecision")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let review_state = match review_decision {
        "APPROVED" => ReviewState::Approved,
        "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
        "REVIEW_REQUIRED" => ReviewState::ReviewRequested,
        _ => ReviewState::None,
    };
    let ci_str = n
        .pointer("/commits/nodes/0/commit/statusCheckRollup/state")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let ci_state = CiState::from_str(ci_str);
    let state = n
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("OPEN")
        .to_lowercase();
    Some(PullRequest {
        id,
        repo_id,
        repo_full_name: repo_full.to_string(),
        number,
        title,
        author,
        state,
        draft,
        mergeable,
        ci_state,
        review_state,
        head_ref,
        base_ref,
        additions,
        deletions,
        changed_files,
        comments_count,
        updated_at,
        body,
    })
}

fn parse_issue_node(n: &Value, repo_full: &str) -> Option<Issue> {
    let id = n.get("databaseId")?.as_i64()?;
    let number = n.get("number")?.as_i64()?;
    let title = n.get("title")?.as_str()?.to_string();
    let body = n.get("body").and_then(|v| v.as_str()).map(|s| s.to_string());
    let author = n
        .pointer("/author/login")
        .and_then(|v| v.as_str())
        .unwrap_or("ghost")
        .to_string();
    let updated_at = n.get("updatedAt").and_then(parse_dt);
    let comments_count = n
        .pointer("/comments/totalCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let labels = n
        .pointer("/labels/nodes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|l| l.get("name").and_then(|x| x.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let state = n
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("OPEN")
        .to_lowercase();
    Some(Issue {
        id,
        repo_id: 0,
        repo_full_name: repo_full.to_string(),
        number,
        title,
        author,
        state,
        labels,
        comments_count,
        updated_at,
        body,
    })
}

#[allow(dead_code)]
fn unused_error_path() -> Error {
    Error::Other("unused".into())
}

fn parse_release_node(n: &Value, repo_id: i64, repo_full: &str) -> Option<ReleaseEntry> {
    let external_id = n.get("id").and_then(|v| v.as_str())?.to_string();
    let title = n.get("name").and_then(|v| v.as_str()).map(|s| s.to_string());
    let tag = n
        .get("tagName")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let body = n
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let published_at = n
        .get("publishedAt")
        .and_then(parse_dt)
        .or_else(|| n.get("createdAt").and_then(parse_dt));
    let url = n
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let is_pre = n
        .get("isPrerelease")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Some(ReleaseEntry {
        repo_id,
        repo_full_name: repo_full.to_string(),
        kind: ReleaseKind::GhRelease,
        version: tag,
        title,
        body,
        published_at,
        url,
        external_id,
        is_prerelease: is_pre,
    })
}

fn parse_tag_node(n: &Value, repo_full: &str) -> Option<ReleaseEntry> {
    let tag_name = n.get("name")?.as_str()?.to_string();
    // target may be a Tag (annotated) or directly a Commit
    let dt = n
        .pointer("/target/tagger/date")
        .and_then(parse_dt)
        .or_else(|| n.pointer("/target/target/committedDate").and_then(parse_dt))
        .or_else(|| n.pointer("/target/committedDate").and_then(parse_dt));
    let oid = n
        .pointer("/target/target/oid")
        .and_then(|v| v.as_str())
        .or_else(|| n.pointer("/target/oid").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    let url = format!("https://github.com/{}/releases/tag/{}", repo_full, tag_name);
    Some(ReleaseEntry {
        repo_id: 0,
        repo_full_name: repo_full.to_string(),
        kind: ReleaseKind::GitTag,
        version: Some(tag_name.clone()),
        title: Some(tag_name.clone()),
        body: String::new(),
        published_at: dt,
        url,
        external_id: if oid.is_empty() { tag_name } else { oid },
        is_prerelease: false,
    })
}

fn parse_commit_node(n: &Value, repo_full: &str) -> Option<ReleaseEntry> {
    let oid = n.get("oid")?.as_str()?.to_string();
    let abbrev = n
        .get("abbreviatedOid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let headline = n
        .get("messageHeadline")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let body = n
        .get("messageBody")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let dt = n.get("committedDate").and_then(parse_dt);
    let url = n
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("https://github.com/{}/commit/{}", repo_full, oid));
    Some(ReleaseEntry {
        repo_id: 0,
        repo_full_name: repo_full.to_string(),
        kind: ReleaseKind::Commit,
        version: Some(abbrev),
        title: Some(headline),
        body,
        published_at: dt,
        url,
        external_id: oid,
        is_prerelease: false,
    })
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    const TBL: &[u8; 256] = &{
        let mut t = [0xFFu8; 256];
        let mut i = 0u8;
        while i < 26 {
            t[(b'A' + i) as usize] = i;
            t[(b'a' + i) as usize] = 26 + i;
            i += 1;
        }
        let mut j = 0u8;
        while j < 10 {
            t[(b'0' + j) as usize] = 52 + j;
            j += 1;
        }
        t[b'+' as usize] = 62;
        t[b'/' as usize] = 63;
        t[b'=' as usize] = 0;
        t
    };
    let bytes = s.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let a = TBL[bytes[i] as usize];
        let b = TBL[bytes[i + 1] as usize];
        let c = TBL[bytes[i + 2] as usize];
        let d = TBL[bytes[i + 3] as usize];
        if a == 0xFF || b == 0xFF || c == 0xFF || d == 0xFF {
            return None;
        }
        let n = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6) | (d as u32);
        out.push(((n >> 16) & 0xFF) as u8);
        if bytes[i + 2] != b'=' {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if bytes[i + 3] != b'=' {
            out.push((n & 0xFF) as u8);
        }
        i += 4;
    }
    Some(out)
}
