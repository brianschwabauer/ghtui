use chrono::{DateTime, Utc};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, PageState, Pane, RepoView};
use crate::models::{CiState, Issue, PullRequest, ReleaseEntry, ReleaseKind, ReviewState};
use crate::theme::MOCHA;
use crate::ui::markdown;

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.tab().pane == Pane::Middle;
    let title = title_for(app);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(focused))
        .title(title)
        .title_style(if focused { MOCHA.focus() } else { MOCHA.title() });
    let inner = block.inner(area);
    f.render_widget(block, area);

    if app.tab().is_feed_view() {
        let loaded = app.tab().feed_loaded;
        render_feed_list(f, app, inner, loaded);
        return;
    }
    if app.tab().is_all_view() {
        let loaded = app.tab().all_prs_loaded;
        render_pr_list(f, app, inner, &app.tab().all_prs, app.tab().pr_idx, true, loaded);
        return;
    }
    let Some(repo) = app.tab().current_repo() else {
        let p = Paragraph::new(Text::from("no repo selected").style(MOCHA.dim()));
        f.render_widget(p, inner);
        return;
    };
    let repo_id = repo.id;

    match app.tab().view {
        RepoView::Prs => {
            let loaded = app.tab().prs_loaded.contains(&repo_id);
            render_pr_list(f, app, inner, &app.tab().prs, app.tab().pr_idx, false, loaded);
        }
        RepoView::Issues => {
            let loaded = app.tab().issues_loaded.contains(&repo_id);
            render_issue_list(f, app, inner, loaded);
        }
        RepoView::Releases => {
            let loaded = app.tab().releases_loaded.contains(&repo_id);
            render_release_list(f, app, inner, loaded);
        }
        RepoView::Readme => {
            let loaded = app.tab().readme_loaded.contains(&repo_id);
            render_readme(f, app, inner, loaded);
        }
    }
}

fn title_for(app: &App) -> String {
    if app.tab().is_feed_view() {
        return " ↯ Feed — Releases ".into();
    }
    if app.tab().is_all_view() {
        return " ✦ All PRs ".into();
    }
    let view = match app.tab().view {
        RepoView::Prs => "Pull Requests",
        RepoView::Issues => "Issues",
        RepoView::Releases => "Releases",
        RepoView::Readme => "README",
    };
    if let Some(r) = app.tab().current_repo() {
        format!(" {} — {} ", r.full_name(), view)
    } else {
        format!(" {} ", view)
    }
}

fn render_pr_list(
    f: &mut Frame,
    app: &App,
    area: Rect,
    prs: &[PullRequest],
    idx: usize,
    show_repo: bool,
    loaded: bool,
) {
    let page = app.current_pr_page();
    let (list_area, hint_area) = split_for_hint(area, page);
    let visible = app.filtered_pr_indices();
    if prs.is_empty() {
        let msg = if loaded {
            if app.show_closed { "no pull requests" } else { "no open pull requests" }
        } else if app.show_closed {
            "Loading all pull requests…"
        } else {
            "Loading open pull requests…"
        };
        f.render_widget(Paragraph::new(Text::from(msg).style(MOCHA.dim())), list_area);
        render_load_more_hint(f, hint_area, page, prs.len());
        return;
    }
    if visible.is_empty() {
        let msg = if app.show_closed { "no matches" } else { "no open pull requests" };
        f.render_widget(
            Paragraph::new(Text::from(msg).style(MOCHA.dim())),
            list_area,
        );
        render_load_more_hint(f, hint_area, page, prs.len());
        return;
    }
    let items: Vec<ListItem> = visible
        .iter()
        .filter_map(|&i| prs.get(i))
        .map(|p| pr_item(p, show_repo))
        .collect();
    let pos = visible.iter().position(|&i| i == idx).unwrap_or(0);
    let mut state = app.tab().pr_list_state.borrow_mut();
    state.select(Some(pos.min(visible.len().saturating_sub(1))));
    let list = List::new(items)
        .highlight_style(MOCHA.selected())
        .highlight_symbol(if app.tab().pane == Pane::Middle { "▎ " } else { "  " });
    f.render_stateful_widget(list, list_area, &mut *state);
    render_load_more_hint(f, hint_area, page, prs.len());
}

