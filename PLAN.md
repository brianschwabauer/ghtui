# ghtui — Plan

A fast, minimal TUI for managing GitHub. Inspired by yazi: column layout, single-letter commands, tabs, instant feel.

## Goals

- **Instant.** Every screen renders from a local cache in <16ms. The network never blocks the UI.
- **Minimal.** Only the features below — nothing more. Resist scope creep.
- **Keyboard-first.** Every action is a single letter. `~` shows the cheatsheet for anything you forget.

## Stack

- **Rust + Ratatui** (same family as yazi). Crossterm for terminal I/O.
- **`octocrab`** for the GitHub REST API; **`graphql_client`** for GraphQL queries (used for batched fetches).
- **`tokio`** for async.
- **`rusqlite`** for the local cache (SQLite, single file at `~/.local/state/ghtui/cache.db`).
- **`serde` / `toml`** for config at `~/.config/ghtui/config.toml`.
- **`tui-input`** for text input fields.
- Distribute as a single static binary via `cargo install ghtui` and a release on GitHub.

## Auth

- Read the token from `gh` CLI: `~/.config/gh/hosts.yml` → `github.com.oauth_token`. No setup screen, no PAT prompts.
- If `gh` isn't authenticated, print a one-line instruction and exit: `run 'gh auth login' first`.
- Fall back to `$GITHUB_TOKEN` env var if `gh` config isn't present.

## Architecture: the cache is the UI

The TUI **only reads from SQLite**. A background sync task **only writes to SQLite**. They never touch each other directly. This is the whole speed story.

### Data flow

1. App starts → opens SQLite → renders whatever's cached. <50ms to first paint.
2. Sync task spawns in the background, refreshes data using ETags, writes to SQLite.
3. UI subscribes to a change channel; re-renders only the affected pane when data arrives.
4. A small status indicator (bottom-right dot) shows: ● synced / ◐ syncing / ○ offline.

### Stale-while-revalidate

- Every screen always shows cached data immediately. Never a spinner on first paint.
- Refreshes happen in the background. If the data changed, the pane redraws.
- `r` triggers an immediate refresh of the current view; `R` bypasses the cache entirely.

### Predictive prefetch

- When the cursor sits on a repo for >150ms, fetch its PRs in the background.
- When the cursor sits on a PR for >150ms, fetch its detail (body, comments, checks).
- By the time the user presses enter, the data is already in the cache.

### GraphQL for batching

- The repo list + PR counts + CI status across all repos = **one** GraphQL query.
- The PR list with reviewers + CI + labels for a repo = **one** GraphQL query.
- Fall back to REST (via octocrab) for actions: merge, approve, comment, create PR.

### Conditional requests

- Store ETag per resource. Refreshes send `If-None-Match`; 304 responses cost zero rate limit.

### SQLite schema (sketch)

```
repos       (id, owner, name, default_branch, pushed_at, updated_at, last_activity_at, starred, score, etag, fetched_at)
pull_requests (id, repo_id, number, title, author, state, draft, ci_state, review_state, head_ref, base_ref, updated_at, etag, fetched_at)
pr_details  (pr_id, body_md, additions, deletions, changed_files, fetched_at)
issues      (id, repo_id, number, title, author, state, labels_json, updated_at, etag, fetched_at)
readmes     (repo_id, content_md, etag, fetched_at)
sync_log    (resource, last_synced_at, last_status)
kv          (key, value)  -- for misc state
```

Indexes on `(repo_id, state)`, `(repo_id, updated_at desc)`, `repos.score desc`.

## Layout

Three columns, yazi-style:

```
┌─ Repos ──────────┬─ Pull Requests ──────────┬─ Preview ──────────────┐
│   ✦ All       7  │  #142 Fix login redirect │ Title: Fix login...    │
│                  │       brian • 2h • ✓     │ +24 −8 in 3 files      │
│ ▸ ACTIVE         │  #141 Bump deps          │                        │
│   ● myapp     3  │       dependabot • 1d ✓  │ ## Description         │
│   ● infra     1  │  #139 New auth flow [D]  │ Adds redirect handler  │
│   ○ docs         │       alice • 3d • ✗     │ for OAuth callback...  │
│                  │                          │                        │
│ ▸ STARRED        │                          │ ✓ build  ✓ test  ✗ lint│
│   tokio-rs/tokio │                          │ 2 reviewers, 4 comments│
└──────────────────┴──────────────────────────┴────────────────────────┘
 [tab1] [tab2 +]                              ⏵ synced 4s ago    ●
```

- **Left pane**: repo list, with `✦ All` pinned at the top, then `ACTIVE`, then `STARRED`.
- **Middle pane**: current view of the selected repo (PRs by default; toggleable to Issues or README).
- **Right pane**: live preview of the highlighted item — no enter required.
- **Bottom bar**: tabs on the left, sync status on the right.

## Views

### Repo list (left pane)

- **`✦ All`** — pinned at top. Selecting it makes the middle pane show all open PRs across active repos, with a `repo` column. Same actions work (merge, approve, etc.).
- **ACTIVE** — repos I push to. Sorted by blended recency score:
  ```
  score = 0.5 * recency(my last push)
        + 0.3 * recency(any PR/issue I'm involved in)
        + 0.2 * recency(default branch updated)
  ```
  Score is computed at sync time and cached.
- **STARRED** — alphabetical.
- Activity dots: ● has open PRs needing my attention, ○ no activity.
- Number on the right = count of open PRs.

### Repo views (middle pane)

Three views, one shortcut to cycle, plus direct keys:

- **PRs** (default) — list of open PRs with author, age, CI badge, draft marker.
- **Issues** — list of open issues with author, age, labels.
- **README** — rendered markdown (use `termimad` or `mdcat`-style rendering).

