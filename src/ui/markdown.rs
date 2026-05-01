use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::theme::MOCHA;

pub fn render(md: &str) -> Vec<Line<'static>> {
    let parser = Parser::new(md);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut current: Vec<Span<'static>> = Vec::new();
    let mut style = base_style();
    let mut style_stack: Vec<Style> = Vec::new();
    let mut in_code_block = false;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut quote_depth: usize = 0;
    let mut last_was_blank = true;

    let blank_line = |lines: &mut Vec<Line<'static>>, last_was_blank: &mut bool| {
        if !*last_was_blank {
            lines.push(Line::from(""));
            *last_was_blank = true;
        }
    };

    let commit = |lines: &mut Vec<Line<'static>>,
                  current: &mut Vec<Span<'static>>,
                  last_was_blank: &mut bool| {
        if !current.is_empty() {
            lines.push(Line::from(std::mem::take(current)));
            *last_was_blank = false;
        }
    };

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    commit(&mut lines, &mut current, &mut last_was_blank);
                    blank_line(&mut lines, &mut last_was_blank);
                    let prefix = match level {
                        HeadingLevel::H1 => "# ",
                        HeadingLevel::H2 => "## ",
                        HeadingLevel::H3 => "### ",
                        HeadingLevel::H4 => "#### ",
                        HeadingLevel::H5 => "##### ",
                        HeadingLevel::H6 => "###### ",
                    };
                    current.push(Span::styled(prefix, Style::default().fg(MOCHA.peach)));
                    style_stack.push(style);
                    style = match level {
                        HeadingLevel::H1 => {
                            Style::default().fg(MOCHA.lavender).add_modifier(Modifier::BOLD)
                        }
                        HeadingLevel::H2 => {
                            Style::default().fg(MOCHA.mauve).add_modifier(Modifier::BOLD)
                        }
                        _ => Style::default().fg(MOCHA.pink).add_modifier(Modifier::BOLD),
                    };
                }
                Tag::Paragraph => {}
                Tag::Strong => {
                    style_stack.push(style);
                    style = style.add_modifier(Modifier::BOLD);
                }
                Tag::Emphasis => {
                    style_stack.push(style);
                    style = style.add_modifier(Modifier::ITALIC);
                }
                Tag::Strikethrough => {
                    style_stack.push(style);
                    style = style.add_modifier(Modifier::CROSSED_OUT);
                }
                Tag::Link { dest_url, .. } => {
                    style_stack.push(style);
                    style = Style::default()
                        .fg(MOCHA.sapphire)
                        .add_modifier(Modifier::UNDERLINED);
                    let _ = dest_url;
                }
                Tag::Image { dest_url, .. } => {
                    current.push(Span::styled(
                        format!("[image: {}]", dest_url),
                        Style::default().fg(MOCHA.overlay1),
                    ));
                }
                Tag::CodeBlock(kind) => {
                    commit(&mut lines, &mut current, &mut last_was_blank);
                    blank_line(&mut lines, &mut last_was_blank);
                    in_code_block = true;
                    if let CodeBlockKind::Fenced(lang) = kind {
                        if !lang.is_empty() {
                            lines.push(Line::from(Span::styled(
                                format!("  {}", lang),
                                Style::default().fg(MOCHA.overlay1),
                            )));
                            last_was_blank = false;
                        }
                    }
                }
                Tag::List(start) => list_stack.push(start),
                Tag::Item => {
                    commit(&mut lines, &mut current, &mut last_was_blank);
                    let depth = list_stack.len().saturating_sub(1);
                    let indent = "  ".repeat(depth);
                    let marker = match list_stack.last() {
                        Some(Some(n)) => format!("{}{}. ", indent, n),
                        Some(None) | None => format!("{}• ", indent),
                    };
                    if let Some(Some(n)) = list_stack.last_mut() {
                        *n += 1;
                    }
                    current.push(Span::styled(marker, Style::default().fg(MOCHA.peach)));
                }
                Tag::BlockQuote(_) => {
                    quote_depth += 1;
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    commit(&mut lines, &mut current, &mut last_was_blank);
                    blank_line(&mut lines, &mut last_was_blank);
                    style = style_stack.pop().unwrap_or_else(base_style);
                }
                TagEnd::Paragraph => {
                    commit(&mut lines, &mut current, &mut last_was_blank);
                    blank_line(&mut lines, &mut last_was_blank);
                }
                TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link => {
                    style = style_stack.pop().unwrap_or_else(base_style);
                }
                TagEnd::CodeBlock => {
                    commit(&mut lines, &mut current, &mut last_was_blank);
                    blank_line(&mut lines, &mut last_was_blank);
                    in_code_block = false;
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                    if list_stack.is_empty() {
                        blank_line(&mut lines, &mut last_was_blank);
                    }
                }
                TagEnd::Item => {
                    commit(&mut lines, &mut current, &mut last_was_blank);
                }
                TagEnd::BlockQuote(_) => {
                    quote_depth = quote_depth.saturating_sub(1);
                }
                _ => {}
            },
            Event::Text(text) => {
                let text = sanitize(&text);
                if in_code_block {
                    let cb_style = Style::default().fg(MOCHA.green).bg(MOCHA.surface0);
                    for (i, line) in text.split('\n').enumerate() {
                        if i > 0 {
                            commit(&mut lines, &mut current, &mut last_was_blank);
                        }
                        current.push(Span::styled(format!("  {}", line), cb_style));
                    }
                } else if quote_depth > 0 {
                    let prefix: String = "│ ".repeat(quote_depth);
                    if current.is_empty() {
                        current.push(Span::styled(prefix, Style::default().fg(MOCHA.overlay1)));
                    }
                    current.push(Span::styled(text, Style::default().fg(MOCHA.subtext0)));
                } else {
                    current.push(Span::styled(text, style));
                }
            }
            Event::Code(code) => {
                current.push(Span::styled(
                    format!(" {} ", sanitize(&code)),
                    Style::default().fg(MOCHA.green).bg(MOCHA.surface0),
                ));
            }
            Event::SoftBreak => {
                current.push(Span::raw(" "));
            }
            Event::HardBreak => {
                commit(&mut lines, &mut current, &mut last_was_blank);
            }
            Event::Rule => {
                commit(&mut lines, &mut current, &mut last_was_blank);
                lines.push(Line::from(Span::styled(
                    "─".repeat(40),
                    Style::default().fg(MOCHA.overlay0),
                )));
                last_was_blank = false;
                blank_line(&mut lines, &mut last_was_blank);
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                current.push(Span::styled(
                    marker,
                    Style::default().fg(if checked { MOCHA.green } else { MOCHA.overlay1 }),
                ));
            }
            Event::Html(_) | Event::InlineHtml(_) => {}
            _ => {}
        }
    }
    if !current.is_empty() {
        lines.push(Line::from(current));
    }
    while matches!(lines.last(), Some(l) if l.spans.is_empty()) {
        lines.pop();
    }
    lines
}

fn base_style() -> Style {
    Style::default().fg(MOCHA.text)
}

fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\r' => {}
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}
