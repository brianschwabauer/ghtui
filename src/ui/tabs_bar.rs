use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::app::App;
use crate::theme::MOCHA;

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let mut spans: Vec<Span> = Vec::new();
    for (i, _tab) in app.tabs.iter().enumerate() {
        let is_active = i == app.active_tab;
        let label = format!(" {} ", i + 1);
        let style = if is_active {
            Style::default().bg(MOCHA.surface1).fg(MOCHA.text)
        } else {
            Style::default().fg(MOCHA.overlay1)
        };
        spans.push(Span::styled(label, style));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled("[t] new", MOCHA.dim()));
    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(MOCHA.crust)),
        area,
    );
}