`Tab` cycles PRs → Issues → README → PRs. `p` / `i` / `R` jump directly.

### PR detail (full-screen overlay)

- Header: title, number, author, branch → branch.
- Body: markdown-rendered description.
- Checks: list of CI checks with pass/fail/pending icons.
- Reviews: who has reviewed and how.
- Comments: chronological thread of issue comments (not inline review comments — those are messy in a TUI; we punt to `o` to open in browser if the user wants them).
- Files: count + names, but no inline diff. `d` opens the diff in `$PAGER` (or `delta` if available).

### "All" view

- Aggregates open PRs across every ACTIVE repo into one list.
- Each row prefixed with `owner/repo`.
- Sorted by updated time desc (most recent action first).
- All PR shortcuts work normally.

## Keybindings

### Global

| Key | Action |
|---|---|
| `j` `k` `↓` `↑` | Navigate up/down |
| `h` `l` `←` `→` | Move pane focus left/right (and back/forward in detail views) |
| `gg` / `G` | Top / bottom of list |
| `/` | Fuzzy search current pane |
| `:` | Command palette |
| `t` | New tab |
| `1`–`9` | Switch to tab N |
| `x` | Close current tab |
| `r` | Refresh current view |
| `R` | Force refresh (bypass cache) |
| `~` | Help overlay (full keybinding cheatsheet) |
| `?` | Same as `~` |
| `q` | Quit |

### Repo list pane

| Key | Action |
|---|---|
| `enter` | Enter repo (move focus to middle pane) |
| `s` | Star / unstar repo |
| `o` | Open repo in browser |
| `cd` | Print local path to `--cd-file` (yazi-style shell integration) |

### Repo views (PRs / Issues / README)

| Key | Action |
|---|---|
| `Tab` | Cycle PRs → Issues → README |
| `p` | Switch to PRs view |
| `i` | Switch to Issues view |
| `R` | Switch to README view |
| `n` | New PR (PRs view only) |
| `enter` | Open PR / Issue detail |
| `o` | Open list page in browser |

### PR detail

| Key | Action |
|---|---|
| `m` | Merge PR |
| `a` | Approve |
| `A` | Request changes |
| `c` | Add comment (opens `$EDITOR`) |
| `d` | Open diff in `$PAGER` (uses `delta` if installed) |
| `o` | Open in browser |
| `y` | Yank PR URL to clipboard |
| `q` `h` `Esc` | Back to list |

### Issue detail

| Key | Action |
|---|---|
| `c` | Comment |
| `o` | Open in browser |
| `y` | Yank URL |
| `C` | Close issue |
| `q` `h` `Esc` | Back |

## Help overlay (`~`)

- Floating panel listing every keybinding, grouped by context (Global, Repos, PRs, etc.).
- Searchable: start typing to filter.
- Shows the **current context first** so e.g. PR-detail keys are at the top when you open it from a PR.
- Closes with `~`, `?`, `Esc`, or `q`.

## Status badges

- **CI**: ✓ green / ✗ red / ◐ yellow (pending) / ` ` blank (no CI). Shown on every PR row and in the preview.
- **Review state**: nothing / `✓` approved / `✗` changes requested / `◯` review requested from me.
- **Draft**: `[D]` suffix after the title.
- **Mergeable**: shown only in the detail view (clean / conflicts / unknown).

## Creating a PR (`n`)

When pressed in a repo's PR view:

1. Detect the local repo path (from cache or `gh repo view --json`).
2. If the local clone exists, read current branch + base branch from `git`.
3. Otherwise prompt for head/base.
4. Inline title input.
5. Body opens in `$EDITOR` (like `git commit`). Pre-fill with commit messages between head and base.
6. Submit, mark draft, or cancel.
7. On success, jump straight into the PR detail view.

## Theme

- **Catppuccin Mocha**, hardcoded. No theme switcher.
- Colors mapped consistently across panes (sapphire = active, peach = warning, red = failure, green = success, mauve = accent).

## Diff viewing

- `d` shells out: `git -C <repo_path> diff <base>...<head> | $PAGER`.
- If `delta` is on `$PATH`, use it: `... | delta`.
- If the repo isn't cloned locally, fall back to `gh pr diff <number>`.

## Tabs

- Each tab is an independent view stack (repo selection + middle-pane view + detail overlay).
- Tabs are global — not scoped to a repo.
- Tab bar shows numbered tabs at the bottom; current is highlighted.

## Config (`~/.config/ghtui/config.toml`)

```toml
# All optional; defaults shown.
editor = "$EDITOR"          # for PR body / comments
pager  = "$PAGER"           # for diffs (delta autodetected)
local_repos_root = "~/Work" # where to look for local clones for `cd` and `d`
prefetch_delay_ms = 150
sync_interval_secs = 60
```

Keybindings are **not** configurable in v1 — keep the surface area small.

## Open questions to resolve before coding

1. **Local repo discovery**: scan `local_repos_root` for `.git` dirs and match by remote URL? Or require the user to map them? → start with auto-scan, cached.
2. **Rendering markdown in the README pane**: `termimad` vs custom. → start with `termimad`.
3. **Issue labels in the list**: how many to show before truncating? → max 3, then `+N`.
4. **What counts as "ACTIVE"?**: repos I've pushed to in the last 90 days? Repos I'm a member of? → push activity in last 90 days, plus any repo where I currently have an open PR.
5. **Rate limit display**: show in the status bar? → only when remaining < 500.

## Non-goals (explicit)

- Inline diff viewing
- Multiple GitHub accounts
- Configurable themes
- Notification integration
- Draft PRs saved locally
- Configurable keybindings
- Code browsing
- Workflow / Actions management
- Releases, wiki, projects, discussions
