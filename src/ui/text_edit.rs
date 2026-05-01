use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::theme::MOCHA;

#[derive(Debug, Clone)]
pub struct TextEdit {
    pub text: String,
    pub cursor: usize,
}

impl TextEdit {
    pub fn new() -> Self {
        Self { text: String::new(), cursor: 0 }
    }

    pub fn from(s: impl Into<String>) -> Self {
        let text: String = s.into();
        let cursor = text.len();
        Self { text, cursor }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn insert(&mut self, c: char) {
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = self.text[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.text.replace_range(prev..self.cursor, "");
        self.cursor = prev;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        let next = self.text[self.cursor..]
            .char_indices()
            .nth(1)
            .map(|(i, _)| self.cursor + i)
            .unwrap_or(self.text.len());
        self.text.replace_range(self.cursor..next, "");
    }

    pub fn left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        self.cursor = self.text[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
    }

    pub fn right(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        self.cursor = self.text[self.cursor..]
            .char_indices()
            .nth(1)
            .map(|(i, _)| self.cursor + i)
            .unwrap_or(self.text.len());
    }

    pub fn home(&mut self) {
        self.cursor = self.text[..self.cursor]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
    }

    pub fn end(&mut self) {
        self.cursor = self.text[self.cursor..]
            .find('\n')
            .map(|i| self.cursor + i)
            .unwrap_or(self.text.len());
    }

    pub fn up(&mut self) {
        let cur_line_start = self.line_start(self.cursor);
        if cur_line_start == 0 {
            return;
        }
        let col_chars = self.text[cur_line_start..self.cursor].chars().count();
        let prev_line_start = self.line_start(cur_line_start - 1);
        let prev_line_end = cur_line_start - 1;
        self.cursor = char_offset_into_line(&self.text, prev_line_start, prev_line_end, col_chars);
    }

    pub fn down(&mut self) {
        let cur_line_start = self.line_start(self.cursor);
        let col_chars = self.text[cur_line_start..self.cursor].chars().count();
        let Some(nl) = self.text[self.cursor..].find('\n').map(|i| self.cursor + i) else {
            return;
        };
        let next_start = nl + 1;
        let next_end = self.text[next_start..]
            .find('\n')
            .map(|i| next_start + i)
            .unwrap_or(self.text.len());
        self.cursor = char_offset_into_line(&self.text, next_start, next_end, col_chars);
    }

    fn line_start(&self, byte_pos: usize) -> usize {
        self.text[..byte_pos]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0)
    }

    pub fn render(&self, focused: bool, style: Style) -> Vec<Line<'static>> {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let cursor = self.cursor.min(self.text.len());
        let mut byte_offset = 0usize;
        let mut placed = false;
        for line in self.text.split('\n') {
            let line_len = line.len();
            let line_end = byte_offset + line_len;
            if focused && !placed && cursor >= byte_offset && cursor <= line_end {
                let col = cursor - byte_offset;
                let safe_col = clamp_to_char_boundary(line, col);
                let (before, after) = line.split_at(safe_col);
                lines.push(Line::from(vec![
                    Span::styled(before.to_string(), style),
                    cursor_span(),
                    Span::styled(after.to_string(), style),
                ]));
                placed = true;
            } else {
                lines.push(Line::from(Span::styled(line.to_string(), style)));
            }
            byte_offset = line_end + 1;
        }
        if focused && !placed {
            lines.push(Line::from(cursor_span()));
        }
        lines
    }
}

fn cursor_span() -> Span<'static> {
    Span::styled("█", Style::default().fg(MOCHA.peach))
}

fn char_offset_into_line(text: &str, line_start: usize, line_end: usize, col_chars: usize) -> usize {
    let line = &text[line_start..line_end];
    let mut iter = line.char_indices();
    let mut last_byte = line.len();
    for (n, (byte, _)) in iter.by_ref().enumerate() {
        if n == col_chars {
            return line_start + byte;
        }
        last_byte = byte;
    }
    let _ = last_byte;
    line_start + line.len()
}

fn clamp_to_char_boundary(s: &str, col: usize) -> usize {
    if col >= s.len() {
        return s.len();
    }
    if s.is_char_boundary(col) {
        return col;
    }
    let mut i = col;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}
