// Unified-diff parser plus a small word-diff helper.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    Binary,
}

#[derive(Debug, Clone)]
pub struct DiffFile {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub status: FileStatus,
    pub hunks: Vec<Hunk>,
    pub binary: bool,
}

#[derive(Debug, Clone)]
pub struct Hunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub heading: String,
    pub lines: Vec<HunkLine>,
}

#[derive(Debug, Clone)]
pub enum HunkLine {
    Context(String),
    Add(String),
    Del(String),
    Meta(String),
}

impl DiffFile {
    pub fn display_path(&self) -> String {
        match (&self.old_path, &self.new_path) {
            (Some(o), Some(n)) if o != n => format!("{} → {}", o, n),
            (_, Some(n)) => n.clone(),
            (Some(o), _) => o.clone(),
            _ => String::new(),
        }
    }

    pub fn additions(&self) -> usize {
        self.hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .filter(|l| matches!(l, HunkLine::Add(_)))
            .count()
    }

    pub fn deletions(&self) -> usize {
        self.hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .filter(|l| matches!(l, HunkLine::Del(_)))
            .count()
    }
}

pub const TAB_WIDTH: usize = 4;

fn expand_tabs(s: &str) -> String {
    if !s.contains('\t') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut col = 0;
    for ch in s.chars() {
        if ch == '\t' {
            let spaces = TAB_WIDTH - (col % TAB_WIDTH);
            for _ in 0..spaces {
                out.push(' ');
            }
            col += spaces;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

pub fn parse(input: &str) -> Vec<DiffFile> {
    let mut files = Vec::new();
    let mut cur: Option<DiffFile> = None;
    let mut hunk: Option<Hunk> = None;
    let mut iter = input.split('\n').peekable();

    while let Some(raw) = iter.next() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);

        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(mut h) = hunk.take() {
                if let Some(f) = cur.as_mut() {
                    cleanup_trailing(&mut h);
                    f.hunks.push(h);
                }
            }
            if let Some(f) = cur.take() {
                files.push(f);
            }
            let (old, new) = parse_diff_paths(rest);
            cur = Some(DiffFile {
                old_path: old,
                new_path: new,
                status: FileStatus::Modified,
                hunks: Vec::new(),
                binary: false,
            });
            continue;
        }

        let Some(file) = cur.as_mut() else { continue };

        if line.starts_with("similarity index ") || line.starts_with("dissimilarity index ")
            || line.starts_with("index ") || line.starts_with("new mode ") || line.starts_with("old mode ")
            || line.starts_with("deleted file mode ") || line.starts_with("new file mode ")
            || line.starts_with("copy from ") || line.starts_with("copy to ")
        {
            if line.starts_with("new file mode ") {
                file.status = FileStatus::Added;
            } else if line.starts_with("deleted file mode ") {
                file.status = FileStatus::Deleted;
            }
            continue;
        }
        if let Some(p) = line.strip_prefix("rename from ") {
            file.status = FileStatus::Renamed;
            file.old_path = Some(p.to_string());
            continue;
        }
        if let Some(p) = line.strip_prefix("rename to ") {
            file.status = FileStatus::Renamed;
            file.new_path = Some(p.to_string());
            continue;
        }
        if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            file.binary = true;
            file.status = FileStatus::Binary;
            continue;
        }
        if let Some(p) = line.strip_prefix("--- ") {
            if p == "/dev/null" {
                file.old_path = None;
                file.status = FileStatus::Added;
            } else if file.old_path.is_none() {
                file.old_path = Some(strip_path_prefix(p));
            }
            continue;
        }
        if let Some(p) = line.strip_prefix("+++ ") {
            if p == "/dev/null" {
                file.new_path = None;
                file.status = FileStatus::Deleted;
            } else if file.new_path.is_none() {
                file.new_path = Some(strip_path_prefix(p));
            }
            continue;
        }

        if line.starts_with("@@") {
            if let Some(mut h) = hunk.take() {
                cleanup_trailing(&mut h);
                file.hunks.push(h);
            }
            if let Some(h) = parse_hunk_header(line) {
                hunk = Some(h);
            }
            continue;
        }

        let Some(h) = hunk.as_mut() else { continue };
        if let Some(rest) = line.strip_prefix('+') {
            h.lines.push(HunkLine::Add(expand_tabs(rest)));
        } else if let Some(rest) = line.strip_prefix('-') {
            h.lines.push(HunkLine::Del(expand_tabs(rest)));
        } else if let Some(rest) = line.strip_prefix(' ') {
            h.lines.push(HunkLine::Context(expand_tabs(rest)));
        } else if let Some(rest) = line.strip_prefix('\\') {
            h.lines.push(HunkLine::Meta(rest.trim().to_string()));
        } else if line.is_empty() {
            h.lines.push(HunkLine::Context(String::new()));
        }
    }

    if let Some(mut h) = hunk.take() {
        if let Some(f) = cur.as_mut() {
            cleanup_trailing(&mut h);
            f.hunks.push(h);
        }
    }
    if let Some(f) = cur.take() {
        files.push(f);
    }
    files
}

