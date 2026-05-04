use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, DiffMode, DiffStatus, DiffView};
use crate::diff::{pair_changes, word_diff, ChangeBlock, DiffFile, FileStatus, WordSeg};
use crate::theme::MOCHA;

const BG_ADD: Color = Color::Rgb(0x22, 0x33, 0x29);
const BG_DEL: Color = Color::Rgb(0x3a, 0x24, 0x2c);
const BG_ADD_STRONG: Color = Color::Rgb(0x2b, 0x4a, 0x36);
const BG_DEL_STRONG: Color = Color::Rgb(0x55, 0x2a, 0x36);
const BG_HUNK_HEADER: Color = MOCHA.surface0;
const BG_FILE_HEADER: Color = MOCHA.surface0;
const BG_FILE_HEADER_CURRENT: Color = MOCHA.surface1;
const BG_GUTTER: Color = MOCHA.crust;

#[derive(Clone)]
struct Row {
    spans: Vec<Span<'static>>,
    fill_bg: Color,
}

impl Row {
    fn blank(bg: Color) -> Self {
        Self { spans: Vec::new(), fill_bg: bg }
    }
    fn from_spans(spans: Vec<Span<'static>>, fill_bg: Color) -> Self {
        Self { spans, fill_bg }
    }
}

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let Some(view) = app.diff_view.as_ref() else { return };

    f.render_widget(Clear, area);
    let title = build_title(view);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(MOCHA.block_border(true))
        .title(title)
        .title_style(MOCHA.title())
        .style(Style::default().bg(MOCHA.mantle));
    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height < 2 {
        return;
    }
    let body_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: inner.height.saturating_sub(1),
    };
    let hint_area = Rect {
        x: inner.x,
        y: inner.y + inner.height.saturating_sub(1),
        width: inner.width,
        height: 1,
    };

    fill_rect(f.buffer_mut(), body_area, MOCHA.mantle);

    match &view.status {
        DiffStatus::Loading => {
            f.render_widget(Paragraph::new("Loading diff…").style(MOCHA.dim()), body_area);
        }
        DiffStatus::Error(msg) => {
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("error: ", MOCHA.err()),
                    Span::styled(msg.clone(), MOCHA.muted()),
                ])),
                body_area,
            );
        }
        DiffStatus::Loaded { files, raw_lines: _ } => {
            if files.is_empty() {
                f.render_widget(Paragraph::new("(no changes)").style(MOCHA.dim()), body_area);
            } else {
                match view.mode {
                    DiffMode::Unified => render_unified(f, view, files, body_area),
                    DiffMode::Split => render_split(f, view, files, body_area),
                }
            }
        }
    }

    fill_rect(f.buffer_mut(), hint_area, MOCHA.mantle);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(hint_text(view), MOCHA.dim()))),
        hint_area,
    );
}

fn build_title(view: &DiffView) -> String {
    let mode = match view.mode {
        DiffMode::Unified => "unified",
        DiffMode::Split => "split",
    };
    let word = if view.word_diff { " · word diff" } else { "" };
    let stats = match &view.status {
        DiffStatus::Loaded { files, .. } => {
            let (a, d) = files.iter().fold((0usize, 0usize), |(a, d), f| {
                (a + f.additions(), d + f.deletions())
            });
            let collapsed = view.file_collapsed.iter().filter(|c| **c).count();
            let coll_str = if collapsed > 0 {
                format!(" · {}/{} collapsed", collapsed, view.file_collapsed.len())
            } else {
                String::new()
            };
            format!(" · {} files · +{} -{}{}", files.len(), a, d, coll_str)
        }
        _ => String::new(),
    };
    format!(" Diff {}  [{}{}]{} ", view.title, mode, word, stats)
}

fn hint_text(_view: &DiffView) -> String {
    "[Tab] unified/split  [w] word diff  [j/k] scroll  [PgUp/Dn] page  [g/G] top/bottom  [[/]] prev/next file  [Enter] toggle file  [z] toggle all  [R] reload  [q/Esc] close".into()
}

// ---- buffer painting ------------------------------------------------------

