//! The index of a run, `index.md` beside the markdown outlines: one line
//! for each outline, so a reader of the folder, such as an agent, knows
//! which crates the run chose, which it followed into, and how large each
//! outline is, and then which outlines use which.

use std::fmt::Write as _;

use crate::html::document::instability;
use crate::md::slop::{code, outline_url};

/// The index's file name in the markdown folder.
pub(crate) const FILE: &str = "index.md";

/// The index's first line, its heading.
pub(crate) const HEADING: &str = "# Outlines";

/// How the index's third line starts. With the heading it marks an index,
/// so a run can remove one that an earlier release left in another folder.
pub(crate) const OPENING: &str = "Each markdown outline of the run:";

/// One outline of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The output stem, shared by the markdown file and the HTML page.
    pub(crate) stem: String,
    /// The crate's folder below the base of the run, with forward slashes.
    pub(crate) dir: String,
    /// True when the run reached the crate through a path dependency.
    pub(crate) followed: bool,
    /// The size of the markdown outline.
    pub(crate) bytes: usize,
    /// The stems of the other outlines whose items its production code
    /// uses, each with how many distinct items, in target order.
    pub(crate) uses: Vec<(String, usize)>,
    /// The stems of the other outlines whose production code uses its
    /// items, each with how many distinct items, in target order.
    pub(crate) used_by: Vec<(String, usize)>,
}

/// Renders the index, one line per entry in the order given, then the
/// uses between outlines when some outline uses another.
pub(crate) fn render(entries: &[Entry]) -> String {
    let mut out = format!(
        "{HEADING}\n\n\
         {OPENING} its crate's folder, whether the run \
         selected the crate or followed a path dependency to it, and its size. \
         Each has an HTML page of the same name in `../index.html`.\n\n",
    );
    for entry in entries {
        let how = if entry.followed {
            "followed"
        } else {
            "selected"
        };
        let _ = writeln!(
            out,
            "- [{label}.md]({url}): {dir}, {how}, {kb} KB",
            label = label(&entry.stem),
            url = outline_url(&entry.stem),
            dir = code(&entry.dir),
            kb = entry.bytes.div_ceil(1024),
        );
    }
    if crosses(entries) {
        out.push_str(
            "\n## Uses between outlines\n\n\
             Each outline whose production code uses items of another, or whose items \
             another uses, with how many distinct items, and its instability, \
             `fan_out / (fan_in + fan_out)`, counting outlines. A use counts for the \
             crate that declares the item when the using crate depends on it, else for \
             the first of its dependencies in the list that re-exports the item by name, \
             else for the crate that declares it.\n\n",
        );
        for entry in entries {
            uses_line(&mut out, entry);
        }
    }
    out
}

/// Keep the filename literal inside the link. Underscores inside words
/// cannot open or close emphasis, so ordinary Rust names stay readable.
fn label(stem: &str) -> String {
    let mut out = String::with_capacity(stem.len());
    let mut chars = stem.chars().peekable();
    let mut after_word = false;
    while let Some(c) = chars.next() {
        if matches!(
            c,
            '[' | ']' | '\\' | '`' | '*' | '~' | '<' | '>' | '&' | '$' | '|'
        ) || (c == '_' && !(after_word && chars.peek().is_some_and(|c| c.is_alphanumeric())))
        {
            out.push('\\');
        }
        out.push(c);
        after_word = c.is_alphanumeric();
    }
    out
}

/// Tells whether some outline uses another.
fn crosses(entries: &[Entry]) -> bool {
    entries.iter().any(|entry| !entry.uses.is_empty())
}

