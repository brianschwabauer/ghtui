use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, ConfirmKind, InputKind};
use crate::theme::MOCHA;
use crate::ui::centered;
use crate::ui::help::GROUPS;

pub fn render_help(f: &mut Frame, app: &App, area: Rect) {
    let popup = centered(area, 70, 80);
    f.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(true))
        .title(" ~ Keymap ")
        .title_style(MOCHA.title())
        .style(Style::default().bg(MOCHA.mantle));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(3)])
        .split(inner);

    let filter = if app.help_filter.is_empty() {
        Line::from(Span::styled(
            "  type to filter · ↑↓ PgUp/PgDn scroll · Esc to close",
            MOCHA.dim(),
        ))
    } else {
        Line::from(vec![
            Span::styled("  /", MOCHA.muted()),
            Span::styled(
                app.help_filter.clone(),
                Style::default().fg(MOCHA.peach).add_modifier(Modifier::BOLD),
            ),
        ])
    };
    f.render_widget(Paragraph::new(filter), split[0]);

    let q = app.help_filter.to_lowercase();
    let mut lines: Vec<Line> = Vec::new();
    for group in GROUPS {
        let mut group_lines: Vec<Line> = Vec::new();
        for (k, desc) in group.items {
            if q.is_empty() || k.to_lowercase().contains(&q) || desc.to_lowercase().contains(&q) {
                group_lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(format!("{:<14}", k), Style::default().fg(MOCHA.peach)),
                    Span::raw(" "),
                    Span::styled(desc.to_string(), MOCHA.fg()),
                ]));
            }
        }
        if !group_lines.is_empty() {
            lines.push(Line::from(Span::styled(
                format!(" {}", group.title),
                Style::default().fg(MOCHA.lavender).add_modifier(Modifier::BOLD),
            )));
            lines.extend(group_lines);
            lines.push(Line::from(""));
        }
    }

    let total = lines.len() as u16;
    let visible = split[1].height.saturating_sub(1);
    let max_scroll = total.saturating_sub(visible);
    app.help_max_scroll.set(max_scroll);
    let scroll = app.help_scroll.min(max_scroll);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        split[1],
    );
}

pub fn render_palette(f: &mut Frame, app: &App, area: Rect) {
    let popup = centered(area, 60, 50);
    f.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(true))
        .title(" : Command palette ")
        .title_style(MOCHA.title())
        .style(Style::default().bg(MOCHA.mantle));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(3)])
        .split(inner);

    let prompt = Line::from(vec![
        Span::styled("  : ", MOCHA.muted()),
        Span::styled(
            app.palette_query.clone(),
            Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled("█", Style::default().fg(MOCHA.peach)),
    ]);
    f.render_widget(Paragraph::new(prompt), split[0]);

    let cmds = crate::ui::palette::commands();
    let q = app.palette_query.to_lowercase();
    let filtered: Vec<&'static str> = cmds
        .iter()
        .copied()
        .filter(|c| q.is_empty() || c.to_lowercase().contains(&q))
        .collect();
    let items: Vec<ListItem> = filtered
        .iter()
        .map(|c| ListItem::new(Line::from(Span::styled(format!("  {}", c), MOCHA.fg()))))
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.palette_idx.min(filtered.len().saturating_sub(1))));
    let list = List::new(items).highlight_style(MOCHA.selected());
    f.render_stateful_widget(list, split[1], &mut state);
}

pub fn render_search(f: &mut Frame, app: &App, area: Rect) {
    let h: u16 = 3;
    let bar = Rect {
        x: area.x,
        y: area.y + area.height.saturating_sub(h),
        width: area.width,
        height: h,
    };
    f.render_widget(Clear, bar);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(true))
        .title(" filter ")
        .title_style(MOCHA.title())
        .style(Style::default().bg(MOCHA.mantle));
    let inner = block.inner(bar);
    f.render_widget(block, bar);
    let prompt = Line::from(vec![
        Span::styled("  / ", MOCHA.muted()),
        Span::styled(
            app.search_query.clone(),
            Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled("█", Style::default().fg(MOCHA.peach)),
        Span::raw("    "),
        Span::styled(
            "↓↑ navigate · Enter keep · Esc clear",
            MOCHA.dim(),
        ),
    ]);
    f.render_widget(Paragraph::new(prompt), inner);
}

