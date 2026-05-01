use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState};
use ratatui::Frame;

use crate::app::{App, Pane};
use crate::models::Section;
use crate::theme::MOCHA;

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.tab().pane == Pane::Repos;
    let title = if !app.search_query.is_empty() && focused {
        format!(" Repos · /{} ", app.search_query)
    } else {
        " Repos ".to_string()
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(focused))
        .title(title)
        .title_style(if focused { MOCHA.focus() } else { MOCHA.title() });
    let inner = block.inner(area);
    f.render_widget(block, area);

    let max_width = inner.width as usize;
    let filtered = app.filtered_repo_indices();
    let visible: Vec<&crate::models::Repo> = filtered
        .iter()
        .filter_map(|&i| app.tab().repos.get(i))
        .collect();

    let mut items: Vec<ListItem> = Vec::with_capacity(visible.len() + 4);
    items.push(all_item(app));

    let mut last_section: Option<Section> = None;
    for repo in &visible {
        if last_section != Some(repo.section) {
            items.push(section_header(repo.section));
            last_section = Some(repo.section);
        }
        items.push(repo_item(repo, max_width));
    }

    let mut state = ListState::default();
    state.select(Some(visible_index_filtered(app, &filtered)));

    let list = List::new(items)
        .highlight_style(MOCHA.selected())
        .highlight_symbol(if focused { "▎ " } else { "  " });

    f.render_stateful_widget(list, inner, &mut state);
}

fn all_item(app: &App) -> ListItem<'static> {
    let count: i64 = app.tab().repos.iter().map(|r| r.open_pr_count).sum();
    let mut spans = vec![
        Span::styled("✦ ", Style::default().fg(MOCHA.peach)),
        Span::styled("All", Style::default().fg(MOCHA.text).add_modifier(Modifier::BOLD)),
    ];
    if count > 0 {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(format!("{}", count), Style::default().fg(MOCHA.subtext0)));
    }
    ListItem::new(Line::from(spans))
}

fn section_header(s: Section) -> ListItem<'static> {
    let label = match s {
        Section::Active => "ACTIVE",
        Section::Org => "ORGS",
        Section::Starred => "STARRED",
    };
    ListItem::new(Line::from(Span::styled(
        format!("▸ {}", label),
        Style::default().fg(MOCHA.lavender).add_modifier(Modifier::BOLD),
    )))
}

fn repo_item(repo: &crate::models::Repo, max_width: usize) -> ListItem<'static> {
    let dot = if repo.open_pr_count > 0 {
        Span::styled(" ● ", Style::default().fg(MOCHA.peach))
    } else {
        Span::styled(" ○ ", Style::default().fg(MOCHA.overlay0))
    };
    let count_str = if repo.open_pr_count > 0 {
        format!(" {}", repo.open_pr_count)
    } else {
        String::new()
    };
    let budget = max_width.saturating_sub(3 + count_str.chars().count());
    let name = elide_repo(&repo.owner, &repo.name, budget);
    let count = Span::styled(count_str, Style::default().fg(MOCHA.subtext0));
    ListItem::new(Line::from(vec![
        dot,
        Span::styled(name, Style::default().fg(MOCHA.text)),
        count,
    ]))
}

fn elide_repo(owner: &str, name: &str, max: usize) -> String {
    let full = format!("{}/{}", owner, name);
    let full_len = full.chars().count();
    if full_len <= max || max < 6 {
        return full;
    }
    let name_len = name.chars().count();
    let owner_budget = max.saturating_sub(name_len + 2);
    if owner_budget < 4 {
        let cut: String = full.chars().take(max.saturating_sub(1)).collect();
        return format!("{}…", cut);
    }
    let prefix_len = (owner_budget + 1) / 2;
    let suffix_len = owner_budget - prefix_len;
    let chars: Vec<char> = owner.chars().collect();
    if prefix_len + suffix_len >= chars.len() {
        return full;
    }
    let prefix: String = chars.iter().take(prefix_len).collect();
    let suffix: String = chars.iter().skip(chars.len() - suffix_len).collect();
    format!("{}…{}/{}", prefix, suffix, name)
}

fn visible_index_filtered(app: &App, filtered: &[usize]) -> usize {
    if app.tab().repo_idx == 0 {
        return 0;
    }
    let target = app.tab().repo_idx - 1;
    let Some(pos) = filtered.iter().position(|&i| i == target) else {
        return 0;
    };
    let mut idx = 1;
    let mut last_section: Option<Section> = None;
    for (n, &orig_idx) in filtered.iter().enumerate() {
        let repo = &app.tab().repos[orig_idx];
        if last_section != Some(repo.section) {
            idx += 1;
            last_section = Some(repo.section);
        }
        if n == pos {
            return idx;
        }
        idx += 1;
    }
    idx
}
