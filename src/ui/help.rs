pub struct Group<'a> {
    pub title: &'a str,
    pub items: &'a [(&'a str, &'a str)],
}

pub const GROUPS: &[Group<'static>] = &[
    Group {
        title: "Global",
        items: &[
            ("j k ↓ ↑", "navigate"),
            ("h l ← →", "pane left / right · back / forward"),
            ("g g", "top of list"),
            ("G", "bottom of list"),
            ("PgUp PgDn", "snap to edge, then cycle"),
            ("Ctrl+u Ctrl+d", "page up / down"),
            ("/  f", "filter — pills + fuzzy text"),
            ("Ctrl+a/l/r/m/d/u", "in filter: insert pill (author/label/…)"),
            (":", "command palette"),
            ("t", "new tab"),
            ("1–9", "switch tab"),
            ("x", "close tab"),
            ("R", "hard refresh"),
            ("L", "load older PRs / issues (next page)"),
            (".", "show / hide closed PRs and issues"),
            ("~  ?", "this help"),
            ("q  Ctrl+C", "quit"),
        ],
    },
    Group {
        title: "Repos pane",
        items: &[
            ("enter / l", "enter repo"),
            (",", "pin / unpin"),
            ("s", "star / unstar"),
            ("o", "open repo in browser"),
            ("c d", "print local repo path (cd)"),
        ],
    },
    Group {
        title: "Repo views",
        items: &[
            ("Tab", "cycle PRs → Issues → README"),
            ("p", "switch to PRs"),
            ("i", "switch to Issues"),
            ("n", "new PR / new Issue (depends on view)"),
            ("enter", "open detail"),
        ],
    },
    Group {
        title: "PRs (middle pane or detail)",
        items: &[
            ("m", "merge (open PRs only)"),
            ("a", "approve (open PRs only)"),
            ("A", "request changes (open PRs only)"),
            ("c", "comment"),
            ("d", "diff in pager"),
            ("r", "rename title"),
            ("D", "close PR (open only)"),
            ("U", "reopen (closed PRs; merged are read-only)"),
            ("o", "open in browser"),
            ("y", "yank URL"),
            ("q  Esc  h", "back (detail only)"),
        ],
    },
    Group {
        title: "Issues (middle pane or detail)",
        items: &[
            ("c", "comment"),
            ("r", "rename title"),
            ("D", "close issue (open only)"),
            ("U", "reopen (closed only)"),
            ("o", "open in browser"),
            ("y", "yank URL"),
        ],
    },
    Group {
        title: "Merge dialog",
        items: &[
            ("y / enter", "confirm"),
            ("s", "squash"),
            ("m", "merge commit"),
            ("r", "rebase"),
            ("n / Esc", "cancel"),
        ],
    },
];