fn split_for_hint(area: Rect, page: Option<&PageState>) -> (Rect, Rect) {
    if page.map(|p| p.has_more || p.loading).unwrap_or(false) && area.height >= 2 {
        let [list, hint] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
        (list, hint)
    } else {
        (area, Rect { x: area.x, y: area.y + area.height, width: area.width, height: 0 })
    }
}

fn render_load_more_hint(f: &mut Frame, area: Rect, page: Option<&PageState>, loaded: usize) {
    if area.height == 0 {
        return;
    }
    let Some(p) = page else { return };
    if !p.has_more && !p.loading {
        return;
    }
    let text = if p.loading {
        "  loading more…".to_string()
    } else if p.total > 0 {
        format!("  showing {} of {} — L to load older", loaded, p.total)
    } else {
        "  L to load older".to_string()
    };
    let para = Paragraph::new(Line::from(Span::styled(text, MOCHA.dim())));
    f.render_widget(para, area);
}

fn pr_item(p: &PullRequest, show_repo: bool) -> ListItem<'static> {
    let is_open = p.state.eq_ignore_ascii_case("open");
    let title_style = if is_open {
        Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(MOCHA.overlay1)
    };
    let mut top: Vec<Span> = Vec::new();
    top.push(Span::styled(format!("#{} ", p.number), Style::default().fg(MOCHA.overlay1)));
    top.push(Span::styled(truncate(&p.title, 70), title_style));
    if p.draft {
        top.push(Span::raw(" "));
        top.push(Span::styled("[D]", Style::default().fg(MOCHA.overlay1)));
    }
    if !is_open {
        let (label, color) = if p.state.eq_ignore_ascii_case("merged") {
            (" [merged] ", MOCHA.mauve)
        } else {
            (" [closed] ", MOCHA.red)
        };
        top.push(Span::styled(label, Style::default().fg(color)));
    }

    let mut meta: Vec<Span> = Vec::new();
    if show_repo {
        meta.push(Span::styled(
            p.repo_full_name.clone(),
            Style::default().fg(MOCHA.lavender),
        ));
        meta.push(Span::raw("  "));
    }
    meta.push(Span::styled(p.author.clone(), Style::default().fg(MOCHA.subtext0)));
    meta.push(Span::raw(" • "));
    meta.push(Span::styled(relative_time(p.updated_at), MOCHA.dim()));
    meta.push(Span::raw(" "));
    meta.push(ci_badge(p.ci_state));
    meta.push(Span::raw(" "));
    meta.push(review_badge(p.review_state));

    ListItem::new(vec![Line::from(top), Line::from(meta)])
}

pub fn ci_badge(s: CiState) -> Span<'static> {
    let style = match s {
        CiState::Success => Style::default().fg(MOCHA.green),
        CiState::Failure => Style::default().fg(MOCHA.red),
        CiState::Pending => Style::default().fg(MOCHA.yellow),
        CiState::None => Style::default().fg(MOCHA.overlay0),
    };
    Span::styled(s.icon(), style)
}

pub fn review_badge(s: ReviewState) -> Span<'static> {
    let style = match s {
        ReviewState::Approved => Style::default().fg(MOCHA.green),
        ReviewState::ChangesRequested => Style::default().fg(MOCHA.red),
        ReviewState::ReviewRequested => Style::default().fg(MOCHA.peach),
        ReviewState::Commented => Style::default().fg(MOCHA.subtext0),
        ReviewState::None => Style::default().fg(MOCHA.overlay0),
    };
    Span::styled(s.icon(), style)
}

