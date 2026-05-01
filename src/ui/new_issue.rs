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
use crate::ui::text_edit::TextEdit;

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
    pub title: TextEdit,
    pub body: TextEdit,
    pub error: Option<String>,
}

impl NewIssueState {
    pub fn new(repo: Repo) -> Self {
        Self {
            repo,
            field: NewIssueField::Title,
            title: TextEdit::new(),
            body: TextEdit::new(),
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

    fn current_edit(&mut self) -> Option<&mut TextEdit> {
        match self.field {
            NewIssueField::Title => Some(&mut self.title),
            NewIssueField::Body => Some(&mut self.body),
            NewIssueField::Submit => None,
        }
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

    field_widget(f, chunks[0], "Title", &s.title, s.field == NewIssueField::Title);
    field_widget(f, chunks[1], "Body", &s.body, s.field == NewIssueField::Body);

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
            "Tab next · Enter submit (Body: newline · Ctrl+S submit) · Esc cancel",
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

fn field_widget(f: &mut Frame, area: Rect, label: &str, value: &TextEdit, focused: bool) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(focused))
        .title(format!(" {} ", label))
        .title_style(if focused { MOCHA.focus() } else { MOCHA.muted() });
    let inner = block.inner(area);
    f.render_widget(block, area);
    let lines = value.render(focused, MOCHA.fg());
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

pub async fn handle_key(app: &mut App, k: KeyEvent) -> Result<()> {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl && matches!(k.code, KeyCode::Char('s') | KeyCode::Char('S')) {
        submit(app).await?;
        return Ok(());
    }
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
                NewIssueField::Body if !shift => s.body.insert('\n'),
                _ => submit(app).await?,
            }
        }
        KeyCode::Left => {
            if let Some(e) = s.current_edit() {
                e.left();
            }
        }
        KeyCode::Right => {
            if let Some(e) = s.current_edit() {
                e.right();
            }
        }
        KeyCode::Up if matches!(s.field, NewIssueField::Body) => s.body.up(),
        KeyCode::Down if matches!(s.field, NewIssueField::Body) => s.body.down(),
        KeyCode::Home => {
            if let Some(e) = s.current_edit() {
                e.home();
            }
        }
        KeyCode::End => {
            if let Some(e) = s.current_edit() {
                e.end();
            }
        }
        KeyCode::Char(c) => {
            if let Some(e) = s.current_edit() {
                e.insert(c);
            }
        }
        KeyCode::Backspace => {
            if let Some(e) = s.current_edit() {
                e.backspace();
            }
        }
        KeyCode::Delete => {
            if let Some(e) = s.current_edit() {
                e.delete();
            }
        }
        _ => {}
    }
    Ok(())
}

async fn submit(app: &mut App) -> Result<()> {
    let Some(s) = app.new_issue.take() else { return Ok(()) };
    if s.title.as_str().trim().is_empty() {
        let mut s = s;
        s.error = Some("title is required".into());
        app.new_issue = Some(s);
        return Ok(());
    }
    match app
        .gh
        .create_issue(&s.repo.owner, &s.repo.name, s.title.as_str(), s.body.as_str())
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
                    include_closed: app.show_closed,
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
