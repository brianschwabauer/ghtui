use chrono::{DateTime, NaiveDate, Utc};
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

use crate::models::{ReleaseEntry, ReleaseKind};

/// Parses a CHANGELOG-style markdown document into a list of release entries.
/// Recognizes Keep-a-Changelog headings (`## [1.4.2] - 2025-08-12`) and looser
/// semver headings (`## v1.4.2 (2025-08-12)`). Each entry's body is the
/// markdown slice between its heading and the next same-level heading.
pub fn parse(repo_id: i64, repo_full_name: &str, source_url: &str, md: &str) -> Vec<ReleaseEntry> {
    let mut headings: Vec<HeadingHit> = Vec::new();
    let mut current: Option<HeadingHit> = None;
    let mut text_buf = String::new();

    let parser = Parser::new(md);
    let mut byte_offsets: Vec<usize> = Vec::new();
    for (event, range) in parser.into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                text_buf.clear();
                if matches!(level, HeadingLevel::H2 | HeadingLevel::H3) {
                    current = Some(HeadingHit {
                        text: String::new(),
                        start: range.start,
                        end: range.end,
                        level,
                    });
                }
            }
            Event::End(TagEnd::Heading(level)) => {
                if let Some(mut h) = current.take() {
                    h.level = level;
                    h.text = text_buf.trim().to_string();
                    h.end = range.end;
                    if !h.text.is_empty() {
                        byte_offsets.push(h.start);
                        headings.push(h);
                    }
                }
                text_buf.clear();
            }
            Event::Text(s) | Event::Code(s) => {
                if current.is_some() {
                    text_buf.push_str(&s);
                }
            }
            _ => {}
        }
    }

    let mut out = Vec::new();
    for (i, h) in headings.iter().enumerate() {
        let Some((version, date)) = parse_version_and_date(&h.text) else {
            continue;
        };
        let body_start = h.end;
        let body_end = headings
            .iter()
            .skip(i + 1)
            .find(|n| n.level <= h.level)
            .map(|n| n.start)
            .unwrap_or(md.len());
        let body = md
            .get(body_start..body_end)
            .unwrap_or("")
            .trim_matches(|c: char| c.is_whitespace())
            .to_string();
        out.push(ReleaseEntry {
            repo_id,
            repo_full_name: repo_full_name.to_string(),
            kind: ReleaseKind::Changelog,
            title: Some(h.text.clone()),
            version: Some(version.clone()),
            body,
            published_at: date,
            url: source_url.to_string(),
            external_id: version,
            is_prerelease: false,
        });
    }
    out
}

struct HeadingHit {
    text: String,
    start: usize,
    end: usize,
    level: HeadingLevel,
}

/// Pulls a version + optional date out of a heading like:
///   "[1.4.2] - 2025-08-12"
///   "v1.4.2 (2025-08-12)"
///   "1.4.2"
///   "Unreleased"
fn parse_version_and_date(s: &str) -> Option<(String, Option<DateTime<Utc>>)> {
    let trimmed = s.trim();
    // Skip headings that are clearly not version markers ("Changelog", "Notable
    // changes", etc.). We require either a digit, a leading 'v' before a digit,
    // or the literal word "Unreleased".
    let lower = trimmed.to_ascii_lowercase();
    let bytes = trimmed.as_bytes();
    let starts_with_bracket_or_digit = bytes.first().map_or(false, |&b| {
        b == b'[' || b.is_ascii_digit() || b == b'v' || b == b'V'
    });
    if !starts_with_bracket_or_digit && !lower.contains("unreleased") {
        return None;
    }

    let mut version = String::new();
    let mut rest = trimmed;
    if let Some(stripped) = trimmed.strip_prefix('[') {
        if let Some(end) = stripped.find(']') {
            version = stripped[..end].trim().to_string();
            rest = &stripped[end + 1..];
        }
    } else {
        let mut iter = trimmed.char_indices();
        if let Some((_, c)) = iter.next() {
            if c == 'v' || c == 'V' {
                version.push(c);
            } else if c.is_ascii_digit() {
                version.push(c);
            } else if !lower.contains("unreleased") {
                return None;
            } else {
                version.push_str("Unreleased");
                rest = &trimmed[c.len_utf8()..];
                let date = find_date(rest);
                return Some((version, date));
            }
        }
        for (i, c) in iter {
            if c.is_ascii_digit() || c == '.' || c == '-' || c == '_' {
                version.push(c);
            } else if c.is_ascii_alphabetic() && version.chars().any(|v| v.is_ascii_digit()) {
                version.push(c);
            } else if version.chars().any(|v| v.is_ascii_digit()) {
                rest = &trimmed[i..];
                break;
            } else {
                return None;
            }
        }
    }

    if version.is_empty() {
        return None;
    }
    let date = find_date(rest);
    Some((version, date))
}

fn find_date(s: &str) -> Option<DateTime<Utc>> {
    // Look for ISO-style YYYY-MM-DD anywhere in the remaining text.
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 10 <= bytes.len() {
        if bytes[i].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
            && bytes[i + 4] == b'-'
            && bytes[i + 5].is_ascii_digit()
            && bytes[i + 6].is_ascii_digit()
            && bytes[i + 7] == b'-'
            && bytes[i + 8].is_ascii_digit()
            && bytes[i + 9].is_ascii_digit()
        {
            if let Ok(d) = NaiveDate::parse_from_str(&s[i..i + 10], "%Y-%m-%d") {
                return d.and_hms_opt(0, 0, 0).map(|dt| {
                    chrono::DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc)
                });
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keep_a_changelog() {
        let md = "# Changelog\n\n## [1.4.2] - 2025-08-12\n### Fixed\n- bug\n\n## [1.4.1] - 2025-07-01\n- thing\n";
        let entries = parse(0, "owner/repo", "https://example/CHANGELOG.md", md);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].version.as_deref(), Some("1.4.2"));
        assert!(entries[0].published_at.is_some());
        assert!(entries[0].body.contains("bug"));
        assert_eq!(entries[1].version.as_deref(), Some("1.4.1"));
    }

    #[test]
    fn parses_loose_semver_with_paren_date() {
        let md = "## v1.4.2 (2025-08-12)\nstuff\n\n## 1.4.1\nthing\n";
        let entries = parse(0, "owner/repo", "https://example/CHANGELOG.md", md);
        assert_eq!(entries.len(), 2);
        assert!(entries[0].version.as_ref().unwrap().contains("1.4.2"));
        assert!(entries[0].published_at.is_some());
        assert_eq!(entries[1].version.as_deref(), Some("1.4.1"));
        assert!(entries[1].published_at.is_none());
    }

    #[test]
    fn skips_non_version_headings() {
        let md = "## Notable changes\n\n## [Unreleased]\n\n## 2.0.0 - 2025-01-01\n";
        let entries = parse(0, "owner/repo", "u", md);
        // Unreleased + 2.0.0 — Notable changes is skipped.
        assert!(entries.iter().any(|e| e.version.as_deref() == Some("2.0.0")));
        assert!(entries.iter().any(|e| e.version.as_deref() == Some("Unreleased")));
        assert_eq!(entries.len(), 2);
    }
}