fn cleanup_trailing(_h: &mut Hunk) {
    // placeholder for any post-processing
}

fn parse_diff_paths(rest: &str) -> (Option<String>, Option<String>) {
    // "a/foo b/foo" — paths may contain spaces if quoted, but GitHub uses unquoted ASCII typically.
    // Split heuristically by " b/" to be tolerant of spaces in 'a/' paths.
    if let Some(mid) = rest.find(" b/") {
        let a = &rest[..mid];
        let b = &rest[mid + 1..];
        return (Some(strip_path_prefix(a)), Some(strip_path_prefix(b)));
    }
    let mut parts = rest.split_whitespace();
    let a = parts.next().map(strip_path_prefix);
    let b = parts.next().map(strip_path_prefix);
    (a, b)
}

fn strip_path_prefix<S: AsRef<str>>(s: S) -> String {
    let s = s.as_ref().trim();
    let s = s
        .strip_prefix("\"a/")
        .or_else(|| s.strip_prefix("\"b/"))
        .map(|x| x.trim_end_matches('"').to_string())
        .unwrap_or_else(|| s.to_string());
    s.strip_prefix("a/")
        .or_else(|| s.strip_prefix("b/"))
        .map(|x| x.to_string())
        .unwrap_or(s)
}

fn parse_hunk_header(line: &str) -> Option<Hunk> {
    // @@ -ostart,ocount +nstart,ncount @@ heading
    let body = line.strip_prefix("@@").unwrap_or(line);
    let close = body.find("@@")?;
    let nums = body[..close].trim();
    let heading = body[close + 2..].trim_start_matches(' ').to_string();
    let mut parts = nums.split_whitespace();
    let old = parts.next()?;
    let new = parts.next()?;
    let (os, oc) = parse_range(old.strip_prefix('-')?);
    let (ns, nc) = parse_range(new.strip_prefix('+')?);
    Some(Hunk {
        old_start: os,
        old_count: oc,
        new_start: ns,
        new_count: nc,
        heading,
        lines: Vec::new(),
    })
}

fn parse_range(s: &str) -> (usize, usize) {
    let mut it = s.split(',');
    let start: usize = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let count: usize = it.next().and_then(|x| x.parse().ok()).unwrap_or(1);
    (start, count)
}

// --- word diff ---

#[derive(Debug, Clone)]
pub enum WordSeg {
    Same(String),
    Add(String),
    Del(String),
}

pub fn tokenize(s: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let is_word = c.is_ascii_alphanumeric() || c == b'_';
        let mut j = i + 1;
        while j < bytes.len() {
            let cc = bytes[j];
            let cc_word = cc.is_ascii_alphanumeric() || cc == b'_';
            if cc_word != is_word { break; }
            // also break on whitespace boundary so each space chunk is its own token
            if !is_word && (cc == b' ') != (c == b' ') { break; }
            j += 1;
        }
        // SAFETY: we only split at ASCII boundaries above, so utf-8 stays intact.
        out.push(std::str::from_utf8(&bytes[i..j]).unwrap_or(""));
        i = j;
    }
    out
}

