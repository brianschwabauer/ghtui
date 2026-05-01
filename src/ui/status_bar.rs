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
    let right_text = format!(" {}  ", synced);
    let right_spans = vec![
        Span::styled(right_text, MOCHA.dim()),
        Span::styled(icon, Style::default().fg(color)),
    ];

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
