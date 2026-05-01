use crossterm::event::{KeyCode, KeyEvent};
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
pub enum NewPrField {
    Head,
    Base,
    Title,
    Body,
    Draft,
    Submit,
}

#[derive(Debug, Clone)]
pub struct NewPrState {
    pub repo: Repo,
    pub field: NewPrField,
    pub head: String,
    pub base: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
    pub error: Option<String>,
}

impl NewPrState {
    pub fn new(repo: Repo) -> Self {
        let base = repo.default_branch.clone();
        let head = detect_local_branch(&repo).unwrap_or_default();
        Self {
            repo,
            field: NewPrField::Title,
            head,
            base,
            title: String::new(),
            body: String::new(),
            draft: false,
            error: None,
        }
    }

    pub fn next_field(&mut self) {
        self.field = match self.field {
            NewPrField::Title => NewPrField::Head,
            NewPrField::Head => NewPrField::Base,
            NewPrField::Base => NewPrField::Body,
            NewPrField::Body => NewPrField::Draft,
            NewPrField::Draft => NewPrField::Submit,
            NewPrField::Submit => NewPrField::Title,
        };
    }

    pub fn prev_field(&mut self) {
        self.field = match self.field {
            NewPrField::Title => NewPrField::Submit,
            NewPrField::Head => NewPrField::Title,
            NewPrField::Base => NewPrField::Head,
            NewPrField::Body => NewPrField::Base,
            NewPrField::Draft => NewPrField::Body,
            NewPrField::Submit => NewPrField::Draft,
        };
    }
}

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let Some(s) = app.new_pr.as_ref() else { return };
    let popup = centered(area, 70, 70);
    f.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(true))
        .title(format!(" New PR · {} ", s.repo.full_name()))
        .title_style(MOCHA.title())
        .style(Style::default().bg(MOCHA.mantle));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(2),
            Constraint::Length(2),
        ])
        .split(inner);

    field_widget(f, chunks[0], "Title", &s.title, s.field == NewPrField::Title);
    field_widget(f, chunks[1], "Head", &s.head, s.field == NewPrField::Head);
    field_widget(f, chunks[2], "Base", &s.base, s.field == NewPrField::Base);
    field_widget(f, chunks[3], "Body", &s.body, s.field == NewPrField::Body);

    let draft_focus = s.field == NewPrField::Draft;
    let draft = Line::from(vec![
        Span::styled("  draft: ", MOCHA.muted()),
        Span::styled(
            if s.draft { "[x]" } else { "[ ]" },
            if draft_focus {
                Style::default().fg(MOCHA.peach).add_modifier(Modifier::BOLD)
            } else {
                MOCHA.fg()
            },
        ),
        Span::raw("  (space to toggle)"),
    ]);
    f.render_widget(Paragraph::new(draft), chunks[4]);

    let submit_focus = s.field == NewPrField::Submit;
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
            "Tab next · Shift+Tab prev · Enter on Submit · Esc cancel",
            MOCHA.dim(),
        ),
    ]);
    f.render_widget(Paragraph::new(submit), chunks[5]);

    if let Some(err) = &s.error {
        let bar = Paragraph::new(Span::styled(err.clone(), Style::default().fg(MOCHA.red)))
            .wrap(Wrap { trim: false });
        f.render_widget(bar, chunks[5]);
    }
}

fn field_widget(f: &mut Frame, area: Rect, label: &str, value: &str, focused: bool) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(focused))
        .title(format!(" {} ", label))
        .title_style(if focused { MOCHA.focus() } else { MOCHA.muted() });
    let inner = block.inner(area);
    f.render_widget(block, area);
    let mut line = vec![Span::styled(value.to_string(), MOCHA.fg())];
    if focused {
        line.push(Span::styled("█", Style::default().fg(MOCHA.peach)));
    }
    f.render_widget(Paragraph::new(Line::from(line)).wrap(Wrap { trim: false }), inner);
}

pub async fn handle_key(app: &mut App, k: KeyEvent) -> Result<()> {
    let Some(s) = app.new_pr.as_mut() else {
        app.overlay = Overlay::None;
        return Ok(());
    };
    match k.code {
        KeyCode::Esc => {
            app.new_pr = None;
            app.overlay = Overlay::None;
        }
        KeyCode::Tab => s.next_field(),
        KeyCode::BackTab => s.prev_field(),
        KeyCode::Enter => {
            if matches!(s.field, NewPrField::Submit) {
                submit(app).await?;
            } else {
                s.next_field();
            }
        }
        KeyCode::Char(' ') if matches!(s.field, NewPrField::Draft) => {
            s.draft = !s.draft;
        }
        KeyCode::Char(c) => match s.field {
            NewPrField::Title => s.title.push(c),
            NewPrField::Head => s.head.push(c),
            NewPrField::Base => s.base.push(c),
            NewPrField::Body => s.body.push(c),
            _ => {}
        },
        KeyCode::Backspace => match s.field {
            NewPrField::Title => {
                s.title.pop();
            }
            NewPrField::Head => {
                s.head.pop();
            }
            NewPrField::Base => {
                s.base.pop();
            }
            NewPrField::Body => {
                s.body.pop();
            }
            _ => {}
        },
        _ => {}
    }
    Ok(())
}

async fn submit(app: &mut App) -> Result<()> {
    let Some(s) = app.new_pr.take() else { return Ok(()) };
    if s.title.is_empty() || s.head.is_empty() || s.base.is_empty() {
        let mut s = s;
        s.error = Some("title, head, and base are required".into());
        app.new_pr = Some(s);
        return Ok(());
    }
    match app
        .gh
        .create_pr(
            &s.repo.owner,
            &s.repo.name,
            &s.title,
            &s.head,
            &s.base,
            &s.body,
            s.draft,
        )
        .await
    {
        Ok(num) => {
            app.flash(&format!("opened #{}", num));
            app.overlay = Overlay::None;
            let _ = app
                .sync_tx
                .send(crate::sync::SyncRequest::RefreshPrs {
                    repo_id: s.repo.id,
                    owner: s.repo.owner.clone(),
                    name: s.repo.name.clone(),
                })
                .await;
        }
        Err(e) => {
            let mut s = s;
            s.error = Some(e.to_string());
            app.new_pr = Some(s);
        }
    }
    Ok(())
}

fn detect_local_branch(repo: &Repo) -> Option<String> {
    let root = std::path::PathBuf::from(shellexpand::tilde("~/Work").into_owned());
    for dir in [
        root.join(&repo.name),
        root.join(format!("{}-{}", repo.owner, repo.name)),
        root.join(&repo.owner).join(&repo.name),
    ] {
        if !dir.exists() {
            continue;
        }
        let head = dir.join(".git").join("HEAD");
        if let Ok(s) = std::fs::read_to_string(&head) {
            if let Some(rest) = s.strip_prefix("ref: refs/heads/") {
                return Some(rest.trim().to_string());
            }
        }
    }
    None
}