fn write_cell(buf: &mut Buffer, x: u16, y: u16, sym: &str, style: Style, fallback_bg: Color) {
    let cell = &mut buf[(x, y)];
    cell.reset();
    cell.set_symbol(sym);
    cell.fg = style.fg.unwrap_or(MOCHA.text);
    cell.bg = style.bg.unwrap_or(fallback_bg);
    cell.modifier = style.add_modifier;
}

fn fill_rect(buf: &mut Buffer, area: Rect, bg: Color) {
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            write_cell(buf, x, y, " ", Style::default().fg(MOCHA.text).bg(bg), bg);
        }
    }
}

fn render_rows(buf: &mut Buffer, rows: &[Row], area: Rect, scroll: u16, h_scroll: u16) {
    // Render every visible row. Each cell is fully reset and rewritten to
    // guarantee no stale state from previous frames bleeds through.
    for row_y in 0..area.height {
        let y = area.y + row_y;
        let line_idx = scroll as usize + row_y as usize;
        let row = rows.get(line_idx);
        let fill_bg = row.map(|r| r.fill_bg).unwrap_or(MOCHA.mantle);

        let mut col: u16 = 0;
        let mut chars_skipped: u16 = 0;

        if let Some(row) = row {
            'spans: for span in &row.spans {
                let span_style = span.style;
                for g in UnicodeSegmentation::graphemes(span.content.as_ref(), true) {
                    let w = UnicodeWidthStr::width(g) as u16;
                    if w == 0 {
                        continue;
                    }
                    if chars_skipped + w <= h_scroll {
                        chars_skipped += w;
                        continue;
                    }
                    if chars_skipped < h_scroll {
                        let space_w = (chars_skipped + w) - h_scroll;
                        chars_skipped += w;
                        for _ in 0..space_w {
                            if col >= area.width { break 'spans; }
                            write_cell(buf, area.x + col, y, " ", span_style, fill_bg);
                            col += 1;
                        }
                        continue;
                    }
                    if col >= area.width {
                        break 'spans;
                    }
                    if col + w > area.width {
                        while col < area.width {
                            write_cell(buf, area.x + col, y, " ", span_style, fill_bg);
                            col += 1;
                        }
                        break 'spans;
                    }
                    write_cell(buf, area.x + col, y, g, span_style, fill_bg);
                    col += 1;
                    for _ in 1..w {
                        if col >= area.width { break 'spans; }
                        write_cell(buf, area.x + col, y, " ", span_style, fill_bg);
                        col += 1;
                    }
                }
            }
        }

        let pad_style = Style::default().fg(MOCHA.text).bg(fill_bg);
        while col < area.width {
            write_cell(buf, area.x + col, y, " ", pad_style, fill_bg);
            col += 1;
        }
    }
}

// ---- unified rendering ----------------------------------------------------

fn render_unified(f: &mut Frame, view: &DiffView, files: &[DiffFile], area: Rect) {
    let mut rows: Vec<Row> = Vec::new();
    let mut file_starts: Vec<u16> = Vec::with_capacity(files.len());

    let prev_starts: Vec<u16> = view.file_starts.borrow().clone();
    let current_idx = prev_starts
        .iter()
        .rposition(|&s| s <= view.scroll)
        .unwrap_or(0);

    for (idx, file) in files.iter().enumerate() {
        file_starts.push(rows.len() as u16);
        let collapsed = view.file_collapsed.get(idx).copied().unwrap_or(false);
        let is_current = idx == current_idx;
        push_file_header(&mut rows, file, is_current, collapsed);

        if collapsed {
            rows.push(Row::blank(MOCHA.mantle));
            continue;
        }
        if file.binary {
            rows.push(Row::from_spans(
                vec![Span::styled("  (binary file — not shown)", MOCHA.dim())],
                MOCHA.mantle,
            ));
            rows.push(Row::blank(MOCHA.mantle));
            continue;
        }
        for hunk in &file.hunks {
            push_hunk_header(&mut rows, hunk.old_start, hunk.new_start, &hunk.heading);
            let mut old_ln = hunk.old_start;
            let mut new_ln = hunk.new_start;
            for block in pair_changes(&hunk.lines) {
                match block {
                    ChangeBlock::Context(s) => {
                        rows.push(unified_context_row(Some(old_ln), Some(new_ln), &s));
                        old_ln += 1;
                        new_ln += 1;
                    }
                    ChangeBlock::Meta(s) => {
                        rows.push(Row::from_spans(
                            vec![Span::styled(format!("    \\ {}", s), MOCHA.dim())],
                            MOCHA.mantle,
                        ));
                    }
                    ChangeBlock::Change { dels, adds } => {
                        let mut paired_dels: Vec<Vec<WordSeg>> = Vec::new();
                        let mut paired_adds: Vec<Vec<WordSeg>> = Vec::new();
                        if view.word_diff {
                            let n = dels.len().min(adds.len());
                            for i in 0..n {
                                let (l, r) = word_diff(&dels[i], &adds[i]);
                                paired_dels.push(l);
                                paired_adds.push(r);
                            }
                        }
                        for (i, d) in dels.iter().enumerate() {
                            let segs = paired_dels.get(i).cloned();
                            rows.push(unified_change_row('-', Some(old_ln), None, d, segs, false));
                            old_ln += 1;
                        }
                        for (i, a) in adds.iter().enumerate() {
                            let segs = paired_adds.get(i).cloned();
                            rows.push(unified_change_row('+', None, Some(new_ln), a, segs, true));
                            new_ln += 1;
                        }
                    }
                }
            }
            rows.push(Row::blank(MOCHA.mantle));
        }
    }

    *view.file_starts.borrow_mut() = file_starts;

    let total = rows.len() as u16;
    let visible = area.height;
    let max = total.saturating_sub(visible);
    view.max_scroll.set(max);
    let scroll = view.scroll.min(max);

    render_rows(f.buffer_mut(), &rows, area, scroll, view.h_scroll);
}

fn unified_context_row(old: Option<usize>, new: Option<usize>, body: &str) -> Row {
    let prefix = format!(
        " {:>5} {:>5}   ",
        old.map(|n| n.to_string()).unwrap_or_default(),
        new.map(|n| n.to_string()).unwrap_or_default(),
    );
    Row::from_spans(
        vec![
            Span::styled(prefix, gutter_style()),
            Span::styled(body.to_string(), Style::default().fg(MOCHA.text).bg(MOCHA.mantle)),
        ],
        MOCHA.mantle,
    )
}

fn unified_change_row(
    sigil: char,
    old: Option<usize>,
    new: Option<usize>,
    body: &str,
    segs: Option<Vec<WordSeg>>,
    is_add: bool,
) -> Row {
    let bg = if is_add { BG_ADD } else { BG_DEL };
    let fg = if is_add { MOCHA.green } else { MOCHA.red };
    let prefix = format!(
        " {:>5} {:>5} {} ",
        old.map(|n| n.to_string()).unwrap_or_default(),
        new.map(|n| n.to_string()).unwrap_or_default(),
        sigil,
    );
    let mut spans: Vec<Span> = Vec::new();
    spans.push(Span::styled(prefix, gutter_style().bg(bg)));
    push_word_diff_spans(&mut spans, body, segs, is_add, fg, bg);
    Row::from_spans(spans, bg)
}

fn push_word_diff_spans(
    spans: &mut Vec<Span<'static>>,
    body: &str,
    segs: Option<Vec<WordSeg>>,
    is_add: bool,
    fg: Color,
    bg: Color,
) {
    match segs {
        Some(segs) => {
            for seg in segs {
                match seg {
                    WordSeg::Same(s) => {
                        spans.push(Span::styled(s, Style::default().fg(fg).bg(bg)));
                    }
                    WordSeg::Add(s) if is_add => spans.push(Span::styled(
                        s,
                        Style::default()
                            .fg(MOCHA.green)
                            .bg(BG_ADD_STRONG)
                            .add_modifier(Modifier::BOLD),
                    )),
                    WordSeg::Del(s) if !is_add => spans.push(Span::styled(
                        s,
                        Style::default()
                            .fg(MOCHA.red)
                            .bg(BG_DEL_STRONG)
                            .add_modifier(Modifier::BOLD),
                    )),
                    WordSeg::Add(s) | WordSeg::Del(s) => {
                        spans.push(Span::styled(s, Style::default().fg(fg).bg(bg)));
                    }
                }
            }
        }
        None => spans.push(Span::styled(body.to_string(), Style::default().fg(fg).bg(bg))),
    }
}

fn gutter_style() -> Style {
    Style::default().fg(MOCHA.overlay0).bg(BG_GUTTER)
}

fn push_file_header(rows: &mut Vec<Row>, file: &DiffFile, is_current: bool, collapsed: bool) {
    let badge_text = match file.status {
        FileStatus::Added => " added    ",
        FileStatus::Deleted => " deleted  ",
        FileStatus::Renamed => " renamed  ",
        FileStatus::Binary => " binary   ",
        FileStatus::Modified => " modified ",
    };
    let badge_style = match file.status {
        FileStatus::Added => Style::default().fg(MOCHA.crust).bg(MOCHA.green),
        FileStatus::Deleted => Style::default().fg(MOCHA.crust).bg(MOCHA.red),
        FileStatus::Renamed => Style::default().fg(MOCHA.crust).bg(MOCHA.peach),
        FileStatus::Binary => Style::default().fg(MOCHA.crust).bg(MOCHA.overlay1),
        FileStatus::Modified => Style::default().fg(MOCHA.crust).bg(MOCHA.sapphire),
    }
    .add_modifier(Modifier::BOLD);

    let header_bg = if is_current {
        BG_FILE_HEADER_CURRENT
    } else {
        BG_FILE_HEADER
    };
    let path = file.display_path();
    let stats = format!("+{} -{}", file.additions(), file.deletions());
    let chevron = if collapsed { "▶" } else { "▼" };
    let cursor = if is_current { "►" } else { " " };

    rows.push(Row::blank(MOCHA.mantle));
    let mut spans: Vec<Span> = Vec::new();
    spans.push(Span::styled(
        format!(" {} {} ", cursor, chevron),
        Style::default()
            .fg(if is_current { MOCHA.peach } else { MOCHA.overlay1 })
            .bg(header_bg)
            .add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(badge_text, badge_style));
    spans.push(Span::styled(" ", Style::default().bg(header_bg)));
    spans.push(Span::styled(
        path,
        Style::default().fg(MOCHA.text).bg(header_bg).add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled("   ", Style::default().bg(header_bg)));
    spans.push(Span::styled(stats, Style::default().fg(MOCHA.subtext0).bg(header_bg)));
    if collapsed {
        spans.push(Span::styled("   ", Style::default().bg(header_bg)));
        spans.push(Span::styled(
            "(collapsed — Enter / Space to expand)",
            Style::default().fg(MOCHA.overlay1).bg(header_bg).add_modifier(Modifier::ITALIC),
        ));
    }
    rows.push(Row::from_spans(spans, header_bg));
}

fn push_hunk_header(rows: &mut Vec<Row>, old_start: usize, new_start: usize, heading: &str) {
    let header = format!(" @@ -{} +{} @@ {}", old_start, new_start, heading);
    rows.push(Row::from_spans(
        vec![Span::styled(
            header,
            Style::default().fg(MOCHA.lavender).bg(BG_HUNK_HEADER),
        )],
        BG_HUNK_HEADER,
    ));
}

// ---- split rendering ------------------------------------------------------

fn render_split(f: &mut Frame, view: &DiffView, files: &[DiffFile], area: Rect) {
    let total_w = area.width;
    if total_w < 30 {
        render_unified(f, view, files, area);
        return;
    }
    let half = total_w / 2;
    let left_area = Rect { x: area.x, y: area.y, width: half, height: area.height };
    let right_area = Rect {
        x: area.x + half,
        y: area.y,
        width: total_w - half,
        height: area.height,
    };

    let prev_starts: Vec<u16> = view.file_starts.borrow().clone();
    let current_idx = prev_starts
        .iter()
        .rposition(|&s| s <= view.scroll)
        .unwrap_or(0);

    let mut left: Vec<Row> = Vec::new();
    let mut right: Vec<Row> = Vec::new();
    let mut file_starts: Vec<u16> = Vec::with_capacity(files.len());

    for (idx, file) in files.iter().enumerate() {
        file_starts.push(left.len() as u16);
        let collapsed = view.file_collapsed.get(idx).copied().unwrap_or(false);
        let is_current = idx == current_idx;
        push_split_file_header(&mut left, &mut right, file, is_current, collapsed);
        if collapsed {
            left.push(Row::blank(MOCHA.mantle));
            right.push(Row::blank(MOCHA.mantle));
            continue;
        }
        if file.binary {
            left.push(Row::from_spans(
                vec![Span::styled("  (binary)", MOCHA.dim())],
                MOCHA.mantle,
            ));
            right.push(Row::blank(MOCHA.mantle));
            left.push(Row::blank(MOCHA.mantle));
            right.push(Row::blank(MOCHA.mantle));
            continue;
        }
        for hunk in &file.hunks {
            push_split_hunk_header(
                &mut left, &mut right, hunk.old_start, hunk.new_start, &hunk.heading,
            );
            let mut old_ln = hunk.old_start;
            let mut new_ln = hunk.new_start;
            for block in pair_changes(&hunk.lines) {
                match block {
                    ChangeBlock::Context(s) => {
                        left.push(split_context_row(Some(old_ln), &s));
                        right.push(split_context_row(Some(new_ln), &s));
                        old_ln += 1;
                        new_ln += 1;
                    }
                    ChangeBlock::Meta(s) => {
                        left.push(Row::from_spans(
                            vec![Span::styled(format!("    \\ {}", s), MOCHA.dim())],
                            MOCHA.mantle,
                        ));
                        right.push(empty_split_row());
                    }
                    ChangeBlock::Change { dels, adds } => {
                        let n = dels.len().max(adds.len());
                        let mut paired_dels: Vec<Vec<WordSeg>> = Vec::new();
                        let mut paired_adds: Vec<Vec<WordSeg>> = Vec::new();
                        if view.word_diff {
                            let pn = dels.len().min(adds.len());
                            for i in 0..pn {
                                let (l, r) = word_diff(&dels[i], &adds[i]);
                                paired_dels.push(l);
                                paired_adds.push(r);
                            }
                        }
                        for i in 0..n {
                            let del = dels.get(i).cloned();
                            let add = adds.get(i).cloned();
                            match (del, add) {
                                (Some(d), Some(a)) => {
                                    left.push(split_change_row(
                                        '-', Some(old_ln), &d, paired_dels.get(i).cloned(), false,
                                    ));
                                    right.push(split_change_row(
                                        '+', Some(new_ln), &a, paired_adds.get(i).cloned(), true,
                                    ));
                                    old_ln += 1;
                                    new_ln += 1;
                                }
                                (Some(d), None) => {
                                    left.push(split_change_row(
                                        '-', Some(old_ln), &d, None, false,
                                    ));
                                    right.push(empty_split_row());
                                    old_ln += 1;
                                }
                                (None, Some(a)) => {
                                    left.push(empty_split_row());
                                    right.push(split_change_row(
                                        '+', Some(new_ln), &a, None, true,
                                    ));
                                    new_ln += 1;
                                }
                                (None, None) => {}
                            }
                        }
                    }
                }
            }
            left.push(Row::blank(MOCHA.mantle));
            right.push(Row::blank(MOCHA.mantle));
        }
    }

    *view.file_starts.borrow_mut() = file_starts;

    let total = left.len().max(right.len());
    while left.len() < total { left.push(Row::blank(MOCHA.mantle)); }
    while right.len() < total { right.push(Row::blank(MOCHA.mantle)); }

    let visible = area.height;
    let max = (total as u16).saturating_sub(visible);
    view.max_scroll.set(max);
    let scroll = view.scroll.min(max);

    render_rows(f.buffer_mut(), &left, left_area, scroll, view.h_scroll);
    render_rows(f.buffer_mut(), &right, right_area, scroll, view.h_scroll);

    // Vertical divider between panes.
    if right_area.width > 0 {
        let div_style = Style::default().bg(MOCHA.crust);
        for y in right_area.top()..right_area.bottom() {
            f.buffer_mut()[(right_area.x, y)]
                .set_symbol(" ")
                .set_style(div_style);
        }
    }
}

fn split_context_row(ln: Option<usize>, body: &str) -> Row {
    let prefix = format!(" {:>5}   ", ln.map(|n| n.to_string()).unwrap_or_default());
    Row::from_spans(
        vec![
            Span::styled(prefix, gutter_style()),
            Span::styled(body.to_string(), Style::default().fg(MOCHA.text).bg(MOCHA.mantle)),
        ],
        MOCHA.mantle,
    )
}

fn split_change_row(
    sigil: char,
    ln: Option<usize>,
    body: &str,
    segs: Option<Vec<WordSeg>>,
    is_add: bool,
) -> Row {
    let bg = if is_add { BG_ADD } else { BG_DEL };
    let fg = if is_add { MOCHA.green } else { MOCHA.red };
    let prefix = format!(" {:>5} {} ", ln.map(|n| n.to_string()).unwrap_or_default(), sigil);
    let mut spans: Vec<Span> = Vec::new();
    spans.push(Span::styled(prefix, gutter_style().bg(bg)));
    push_word_diff_spans(&mut spans, body, segs, is_add, fg, bg);
    Row::from_spans(spans, bg)
}

fn empty_split_row() -> Row {
    Row::blank(MOCHA.crust)
}

fn push_split_file_header(
    left: &mut Vec<Row>,
    right: &mut Vec<Row>,
    file: &DiffFile,
    is_current: bool,
    collapsed: bool,
) {
    let badge_text = match file.status {
        FileStatus::Added => " added    ",
        FileStatus::Deleted => " deleted  ",
        FileStatus::Renamed => " renamed  ",
        FileStatus::Binary => " binary   ",
        FileStatus::Modified => " modified ",
    };
    let badge_style = match file.status {
        FileStatus::Added => Style::default().fg(MOCHA.crust).bg(MOCHA.green),
        FileStatus::Deleted => Style::default().fg(MOCHA.crust).bg(MOCHA.red),
        FileStatus::Renamed => Style::default().fg(MOCHA.crust).bg(MOCHA.peach),
        FileStatus::Binary => Style::default().fg(MOCHA.crust).bg(MOCHA.overlay1),
        FileStatus::Modified => Style::default().fg(MOCHA.crust).bg(MOCHA.sapphire),
    }
    .add_modifier(Modifier::BOLD);

    let header_bg = if is_current {
        BG_FILE_HEADER_CURRENT
    } else {
        BG_FILE_HEADER
    };
    let chevron = if collapsed { "▶" } else { "▼" };
    let cursor = if is_current { "►" } else { " " };
    let path = file.display_path();

    left.push(Row::blank(MOCHA.mantle));
    right.push(Row::blank(MOCHA.mantle));

    let mut lspans: Vec<Span> = Vec::new();
    lspans.push(Span::styled(
        format!(" {} {} ", cursor, chevron),
        Style::default()
            .fg(if is_current { MOCHA.peach } else { MOCHA.overlay1 })
            .bg(header_bg)
            .add_modifier(Modifier::BOLD),
    ));
    lspans.push(Span::styled(badge_text, badge_style));
    lspans.push(Span::styled(" ", Style::default().bg(header_bg)));
    lspans.push(Span::styled(
        path,
        Style::default().fg(MOCHA.text).bg(header_bg).add_modifier(Modifier::BOLD),
    ));
    if collapsed {
        lspans.push(Span::styled("   ", Style::default().bg(header_bg)));
        lspans.push(Span::styled(
            "(collapsed — Enter to expand)",
            Style::default().fg(MOCHA.overlay1).bg(header_bg).add_modifier(Modifier::ITALIC),
        ));
    }
    left.push(Row::from_spans(lspans, header_bg));

    let stats = format!("+{} -{}", file.additions(), file.deletions());
    right.push(Row::from_spans(
        vec![
            Span::styled(" ", Style::default().bg(header_bg)),
            Span::styled(stats, Style::default().fg(MOCHA.subtext0).bg(header_bg)),
        ],
        header_bg,
    ));
}

fn push_split_hunk_header(
    left: &mut Vec<Row>,
    right: &mut Vec<Row>,
    old_start: usize,
    new_start: usize,
    heading: &str,
) {
    let lh = format!(" @@ -{} @@ {}", old_start, heading);
    let rh = format!(" @@ +{} @@", new_start);
    let style = Style::default().fg(MOCHA.lavender).bg(BG_HUNK_HEADER);
    left.push(Row::from_spans(
        vec![Span::styled(lh, style)],
        BG_HUNK_HEADER,
    ));
    right.push(Row::from_spans(
        vec![Span::styled(rh, style)],
        BG_HUNK_HEADER,
    ));
}
