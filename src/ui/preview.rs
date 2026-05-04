use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, Pane, RepoView};
use crate::theme::MOCHA;
use crate::ui::markdown;

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(false))
        .title(" Preview ")
        .title_style(MOCHA.title());
    let inner = block.inner(area);
    f.render_widget(block, area);

    if app.tab().is_feed_view() {
        render_release_preview(f, app, inner, true);
        return;
    }
    if app.tab().pane == Pane::Repos {
        render_repo_preview(f, app, inner);
        return;
    }
    match app.tab().view {
        RepoView::Prs => {
            if app.current_visible_pr().is_some() {
                render_pr_preview(f, app, inner);
            } else {
                render_repo_preview(f, app, inner);
            }
        }
        RepoView::Issues => {
            if app.current_visible_issue().is_some() {
                render_issue_preview(f, app, inner);
            } else {
                render_repo_preview(f, app, inner);
            }
        }
        RepoView::Releases => render_release_preview(f, app, inner, false),
        RepoView::Readme => render_readme_preview(f, app, inner),
    }
}

fn render_release_preview(f: &mut Frame, app: &App, area: Rect, feed: bool) {
    let entry = if feed {
        app.tab().feed.get(app.tab().feed_idx)
    } else {
        app.tab().releases.get(app.tab().release_idx)
    };
    let Some(e) = entry else {
        f.render_widget(Paragraph::new("").style(MOCHA.dim()), area);
        return;
    };
    let mut lines = Vec::<Line>::new();
    if feed {
        lines.push(Line::from(Span::styled(
            e.repo_full_name.clone(),
            Style::default().fg(MOCHA.lavender),
        )));
    }
    let label = e
        .title
        .clone()
        .or_else(|| e.version.clone())
        .unwrap_or_else(|| "—".into());
    lines.push(Line::from(Span::styled(
        label,
        Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD),
    )));
    if let Some(v) = &e.version {
        if e.title.as_deref() != Some(v.as_str()) {
            lines.push(Line::from(Span::styled(v.clone(), MOCHA.muted())));
        }
    }
    lines.push(Line::from(Span::styled(
        crate::ui::middle::relative_time(e.published_at),
        MOCHA.dim(),
    )));
    if e.is_prerelease {
        lines.push(Line::from(Span::styled(
            "pre-release",
            Style::default().fg(MOCHA.peach),
        )));
    }
    if !e.body.trim().is_empty() {
        lines.push(Line::from(""));
        for ml in markdown::render(&e.body) {
            lines.push(ml);
        }
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn render_repo_preview(f: &mut Frame, app: &App, area: Rect) {
    if app.tab().is_all_view() {
        let body = format!(
            "open PRs across all active repos\n\n{} repos\n{} open PRs total",
            app.tab().repos.len(),
            app.tab().repos.iter().map(|r| r.open_pr_count).sum::<i64>(),
        );
        f.render_widget(Paragraph::new(body).style(MOCHA.fg()).wrap(Wrap { trim: false }), area);
        return;
    }
    let Some(r) = app.tab().current_repo() else {
        f.render_widget(Paragraph::new("").style(MOCHA.dim()), area);
        return;
    };
    let mut lines = Vec::<Line>::new();
    lines.push(Line::from(Span::styled(
        r.full_name(),
        Style::default().fg(MOCHA.lavender).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(Span::styled(
        format!("default: {}", r.default_branch),
        MOCHA.dim(),
    )));
    if r.is_private {
        lines.push(Line::from(Span::styled("private", MOCHA.dim())));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("open PRs:    ", MOCHA.muted()),
        Span::styled(format!("{}", r.open_pr_count), MOCHA.fg()),
    ]));
    lines.push(Line::from(vec![
        Span::styled("open issues: ", MOCHA.muted()),
        Span::styled(format!("{}", r.open_issue_count), MOCHA.fg()),
    ]));
    lines.push(Line::from(vec![
        Span::styled("last push:   ", MOCHA.muted()),
        Span::styled(crate::ui::middle::relative_time(r.pushed_at), MOCHA.fg()),
    ]));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn render_pr_preview(f: &mut Frame, app: &App, area: Rect) {
    let Some(pr) = app.current_visible_pr() else {
        f.render_widget(Paragraph::new("").style(MOCHA.dim()), area);
        return;
    };
    let mut lines = Vec::<Line>::new();
    lines.push(Line::from(vec![
        Span::styled(format!("#{} ", pr.number), MOCHA.dim()),
        Span::styled(
            pr.title.clone(),
            Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        format!("{} → {}", pr.head_ref, pr.base_ref),
        MOCHA.muted(),
    )));
    lines.push(Line::from(""));
    let mut stats = Vec::<Span>::new();
    if let (Some(a), Some(d)) = (pr.additions, pr.deletions) {
        stats.push(Span::styled(format!("+{}", a), Style::default().fg(MOCHA.green)));
        stats.push(Span::raw(" "));
        stats.push(Span::styled(format!("-{}", d), Style::default().fg(MOCHA.red)));
    }
    if let Some(cf) = pr.changed_files {
        stats.push(Span::raw("  "));
        stats.push(Span::styled(format!("{} files", cf), MOCHA.muted()));
    }
    if !stats.is_empty() {
        lines.push(Line::from(stats));
        lines.push(Line::from(""));
    }
    lines.push(Line::from(vec![
        crate::ui::middle::ci_badge(pr.ci_state),
        Span::raw(" CI  "),
        crate::ui::middle::review_badge(pr.review_state),
        Span::raw(" review"),
    ]));
    lines.push(Line::from(vec![
        Span::styled(format!("{} comments", pr.comments_count), MOCHA.muted()),
    ]));
    if let Some(body) = &pr.body {
        lines.push(Line::from(""));
        for l in body.lines().take(20) {
            lines.push(Line::from(Span::styled(l.to_string(), MOCHA.fg())));
        }
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn render_issue_preview(f: &mut Frame, app: &App, area: Rect) {
    let Some(is) = app.current_visible_issue() else {
        f.render_widget(Paragraph::new("").style(MOCHA.dim()), area);
        return;
    };
    let mut lines = Vec::<Line>::new();
    lines.push(Line::from(vec![
        Span::styled(format!("#{} ", is.number), MOCHA.dim()),
        Span::styled(
            is.title.clone(),
            Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        format!(
            "{} • {} • {} comments",
            is.author,
            crate::ui::middle::relative_time(is.updated_at),
            is.comments_count
        ),
        MOCHA.muted(),
    )));
    if !is.labels.is_empty() {
        lines.push(Line::from(
            is.labels
                .iter()
                .map(|l| Span::styled(format!("[{}] ", l), Style::default().fg(MOCHA.lavender)))
                .collect::<Vec<_>>(),
        ));
    }
    if let Some(body) = &is.body {
        lines.push(Line::from(""));
        for l in body.lines().take(20) {
            lines.push(Line::from(Span::styled(l.to_string(), MOCHA.fg())));
        }
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn render_readme_preview(f: &mut Frame, app: &App, area: Rect) {
    let Some(r) = app.tab().current_repo() else {
        f.render_widget(Paragraph::new("").style(MOCHA.dim()), area);
        return;
    };
    let p = Paragraph::new(format!(
        "README of {}\n\n(viewing in middle pane)",
        r.full_name()
    ))
    .style(MOCHA.muted())
    .wrap(Wrap { trim: false });
    f.render_widget(p, area);
}
