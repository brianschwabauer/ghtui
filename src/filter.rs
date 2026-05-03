use crate::app::RepoView;

const PR_QUALIFIERS: &[&str] = &[
    "author",
    "assignee",
    "mentions",
    "involves",
    "review-requested",
    "reviewed-by",
    "commenter",
    "label",
    "milestone",
    "head",
    "base",
    "draft",
    "is",
    "comments",
    "created",
    "updated",
    "merged",
    "closed",
    "in",
    "no",
    "team",
];

const ISSUE_QUALIFIERS: &[&str] = &[
    "author",
    "assignee",
    "mentions",
    "involves",
    "commenter",
    "label",
    "milestone",
    "is",
    "linked",
    "comments",
    "created",
    "updated",
    "closed",
    "in",
    "no",
    "team",
];

pub fn known_qualifier(name: &str, view: RepoView) -> bool {
    let table: &[&str] = match view {
        RepoView::Issues => ISSUE_QUALIFIERS,
        _ => PR_QUALIFIERS,
    };
    table.iter().any(|q| q.eq_ignore_ascii_case(name))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pill {
    pub qualifier: String,
    pub negated: bool,
    pub value: String,
}

impl Pill {
    pub fn new(qualifier: impl Into<String>, value: impl Into<String>) -> Self {
        Pill { qualifier: qualifier.into(), negated: false, value: value.into() }
    }

    pub fn render_text(&self) -> String {
        let prefix = if self.negated { "-" } else { "" };
        if self.value.contains(' ') || self.value.contains(':') {
            format!("{}{}:\"{}\"", prefix, self.qualifier, self.value)
        } else {
            format!("{}{}:{}", prefix, self.qualifier, self.value)
        }
    }

    pub fn to_search_token(&self) -> String {
        let prefix = if self.negated { "-" } else { "" };
        if self.value.is_empty() {
            return String::new();
        }
        if self.value.contains(' ') {
            format!("{}{}:\"{}\"", prefix, self.qualifier, self.value)
        } else {
            format!("{}{}:{}", prefix, self.qualifier, self.value)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct FilterState {
    pub pills: Vec<Pill>,
    pub query: String,
}

impl FilterState {
    pub fn is_empty(&self) -> bool {
        self.pills.is_empty() && self.query.is_empty()
    }

    pub fn search_query(&self) -> String {
        self.pills
            .iter()
            .map(|p| p.to_search_token())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn add_pill(&mut self, pill: Pill) {
        self.pills.push(pill);
    }

    pub fn pop_pill(&mut self) -> Option<Pill> {
        self.pills.pop()
    }
}

pub fn parse_token(token: &str, view: RepoView) -> Option<Pill> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (negated, rest) = match trimmed.strip_prefix('-') {
        Some(s) => (true, s),
        None => (false, trimmed),
    };
    let (qual, val) = rest.split_once(':')?;
    if qual.is_empty() || val.is_empty() {
        return None;
    }
    if !known_qualifier(qual, view) {
        return None;
    }
    let value = if val.starts_with('"') && val.ends_with('"') && val.len() >= 2 {
        val[1..val.len() - 1].to_string()
    } else {
        val.to_string()
    };
    Some(Pill { qualifier: qual.to_lowercase(), negated, value })
}

pub fn split_input(input: &str) -> (Vec<String>, String) {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            in_quotes = !in_quotes;
            current.push(c);
        } else if c == ' ' && !in_quotes {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    (tokens, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simple() {
        let p = parse_token("label:bug", RepoView::Prs).unwrap();
        assert_eq!(p.qualifier, "label");
        assert_eq!(p.value, "bug");
        assert!(!p.negated);
    }

    #[test]
    fn parses_negated() {
        let p = parse_token("-label:wip", RepoView::Prs).unwrap();
        assert!(p.negated);
        assert_eq!(p.value, "wip");
    }

    #[test]
    fn parses_quoted() {
        let p = parse_token(r#"label:"good first issue""#, RepoView::Prs).unwrap();
        assert_eq!(p.value, "good first issue");
    }

    #[test]
    fn rejects_unknown_qualifier() {
        assert!(parse_token("foo:bar", RepoView::Prs).is_none());
    }

    #[test]
    fn round_trip_render() {
        let p = Pill { qualifier: "label".into(), negated: false, value: "good first issue".into() };
        assert_eq!(p.render_text(), r#"label:"good first issue""#);
    }
}
