pub mod diff;
pub mod help;
pub mod markdown;
pub mod middle;
pub mod new_issue;
pub mod new_pr;
pub mod overlays;
pub mod palette;
pub mod pr_detail;
pub mod preview;
pub mod repo_list;
pub mod status_bar;
pub mod tabs_bar;
pub mod text_edit;

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::widgets::{Block, Borders, Clear};
use ratatui::Frame;

use crate::app::{App, Overlay, Pane, RepoView};
use crate::theme::MOCHA;

pub fn render(f: &mut Frame, app: &App) {
    let area = f.area();
    let body_status = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(area);
    let body = body_status[0];
    let status = body_status[1];

    let main_tabs = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(3)])
        .split(body);
    let tabs_area = main_tabs[0];
    let main = main_tabs[1];

    f.render_widget(
        Block::default().style(Style::default().bg(MOCHA.base)),
        area,
    );

    let narrow = main.width < 135;
    let left_width = if narrow { 28 } else { 32 };
    let readme_full = app.tab().view == RepoView::Readme
        && !app.tab().is_all_view()
        && !app.tab().is_feed_view();
    let show_preview = !narrow && !readme_full;
    let columns = if show_preview {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(left_width),
                Constraint::Percentage(45),
                Constraint::Min(20),
            ])
            .split(main)
    } else {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(left_width), Constraint::Min(20)])
            .split(main)
    };
    let left = columns[0];
    let middle = columns[1];

    tabs_bar::render(f, app, tabs_area);
    repo_list::render(f, app, left);
    middle::render(f, app, middle);

    if app.tab().detail.is_some() {
        let modal_area = if narrow {
            centered(area, 96, 90)
        } else {
            centered(area, 80, 80)
        };
        f.render_widget(Clear, modal_area);
        let inner = inner_block(f, modal_area, "");
        if let Some(d) = &app.tab().detail {
            if let Some(pr) = &d.pr {
                pr_detail::render_pr(f, app, inner, pr, &d.comments, d.comments_loaded);
            } else if let Some(is) = &d.issue {
                pr_detail::render_issue(f, app, inner, is, &d.comments, d.comments_loaded);
            } else if let Some(r) = &d.release {
                pr_detail::render_release(f, app, inner, r);
            }
        }
    } else if show_preview {
        preview::render(f, app, columns[2]);
    }

    status_bar::render(f, app, status);

    match &app.overlay {
        Overlay::Help => overlays::render_help(f, app, area),
        Overlay::Palette => overlays::render_palette(f, app, area),
        Overlay::Search => overlays::render_search(f, app, body),
        Overlay::NewPr => new_pr::render(f, app, area),
        Overlay::NewIssue => new_issue::render(f, app, area),
        Overlay::Confirm(kind) => overlays::render_confirm(f, app, area, kind),
        Overlay::Input(kind) => overlays::render_input(f, app, area, kind),
        Overlay::None => {}
    }

    if app.diff_view.is_some() {
        diff::render(f, app, area);
    }
}

fn repo_pane_width(_app: &App) -> u16 {
    32
}

pub fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let popup = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area)[1];
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup)[1]
}

pub fn inner_block(f: &mut Frame, area: Rect, title: &str) -> Rect {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(true))
        .title(title.to_string())
        .title_style(MOCHA.title())
        .style(Style::default().bg(MOCHA.mantle));
    let inner = block.inner(area);
    f.render_widget(block, area);
    inner
}

#[allow(dead_code)]
pub fn pane_focused(app: &App, pane: Pane) -> bool {
    app.tab().pane == pane
}
