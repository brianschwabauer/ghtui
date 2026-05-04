use crate::app::{App, RepoView};
use crate::error::Result;
use crate::sync::SyncRequest;

pub fn commands() -> &'static [&'static str] {
    &[
        "refresh",
        "force-refresh",
        "switch-prs",
        "switch-issues",
        "switch-readme",
        "open-in-browser",
        "yank-url",
        "new-tab",
        "close-tab",
        "help",
        "quit",
    ]
}

pub async fn execute(app: &mut App) -> Result<()> {
    let q = app.palette_query.to_lowercase();
    let cmds = commands();
    let filtered: Vec<&'static str> = cmds
        .iter()
        .copied()
        .filter(|c| q.is_empty() || c.to_lowercase().contains(&q))
        .collect();
    let Some(cmd) = filtered.get(app.palette_idx).copied() else {
        return Ok(());
    };
    match cmd {
        "refresh" => {
            app.request_view_data().await?;
        }
        "force-refresh" => {
            let _ = app.sync_tx.send(SyncRequest::RefreshRepos).await;
            app.request_view_data().await?;
        }
        "switch-prs" => {
            app.tab_mut().view = RepoView::Prs;
            app.refresh_current_view().await?;
        }
        "switch-issues" => {
            app.tab_mut().view = RepoView::Issues;
            app.refresh_current_view().await?;
            app.request_view_data().await?;
        }
        "switch-readme" => {
            app.tab_mut().view = RepoView::Readme;
            app.refresh_current_view().await?;
            app.request_view_data().await?;
        }
        "open-in-browser" => {
            if let Some(u) = url_for_focus(app) {
                let _ = open::that(&u);
                app.flash(&format!("opened {}", u));
            }
        }
        "yank-url" => {
            if let Some(u) = url_for_focus(app) {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_text(u.clone());
                    app.flash(&format!("yanked {}", u));
                }
            }
        }
        "new-tab" => {
            let mut tab = crate::app::Tab::new();
            tab.repos = app.cache.list_repos().await?;
            app.tabs.push(tab);
            app.active_tab = app.tabs.len() - 1;
        }
        "close-tab" => {
            if app.tabs.len() > 1 {
                app.tabs.remove(app.active_tab);
                if app.active_tab >= app.tabs.len() {
                    app.active_tab = app.tabs.len() - 1;
                }
            } else {
                app.should_quit = true;
            }
        }
        "help" => app.overlay = crate::app::Overlay::Help,
        "quit" => app.should_quit = true,
        _ => {}
    }
    Ok(())
}

fn url_for_focus(app: &App) -> Option<String> {
    if let Some(d) = &app.tab().detail {
        if let Some(pr) = &d.pr {
            return Some(pr.html_url());
        }
        if let Some(is) = &d.issue {
            return Some(is.html_url());
        }
    }
    match app.tab().pane {
        crate::app::Pane::Repos => app.tab().current_repo().map(|r| r.html_url()),
        crate::app::Pane::Middle => {
            if app.tab().is_feed_view() {
                return app
                    .tab()
                    .feed
                    .get(app.tab().feed_idx)
                    .map(|e| e.url.clone())
                    .filter(|u| !u.is_empty());
            }
            match app.tab().view {
                RepoView::Prs => app.tab().current_pr().map(|p| p.html_url()),
                RepoView::Issues => app.tab().current_issue().map(|i| i.html_url()),
                RepoView::Releases => app
                    .tab()
                    .current_release()
                    .map(|e| e.url.clone())
                    .filter(|u| !u.is_empty()),
                RepoView::Readme => app.tab().current_repo().map(|r| r.html_url()),
            }
        }
    }
}
