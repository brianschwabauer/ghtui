use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, Overlay};
use crate::error::Result;
use crate::models::Repo;
use crate::theme::MOCHA;
use crate::ui::centered;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewIssueField {
    Title,
    Body,
    Submit,
}

#[derive(Debug, Clone)]
pub struct NewIssueState {
    pub repo: Repo,
    pub field: NewIssueField,
    pub title: String,
    pub body: String,
    pub error: Option<String>,
}

impl NewIssueState {
    pub fn new(repo: Repo) -> Self {
        Self {
            repo,
            field: NewIssueField::Title,
            title: String::new(),
            body: String::new(),
            error: None,
        }
    }

    pub fn next_field(&mut self) {
        self.field = match self.field {
            NewIssueField::Title => NewIssueField::Body,
            NewIssueField::Body => NewIssueField::Submit,
            NewIssueField::Submit => NewIssueField::Title,
        };
    }

    pub fn prev_field(&mut self) {
        self.field = match self.field {
            NewIssueField::Title => NewIssueField::Submit,
            NewIssueField::Body => NewIssueField::Title,
            NewIssueField::Submit => NewIssueField::Body,
        };
    }
}

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let Some(s) = app.new_issue.as_ref() else { return };
    let popup = centered(area, 70, 70);
    f.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(true))
        .title(format!(" New Issue · {} ", s.repo.full_name()))
        .title_style(MOCHA.title())
        .style(Style::default().bg(MOCHA.mantle));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);

    field_widget(f, chunks[0], "Title", &s.title, s.field == NewIssueField::Title, false);
    field_widget(f, chunks[1], "Body", &s.body, s.field == NewIssueField::Body, true);

    let submit_focus = s.field == NewIssueField::Submit;
    let submit = Line::from(vec![
        Span::raw("  "),
        Span::styled(
            "[ Submit ]",
            if submit_focus {
                Style::default()
                    .bg(MOCHA.sapphire)
                    .fg(MOCHA.crust)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(MOCHA.subtext0)
            },
        ),
        Span::raw("    "),
        Span::styled(
            "Tab next · Enter submit (Body: newline · Shift+Enter submit) · Esc cancel",
            MOCHA.dim(),
        ),
    ]);
    f.render_widget(Paragraph::new(submit), chunks[2]);

    if let Some(err) = &s.error {
        let bar = Paragraph::new(Line::from(vec![
            Span::raw("  "),
            Span::styled(err.clone(), Style::default().fg(MOCHA.red)),
        ]))
        .wrap(Wrap { trim: false });
        f.render_widget(bar, chunks[3]);
    }
}

fn field_widget(
    f: &mut Frame,
    area: Rect,
    label: &str,
    value: &str,
    focused: bool,
    multiline: bool,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(focused))
        .title(format!(" {} ", label))
        .title_style(if focused { MOCHA.focus() } else { MOCHA.muted() });
    let inner = block.inner(area);
    f.render_widget(block, area);
    if multiline {
        let mut lines: Vec<Line> = value
            .split('\n')
            .map(|s| Line::from(Span::styled(s.to_string(), MOCHA.fg())))
            .collect();
        if focused {
            if let Some(last) = lines.last_mut() {
                last.spans.push(Span::styled("█", Style::default().fg(MOCHA.peach)));
            } else {
                lines.push(Line::from(Span::styled("█", Style::default().fg(MOCHA.peach))));
            }
        }
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    } else {
        let mut line = vec![Span::styled(value.to_string(), MOCHA.fg())];
        if focused {
            line.push(Span::styled("█", Style::default().fg(MOCHA.peach)));
        }
        f.render_widget(Paragraph::new(Line::from(line)).wrap(Wrap { trim: false }), inner);
    }
}

pub async fn handle_key(app: &mut App, k: KeyEvent) -> Result<()> {
    let Some(s) = app.new_issue.as_mut() else {
        app.overlay = Overlay::None;
        return Ok(());
    };
    match k.code {
        KeyCode::Esc => {
            app.new_issue = None;
            app.overlay = Overlay::None;
        }
        KeyCode::Tab => s.next_field(),
        KeyCode::BackTab => s.prev_field(),
        KeyCode::Enter => {
            let shift = k.modifiers.contains(KeyModifiers::SHIFT);
            match s.field {
                NewIssueField::Body if !shift => s.body.push('\n'),
                _ => submit(app).await?,
            }
        }
        KeyCode::Char(c) => match s.field {
            NewIssueField::Title => s.title.push(c),
            NewIssueField::Body => s.body.push(c),
            _ => {}
        },
        KeyCode::Backspace => match s.field {
            NewIssueField::Title => {
                s.title.pop();
            }
            NewIssueField::Body => {
                s.body.pop();
            }
            _ => {}
        },
        _ => {}
    }
    Ok(())
}

async fn submit(app: &mut App) -> Result<()> {
    let Some(s) = app.new_issue.take() else { return Ok(()) };
    if s.title.trim().is_empty() {
        let mut s = s;
        s.error = Some("title is required".into());
        app.new_issue = Some(s);
        return Ok(());
    }
    match app
        .gh
        .create_issue(&s.repo.owner, &s.repo.name, &s.title, &s.body)
        .await
    {
        Ok(num) => {
            app.flash(&format!("opened issue #{}", num));
            app.overlay = Overlay::None;
            let _ = app
                .sync_tx
                .send(crate::sync::SyncRequest::RefreshIssues {
                    repo_id: s.repo.id,
                    owner: s.repo.owner.clone(),
                    name: s.repo.name.clone(),
                })
                .await;
        }
        Err(e) => {
            let mut s = s;
            s.error = Some(e.to_string());
            app.new_issue = Some(s);
        }
    }
    Ok(())
}