fn render_issue_list(f: &mut Frame, app: &App, area: Rect, loaded: bool) {
    let issues = &app.tab().issues;
    let page = app.current_issue_page();
    let (list_area, hint_area) = split_for_hint(area, page);
    let visible = app.filtered_issue_indices();
    if issues.is_empty() {
        let msg = if loaded {
            if app.show_closed { "no issues" } else { "no open issues" }
        } else if app.show_closed {
            "Loading all issues…"
        } else {
            "Loading open issues…"
        };
        f.render_widget(Paragraph::new(Text::from(msg).style(MOCHA.dim())), list_area);
        render_load_more_hint(f, hint_area, page, issues.len());
        return;
    }
    if visible.is_empty() {
        let msg = if app.show_closed { "no matches" } else { "no open issues" };
        f.render_widget(
            Paragraph::new(Text::from(msg).style(MOCHA.dim())),
            list_area,
        );
        render_load_more_hint(f, hint_area, page, issues.len());
        return;
    }
    let items: Vec<ListItem> = visible
        .iter()
        .filter_map(|&i| issues.get(i))
        .map(issue_item)
        .collect();
    let pos = visible.iter().position(|&i| i == app.tab().issue_idx).unwrap_or(0);
    let mut state = app.tab().issue_list_state.borrow_mut();
    state.select(Some(pos.min(visible.len().saturating_sub(1))));
    let list = List::new(items)
        .highlight_style(MOCHA.selected())
        .highlight_symbol(if app.tab().pane == Pane::Middle { "▎ " } else { "  " });
    f.render_stateful_widget(list, list_area, &mut *state);
    render_load_more_hint(f, hint_area, page, issues.len());
}

fn issue_item(i: &Issue) -> ListItem<'static> {
    let is_open = i.state.eq_ignore_ascii_case("open");
    let title_style = if is_open {
        Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(MOCHA.overlay1)
    };
    let mut top: Vec<Span> = vec![
        Span::styled(format!("#{} ", i.number), Style::default().fg(MOCHA.overlay1)),
        Span::styled(truncate(&i.title, 70), title_style),
    ];
    if !is_open {
        top.push(Span::styled(
            " [closed] ",
            Style::default().fg(MOCHA.red),
        ));
    }
    let mut shown = 0;
    for label in &i.labels {
        if shown >= 3 {
            top.push(Span::styled(format!(" +{}", i.labels.len() - shown), MOCHA.dim()));
            break;
        }
        top.push(Span::raw(" "));
        top.push(Span::styled(
            format!("[{}]", label),
            Style::default().fg(MOCHA.lavender),
        ));
        shown += 1;
    }
    let meta = vec![
        Span::styled(i.author.clone(), Style::default().fg(MOCHA.subtext0)),
        Span::raw(" • "),
        Span::styled(relative_time(i.updated_at), MOCHA.dim()),
        Span::raw(" • "),
        Span::styled(format!("{} comments", i.comments_count), MOCHA.dim()),
    ];
    ListItem::new(vec![Line::from(top), Line::from(meta)])
}

fn render_readme(f: &mut Frame, app: &App, area: Rect, loaded: bool) {
    if app.tab().readme.trim().is_empty() {
        let msg = if loaded {
            "no README found"
        } else {
            "Loading README…"
        };
        f.render_widget(
            Paragraph::new(Text::from(msg).style(MOCHA.dim())),
            area,
        );
        return;
    }
    let lines = markdown::render(&app.tab().readme);
    let total = wrapped_row_count(&lines, area.width);
    let visible = area.height.saturating_sub(1);
    let max_scroll = total.saturating_sub(visible);
    app.tab().readme_max_scroll.set(max_scroll);
    let scroll = app.tab().readme_scroll.min(max_scroll);
    let p = Paragraph::new(lines)
        .style(MOCHA.fg())
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    f.render_widget(p, area);
}

fn wrapped_row_count(lines: &[Line], width: u16) -> u16 {
    let w = width.max(1) as u32;
    let mut total: u32 = 0;
    for line in lines {
        let chars: u32 = line
            .spans
            .iter()
            .map(|s| s.content.chars().count() as u32)
            .sum();
        let rows = if chars == 0 { 1 } else { (chars + w - 1) / w };
        total = total.saturating_add(rows);
    }
    total.min(u16::MAX as u32) as u16
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max - 1).collect();
    format!("{}…", cut)
}

