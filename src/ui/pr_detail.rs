use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

use crate::app::App;
use crate::models::{Comment, Issue, PullRequest, ReleaseEntry, ReleaseKind};
use crate::theme::MOCHA;
use crate::ui::markdown;

pub fn render_pr(
    f: &mut Frame,
    app: &App,
    area: Rect,
    pr: &PullRequest,
    comments: &[Comment],
    comments_loaded: bool,
) {
    let mut lines: Vec<Line> = Vec::new();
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
    lines.push(Line::from(vec![
        Span::styled(pr.author.clone(), Style::default().fg(MOCHA.subtext0)),
        Span::raw(" • "),
        Span::styled(crate::ui::middle::relative_time(pr.updated_at), MOCHA.dim()),
        Span::raw(" • "),
        crate::ui::middle::ci_badge(pr.ci_state),
        Span::raw(" "),
        crate::ui::middle::review_badge(pr.review_state),
    ]));
    if let Some(m) = &pr.mergeable {
        let style = match m.as_str() {
            "MERGEABLE" => Style::default().fg(MOCHA.green),
            "CONFLICTING" => Style::default().fg(MOCHA.red),
            _ => MOCHA.muted(),
        };
        lines.push(Line::from(Span::styled(format!("mergeable: {}", m.to_lowercase()), style)));
    }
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
    }
    lines.push(Line::from(""));

    if let Some(body) = pr.body.as_ref().filter(|b| !b.trim().is_empty()) {
        lines.extend(markdown::render(body));
    } else {
        lines.push(Line::from(Span::styled("(no description)", MOCHA.dim())));
    }

    append_comments(&mut lines, comments, comments_loaded);

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(pr_action_hint(pr), MOCHA.dim())));

    let (scroll, max) = clamp_scroll(app.tab().detail_scroll, &lines, area.width, area.height);
    app.tab().detail_max_scroll.set(max);
    let p = Paragraph::new(lines)
        .style(Style::default().fg(MOCHA.text).bg(MOCHA.mantle))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    f.render_widget(p, area);
}

fn pr_action_hint(pr: &PullRequest) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if crate::app::is_open(&pr.state) {
        parts.extend([
            "[m] merge",
            "[a] approve",
            "[A] request changes",
            "[c] comment",
            "[d] inline diff",
            "[r] rename",
            "[D] close",
        ]);
    } else if crate::app::is_closed_not_merged(&pr.state) {
        parts.extend([
            "[U] reopen",
            "[c] comment",
            "[d] inline diff",
            "[r] rename",
        ]);
    } else {
        parts.extend(["[c] comment", "[d] inline diff"]);
    }
    parts.extend(["[o] open", "[y] yank"]);
    parts.join("   ")
}

fn issue_action_hint(is: &Issue) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if crate::app::is_open(&is.state) {
        parts.extend(["[c] comment", "[r] rename", "[D] close"]);
    } else {
        parts.extend(["[U] reopen", "[c] comment", "[r] rename"]);
    }
    parts.extend(["[o] open", "[y] yank"]);
    parts.join("   ")
}

pub fn render_issue(
    f: &mut Frame,
    app: &App,
    area: Rect,
    is: &Issue,
    comments: &[Comment],
    comments_loaded: bool,
) {
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(format!("#{} ", is.number), MOCHA.dim()),
        Span::styled(
            is.title.clone(),
            Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(vec![
        Span::styled(is.author.clone(), Style::default().fg(MOCHA.subtext0)),
        Span::raw(" • "),
        Span::styled(crate::ui::middle::relative_time(is.updated_at), MOCHA.dim()),
    ]));
    if !is.labels.is_empty() {
        let spans: Vec<Span> = is
            .labels
            .iter()
            .map(|l| Span::styled(format!("[{}] ", l), Style::default().fg(MOCHA.lavender)))
            .collect();
        lines.push(Line::from(spans));
    }
    lines.push(Line::from(""));

    if let Some(body) = is.body.as_ref().filter(|b| !b.trim().is_empty()) {
        lines.extend(markdown::render(body));
    } else {
        lines.push(Line::from(Span::styled("(no description)", MOCHA.dim())));
    }

    append_comments(&mut lines, comments, comments_loaded);

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(issue_action_hint(is), MOCHA.dim())));

    let (scroll, max) = clamp_scroll(app.tab().detail_scroll, &lines, area.width, area.height);
    app.tab().detail_max_scroll.set(max);
    let p = Paragraph::new(lines)
        .style(Style::default().fg(MOCHA.text).bg(MOCHA.mantle))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    f.render_widget(p, area);
}