/// Appends an entry's line among the uses between outlines when it uses
/// another outline or another uses it: its name, the outlines it uses, and
/// the outlines that use it, each with how many items and a clause left out
/// when its list is empty, then its instability.
fn uses_line(out: &mut String, entry: &Entry) {
    if entry.uses.is_empty() && entry.used_by.is_empty() {
        return;
    }
    let _ = write!(out, "- {}", code(&entry.stem));
    for (label, others) in [("uses", &entry.uses), ("used by", &entry.used_by)] {
        if others.is_empty() {
            continue;
        }
        let _ = write!(out, " {label} ");
        for (i, (stem, n)) in others.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let noun = if *n == 1 { "item" } else { "items" };
            let _ = write!(out, "{} ({n} {noun})", code(stem));
        }
        out.push(';');
    }
    let instability = instability(entry.used_by.len(), entry.uses.len());
    let _ = writeln!(out, " instability {instability}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_outline_gets_one_line_with_its_folder_its_role_and_its_size() {
        let entry = |stem: &str, dir: &str, followed, bytes| Entry {
            stem: stem.to_owned(),
            dir: dir.to_owned(),
            followed,
            bytes,
            uses: Vec::new(),
            used_by: Vec::new(),
        };
        let text = render(&[
            entry("alpha", "crates/alpha", false, 1),
            entry("delta", "crates/delta", true, 2049),
        ]);
        assert!(
            text.starts_with(
                "# Outlines\n\nEach markdown outline of the run: its crate's folder, "
            ),
            "{text}"
        );
        assert!(
            text.contains(" Each has an HTML page of the same name in `../index.html`.\n\n"),
            "the HTML file is one folder up from the markdown: {text}"
        );
        assert!(text.ends_with(
            "\n\n- [alpha.md](alpha.md): `crates/alpha`, selected, 1 KB\n\
             - [delta.md](delta.md): `crates/delta`, followed, 3 KB\n"
        ));
    }

    #[test]
    fn directories_and_dependency_names_stay_inside_code_spans() {
        use pulldown_cmark::{Event, Parser, Tag};

        let dir = "folder` [extra](other) `\n- another";
        let dependency = "` [extra](other) `";
        let text = render(&[Entry {
            stem: "my_crate".into(),
            dir: dir.into(),
            followed: false,
            bytes: 1,
            uses: vec![(dependency.into(), 1)],
            used_by: Vec::new(),
        }]);
        assert!(text.contains("- [my_crate.md](my_crate.md): "));
        assert!(text.contains(&code(&dir.replace('\n', " "))));
        assert!(text.contains(&format!("uses {}", code(dependency))));
        let links = Parser::new(&text)
            .filter(|event| matches!(event, Event::Start(Tag::Link { .. })))
            .count();
        assert_eq!(links, 1, "{text}");
    }

    #[test]
    fn outlines_that_use_each_other_get_a_line_each_after_the_list() {
        let pairs = |list: &[(&str, usize)]| -> Vec<(String, usize)> {
            (list.iter())
                .map(|&(stem, n)| (stem.to_owned(), n))
                .collect()
        };
        let entry = |stem: &str, uses: &[(&str, usize)], used_by: &[(&str, usize)]| Entry {
            stem: stem.to_owned(),
            dir: format!("crates/{stem}"),
            followed: false,
            bytes: 1,
            uses: pairs(uses),
            used_by: pairs(used_by),
        };
        let entries = [
            entry("app", &[("engine", 12)], &[]),
            entry("engine", &[("lua", 50), ("types", 1)], &[("app", 12)]),
            entry("lone", &[], &[]),
            entry("lua", &[], &[("engine", 50)]),
            entry("types", &[], &[("engine", 1)]),
        ];
        let text = render(&entries);
        assert!(
            text.ends_with(
                "- [types.md](types.md): `crates/types`, selected, 1 KB\n\n\
                 ## Uses between outlines\n\n\
                 Each outline whose production code uses items of another, or whose items \
                 another uses, with how many distinct items, and its instability, \
                 `fan_out / (fan_in + fan_out)`, counting outlines. A use counts for the \
                 crate that declares the item when the using crate depends on it, else for \
                 the first of its dependencies in the list that re-exports the item by name, \
                 else for the crate that declares it.\n\n\
                 - `app` uses `engine` (12 items); instability 1.00\n\
                 - `engine` uses `lua` (50 items), `types` (1 item); used by `app` (12 items); \
                 instability 0.67\n\
                 - `lua` used by `engine` (50 items); instability 0.00\n\
                 - `types` used by `engine` (1 item); instability 0.00\n"
            ),
            "{text}"
        );
        let apart = [entry("lone", &[], &[]), entry("solo", &[], &[])];
        assert!(!render(&apart).contains("##"), "nothing crosses");
    }
}
