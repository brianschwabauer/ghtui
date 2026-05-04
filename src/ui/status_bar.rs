use std::time::Duration;

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::app::App;
use crate::models::SyncStatus;
use crate::theme::MOCHA;

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let mut left: Vec<Span> = Vec::new();
    if let Some((msg, t)) = &app.status_message {
        if t.elapsed() < Duration::from_secs(4) {
            left.push(Span::styled(msg.clone(), Style::default().fg(MOCHA.green)));
        }
    }
    if left.is_empty() {
        left.push(Span::styled(
            "[?] help   [/] search   [:] commands   [t] new tab   [q] quit",
            MOCHA.dim(),
        ));
    }

    let (icon, color) = match app.sync_status {
        SyncStatus::Idle => ("●", MOCHA.green),
        SyncStatus::Syncing => ("◐", MOCHA.peach),
        SyncStatus::Offline => ("○", MOCHA.overlay1),
        SyncStatus::Error => ("●", MOCHA.red),
    };
    let synced = match app.last_synced {
        Some(t) => format!(
            "synced {} ago",
            crate::ui::middle::relative_time(Some(t))
        ),
        None => "not synced".into(),
    };

    // Surface API rate-limit pressure only when the long-window buckets
    // (graphql, core) are below 500 — at that point the user might run
    // out before their next reset. The search bucket is deliberately
    // excluded; its 30/minute cap means 30 is the healthy ceiling, not a
    // near-empty state.
    let rate_warning = app.gh.rate_limit().and_then(|rl| {
        let remaining = rl.warn_remaining();
        if remaining >= 500 { return None; }
        let mins = (rl.warn_reset_at() - chrono::Utc::now()).num_minutes().max(0);
        Some((remaining, format!("api: {} left, resets in {}m", remaining, mins)))
    });

    let mut right_spans: Vec<Span> = Vec::new();
    if let Some((remaining, msg)) = rate_warning {
        let warn_color = if remaining < 100 { MOCHA.red } else { MOCHA.peach };
        right_spans.push(Span::styled(format!(" {}  ", msg), Style::default().fg(warn_color)));
    }
    let right_text = format!(" {}  ", synced);
    right_spans.push(Span::styled(right_text, MOCHA.dim()));
    right_spans.push(Span::styled(icon, Style::default().fg(color)));

    let total = area.width as usize;
    let left_str: String = left.iter().map(|s| s.content.as_ref()).collect();
    let right_str: String = right_spans.iter().map(|s| s.content.as_ref()).collect();
    let pad = total
        .saturating_sub(left_str.chars().count())
        .saturating_sub(right_str.chars().count());

    let mut full = left;
    full.push(Span::raw(" ".repeat(pad)));
    full.extend(right_spans);

    f.render_widget(
        Paragraph::new(Line::from(full)).style(Style::default().bg(MOCHA.crust)),
        area,
    );
}
