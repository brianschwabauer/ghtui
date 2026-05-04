use std::sync::Arc;

use chrono::{DateTime, Utc};
use octocrab::Octocrab;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::models::{CiState, Comment, Issue, PullRequest, Repo, ReviewState, Section};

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
}

impl Github {
    pub async fn new(token: &str) -> Result<Self> {
        let octo = Octocrab::builder()
            .personal_token(token.to_string())
            .build()?;
        let viewer = octo.current().user().await?.login;
        Ok(Github { octo: Arc::new(octo), viewer })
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
                        databaseId name owner { login } isPrivate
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
                        databaseId name owner { login } isPrivate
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

    pub async fn get_readme(&self, owner: &str, name: &str) -> Result<String> {
        match self.octo.repos(owner, name).get_readme().send().await {
            Ok(content) => {
                if let Some(decoded) = content.decoded_content() {
                    Ok(decoded)
                } else {
                    Ok(String::new())
                }
            }
            Err(_) => Ok(String::new()),
        }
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

fn parse_repo_node(n: &Value, viewer: &str, starred: bool) -> Option<Repo> {
    let id = n.get("databaseId")?.as_i64()?;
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
        section,
        pushed_at,
        updated_at,
        last_activity_at,
        open_pr_count,
        open_issue_count,
        score,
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