pub fn word_diff(a: &str, b: &str) -> (Vec<WordSeg>, Vec<WordSeg>) {
    let at = tokenize(a);
    let bt = tokenize(b);
    let m = at.len();
    let n = bt.len();
    // Bound LCS work — fall back to whole-line replacement on very long lines.
    if m * n > 40_000 {
        return (
            vec![WordSeg::Del(a.to_string())],
            vec![WordSeg::Add(b.to_string())],
        );
    }
    // LCS DP
    let mut dp = vec![vec![0u32; n + 1]; m + 1];
    for i in 0..m {
        for j in 0..n {
            dp[i + 1][j + 1] = if at[i] == bt[j] {
                dp[i][j] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    // Backtrack to produce ops
    let mut ops: Vec<(char, &str, &str)> = Vec::new(); // ('=', a_tok, b_tok), ('-', a_tok, ""), ('+', "", b_tok)
    let mut i = m;
    let mut j = n;
    while i > 0 && j > 0 {
        if at[i - 1] == bt[j - 1] {
            ops.push(('=', at[i - 1], bt[j - 1]));
            i -= 1;
            j -= 1;
        } else if dp[i - 1][j] >= dp[i][j - 1] {
            ops.push(('-', at[i - 1], ""));
            i -= 1;
        } else {
            ops.push(('+', "", bt[j - 1]));
            j -= 1;
        }
    }
    while i > 0 {
        ops.push(('-', at[i - 1], ""));
        i -= 1;
    }
    while j > 0 {
        ops.push(('+', "", bt[j - 1]));
        j -= 1;
    }
    ops.reverse();

    let lcs = dp[m][n] as usize;
    let common_total: usize = ops
        .iter()
        .filter(|(t, _, _)| *t == '=')
        .map(|(_, s, _)| s.chars().count())
        .sum();
    let total = a.chars().count().max(b.chars().count()).max(1);
    // If too little is shared, treat it as a full-line replace to avoid noise.
    if lcs == 0 || (common_total * 4) < total {
        return (
            vec![WordSeg::Del(a.to_string())],
            vec![WordSeg::Add(b.to_string())],
        );
    }

    let mut left: Vec<WordSeg> = Vec::new();
    let mut right: Vec<WordSeg> = Vec::new();
    for (op, atok, btok) in ops {
        match op {
            '=' => {
                push_same(&mut left, atok);
                push_same(&mut right, btok);
            }
            '-' => push_del(&mut left, atok),
            '+' => push_add(&mut right, btok),
            _ => {}
        }
    }
    (left, right)
}

fn push_same(v: &mut Vec<WordSeg>, s: &str) {
    if let Some(WordSeg::Same(last)) = v.last_mut() {
        last.push_str(s);
        return;
    }
    v.push(WordSeg::Same(s.to_string()));
}
fn push_add(v: &mut Vec<WordSeg>, s: &str) {
    if let Some(WordSeg::Add(last)) = v.last_mut() {
        last.push_str(s);
        return;
    }
    v.push(WordSeg::Add(s.to_string()));
}
fn push_del(v: &mut Vec<WordSeg>, s: &str) {
    if let Some(WordSeg::Del(last)) = v.last_mut() {
        last.push_str(s);
        return;
    }
    v.push(WordSeg::Del(s.to_string()));
}

// Pair up consecutive Del/Add runs inside a hunk, returning (dels, adds) groups
// with matching indices. Unmatched lines come back as one-sided pairs.
pub fn pair_changes(lines: &[HunkLine]) -> Vec<ChangeBlock> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        match &lines[i] {
            HunkLine::Context(s) => {
                out.push(ChangeBlock::Context(s.clone()));
                i += 1;
            }
            HunkLine::Meta(s) => {
                out.push(ChangeBlock::Meta(s.clone()));
                i += 1;
            }
            HunkLine::Del(_) | HunkLine::Add(_) => {
                let mut dels = Vec::new();
                let mut adds = Vec::new();
                while i < lines.len() {
                    match &lines[i] {
                        HunkLine::Del(s) if adds.is_empty() => {
                            dels.push(s.clone());
                            i += 1;
                        }
                        HunkLine::Add(s) => {
                            adds.push(s.clone());
                            i += 1;
                        }
                        _ => break,
                    }
                }
                out.push(ChangeBlock::Change { dels, adds });
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
pub enum ChangeBlock {
    Context(String),
    Meta(String),
    Change { dels: Vec<String>, adds: Vec<String> },
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "diff --git a/foo.txt b/foo.txt
index 1111111..2222222 100644
--- a/foo.txt
+++ b/foo.txt
@@ -1,4 +1,5 @@
 alpha
-bravo
+bravo two
 charlie
+delta
 echo
diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/new.txt
@@ -0,0 +1,2 @@
+hello
+world
";

    #[test]
    fn parses_basic_diff() {
        let files = parse(SAMPLE);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].new_path.as_deref(), Some("foo.txt"));
        assert_eq!(files[0].status, FileStatus::Modified);
        assert_eq!(files[0].hunks.len(), 1);
        assert_eq!(files[0].additions(), 2);
        assert_eq!(files[0].deletions(), 1);
        assert_eq!(files[1].status, FileStatus::Added);
        assert_eq!(files[1].additions(), 2);
    }

    #[test]
    fn word_diff_highlights_changed_word() {
        let (l, r) = word_diff("hello world", "hello WORLD");
        let l_text: String = l.iter().map(|s| match s { WordSeg::Same(x) => x.clone(), WordSeg::Del(x) => x.clone(), WordSeg::Add(x) => x.clone() }).collect();
        let r_text: String = r.iter().map(|s| match s { WordSeg::Same(x) => x.clone(), WordSeg::Del(x) => x.clone(), WordSeg::Add(x) => x.clone() }).collect();
        assert_eq!(l_text, "hello world");
        assert_eq!(r_text, "hello WORLD");
        // expect at least one Same segment ("hello ")
        assert!(l.iter().any(|s| matches!(s, WordSeg::Same(_))));
    }

    #[test]
    fn pair_changes_groups_dels_then_adds() {
        let lines = vec![
            HunkLine::Context("ctx".into()),
            HunkLine::Del("a".into()),
            HunkLine::Del("b".into()),
            HunkLine::Add("A".into()),
            HunkLine::Add("B".into()),
            HunkLine::Context("end".into()),
        ];
        let blocks = pair_changes(&lines);
        assert_eq!(blocks.len(), 3);
        match &blocks[1] {
            ChangeBlock::Change { dels, adds } => {
                assert_eq!(dels.len(), 2);
                assert_eq!(adds.len(), 2);
            }
            _ => panic!("expected Change"),
        }
    }
}