fn render_release_list(f: &mut Frame, app: &App, area: Rect, loaded: bool) {
    let entries = &app.tab().releases;
    if entries.is_empty() {
        let msg = if loaded {
            let source = app
                .tab()
                .current_repo()
                .map(|r| r.release_source)
                .unwrap_or(crate::models::ReleaseSource::Unknown);
            match source {
                crate::models::ReleaseSource::None => "no releases, tags, or changelog",
                _ => "no releases yet",
            }
        } else {
            "Loading releases…"
        };
        f.render_widget(Paragraph::new(Text::from(msg).style(MOCHA.dim())), area);
        return;
    }
    let idx = app.tab().release_idx.min(entries.len() - 1);
    let items: Vec<ListItem> = entries.iter().map(|e| release_item(e, false)).collect();
    let mut state = app.tab().release_list_state.borrow_mut();
    state.select(Some(idx));
    let list = List::new(items)
        .highlight_style(MOCHA.selected())
        .highlight_symbol(if app.tab().pane == Pane::Middle { "▎ " } else { "  " });
    f.render_stateful_widget(list, area, &mut *state);
}

fn render_feed_list(f: &mut Frame, app: &App, area: Rect, loaded: bool) {
    let entries = &app.tab().feed;
    if entries.is_empty() {
        let msg = if loaded {
            "no recent activity across your repos"
        } else {
            "Loading feed…"
        };
        f.render_widget(Paragraph::new(Text::from(msg).style(MOCHA.dim())), area);
        return;
    }
    let idx = app.tab().feed_idx.min(entries.len() - 1);
    let items: Vec<ListItem> = entries.iter().map(|e| release_item(e, true)).collect();
    let mut state = app.tab().feed_list_state.borrow_mut();
    state.select(Some(idx));
    let list = List::new(items)
        .highlight_style(MOCHA.selected())
        .highlight_symbol(if app.tab().pane == Pane::Middle { "▎ " } else { "  " });
    f.render_stateful_widget(list, area, &mut *state);
}

fn release_item(e: &ReleaseEntry, show_repo: bool) -> ListItem<'static> {
    let mut top: Vec<Span> = Vec::new();
    if show_repo {
        top.push(Span::styled(
            e.repo_full_name.clone(),
            Style::default().fg(MOCHA.lavender),
        ));
        top.push(Span::raw("  "));
    }

    // Commits show "abbrev — headline"; everything else shows the version
    // (release tag) as the primary label.
    if matches!(e.kind, ReleaseKind::Commit) {
        if let Some(v) = &e.version {
            top.push(Span::styled(
                v.clone(),
                Style::default().fg(MOCHA.peach),
            ));
            top.push(Span::raw("  "));
        }
        let headline = e
            .title
            .clone()
            .unwrap_or_else(|| "(no message)".into());
        top.push(Span::styled(
            truncate(&headline, 70),
            Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD),
        ));
    } else {
        let label = e
            .version
            .clone()
            .or_else(|| e.title.clone())
            .unwrap_or_else(|| "—".into());
        top.push(Span::styled(
            truncate(&label, 40),
            Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD),
        ));
        if e.is_prerelease {
            top.push(Span::raw(" "));
            top.push(Span::styled("[pre]", Style::default().fg(MOCHA.peach)));
        }
        if let (Some(v), Some(t)) = (&e.version, &e.title) {
            if t != v && !t.contains(v.as_str()) {
                top.push(Span::raw("  "));
                top.push(Span::styled(
                    truncate(t, 50),
                    Style::default().fg(MOCHA.subtext0),
                ));
            }
        }
    }

    let kind_label = match e.kind {
        ReleaseKind::GhRelease => "release",
        ReleaseKind::GitTag => "tag",
        ReleaseKind::Changelog => "changelog",
        ReleaseKind::Commit => "commit",
    };
    let meta = vec![
        Span::styled(relative_time(e.published_at), MOCHA.dim()),
        Span::raw("  "),
        Span::styled(kind_label, Style::default().fg(MOCHA.overlay1)),
    ];
    ListItem::new(vec![Line::from(top), Line::from(meta)])
}

pub fn relative_time(d: Option<DateTime<Utc>>) -> String {
    let Some(d) = d else { return "—".into() };
    let now = Utc::now();
    let secs = (now - d).num_seconds().max(0);
    if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        format!("{}h", secs / 3600)
    } else if secs < 30 * 86400 {
        format!("{}d", secs / 86400)
    } else if secs < 365 * 86400 {
        format!("{}mo", secs / (30 * 86400))
    } else {
        format!("{}y", secs / (365 * 86400))
    }
}