pub fn render_confirm(f: &mut Frame, _app: &App, area: Rect, kind: &ConfirmKind) {
    let popup = centered(area, 50, 16);
    f.render_widget(Clear, popup);
    let title = match kind {
        ConfirmKind::Merge { .. } => " Merge PR ",
        ConfirmKind::Close { target: crate::app::Target::Pr(_), .. } => " Close PR ",
        ConfirmKind::Close { target: crate::app::Target::Issue(_), .. } => " Close issue ",
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(true))
        .title(title)
        .title_style(MOCHA.title())
        .style(Style::default().bg(MOCHA.mantle));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let body = match kind {
        ConfirmKind::Merge { pr, method } => {
            let mut lines: Vec<Line> = Vec::new();
            lines.push(Line::from(Span::styled(
                format!("Merge #{} — {}", pr.number, pr.title),
                MOCHA.fg(),
            )));
            lines.push(Line::from(""));
            for choice in [
                crate::app::MergeMethodChoice::Squash,
                crate::app::MergeMethodChoice::Merge,
                crate::app::MergeMethodChoice::Rebase,
            ] {
                let active = *method == choice;
                let key = match choice {
                    crate::app::MergeMethodChoice::Squash => "s",
                    crate::app::MergeMethodChoice::Merge => "m",
                    crate::app::MergeMethodChoice::Rebase => "r",
                };
                let marker = if active { "▎" } else { " " };
                lines.push(Line::from(vec![
                    Span::styled(marker, Style::default().fg(MOCHA.sapphire)),
                    Span::raw(" "),
                    Span::styled(format!("[{}] ", key), Style::default().fg(MOCHA.peach)),
                    Span::styled(choice.label(), MOCHA.fg()),
                ]));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "[y / enter] confirm    [n / Esc] cancel",
                MOCHA.dim(),
            )));
            lines
        }
        ConfirmKind::Close { target, choice } => {
            let yes_focus = matches!(choice, crate::app::ConfirmChoice::Yes);
            let yes_style = if yes_focus {
                Style::default().bg(MOCHA.red).fg(MOCHA.crust).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(MOCHA.subtext0)
            };
            let no_style = if !yes_focus {
                Style::default().bg(MOCHA.surface1).fg(MOCHA.text).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(MOCHA.subtext0)
            };
            vec![
                Line::from(Span::styled(
                    format!("Close #{} — {}", target.number(), target.title()),
                    MOCHA.fg(),
                )),
                Line::from(""),
                Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" Yes ", yes_style),
                    Span::raw("    "),
                    Span::styled(" No ", no_style),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "← → switch · Enter chooses · y always confirms · n / Esc cancels",
                    MOCHA.dim(),
                )),
            ]
        }
    };
    f.render_widget(Paragraph::new(body).wrap(Wrap { trim: false }), inner);
}

pub fn render_input(f: &mut Frame, app: &App, area: Rect, kind: &InputKind) {
    let h: u16 = 3;
    let bar = Rect {
        x: area.x,
        y: area.y + area.height.saturating_sub(h),
        width: area.width,
        height: h,
    };
    f.render_widget(Clear, bar);
    let title = match kind {
        InputKind::Comment(t) => format!(" comment on #{} ", t.number()),
        InputKind::RequestChanges(pr) => format!(" request changes on #{} ", pr.number),
        InputKind::Rename(t) => format!(" rename #{} ", t.number()),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(true))
        .title(title)
        .title_style(MOCHA.title())
        .style(Style::default().bg(MOCHA.mantle));
    let inner = block.inner(bar);
    f.render_widget(block, bar);
    let line = Line::from(vec![
        Span::raw(" "),
        Span::styled(app.input_buffer.clone(), MOCHA.fg()),
        Span::styled("█", Style::default().fg(MOCHA.peach)),
        Span::raw("    "),
        Span::styled("Enter submit · Esc cancel", MOCHA.dim()),
    ]);
    f.render_widget(Paragraph::new(line), inner);
}