fn append_comments(lines: &mut Vec<Line<'static>>, comments: &[Comment], loaded: bool) {
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "─── Comments ".to_string() + &"─".repeat(60),
        Style::default().fg(MOCHA.overlay0),
    )));
    if !loaded {
        lines.push(Line::from(Span::styled("Loading comments…", MOCHA.dim())));
        return;
    }
    if comments.is_empty() {
        lines.push(Line::from(Span::styled("(no comments)", MOCHA.dim())));
        return;
    }
    for c in comments {
        lines.push(Line::from(""));
        let header = vec![
            Span::styled(c.author.clone(), Style::default().fg(MOCHA.lavender).add_modifier(Modifier::BOLD)),
            Span::raw("  "),
            Span::styled(crate::ui::middle::relative_time(c.created_at), MOCHA.dim()),
        ];
        lines.push(Line::from(header));
        if c.body.trim().is_empty() {
            lines.push(Line::from(Span::styled("(empty)", MOCHA.dim())));
        } else {
            lines.extend(markdown::render(&c.body));
        }
    }
}

fn clamp_scroll(requested: u16, lines: &[Line], view_width: u16, view_height: u16) -> (u16, u16) {
    let total = wrapped_row_count(lines, view_width);
    let visible = view_height.saturating_sub(1);
    let max = total.saturating_sub(visible);
    (requested.min(max), max)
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

pub fn render_markdown_to_string(md: &str, _width: usize) -> String {
    md.to_string()
}

pub fn render_release(f: &mut Frame, app: &App, area: Rect, e: &ReleaseEntry) {
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        e.repo_full_name.clone(),
        Style::default().fg(MOCHA.lavender),
    )));
    let label = e
        .title
        .clone()
        .or_else(|| e.version.clone())
        .unwrap_or_else(|| "—".into());
    lines.push(Line::from(Span::styled(
        label,
        Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD),
    )));
    let mut meta: Vec<Span> = Vec::new();
    if let Some(v) = &e.version {
        if e.title.as_deref() != Some(v.as_str()) {
            meta.push(Span::styled(v.clone(), MOCHA.muted()));
            meta.push(Span::raw("  •  "));
        }
    }
    let kind_label = match e.kind {
        ReleaseKind::GhRelease => "release",
        ReleaseKind::GitTag => "tag",
        ReleaseKind::Changelog => "changelog",
        ReleaseKind::Commit => "commit",
    };
    meta.push(Span::styled(kind_label, Style::default().fg(MOCHA.overlay1)));
    meta.push(Span::raw("  •  "));
    meta.push(Span::styled(
        crate::ui::middle::relative_time(e.published_at),
        MOCHA.dim(),
    ));
    if e.is_prerelease {
        meta.push(Span::raw("  •  "));
        meta.push(Span::styled("pre-release", Style::default().fg(MOCHA.peach)));
    }
    lines.push(Line::from(meta));
    if !e.url.is_empty() {
        lines.push(Line::from(Span::styled(e.url.clone(), MOCHA.dim())));
    }
    lines.push(Line::from(""));

    if e.body.trim().is_empty() {
        lines.push(Line::from(Span::styled(
            match e.kind {
                ReleaseKind::GitTag => "(tag has no notes)",
                _ => "(no description)",
            },
            MOCHA.dim(),
        )));
    } else {
        lines.extend(markdown::render(&e.body));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "[o] open   [y] yank   [j k] scroll   [q Esc h] back",
        MOCHA.dim(),
    )));

    let (scroll, max) = clamp_scroll(app.tab().detail_scroll, &lines, area.width, area.height);
    app.tab().detail_max_scroll.set(max);
    let p = Paragraph::new(lines)
        .style(Style::default().fg(MOCHA.text).bg(MOCHA.mantle))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    f.render_widget(p, area);
}
