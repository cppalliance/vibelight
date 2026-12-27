//! Index the embedded rulebook once, preserving the author's Markdown and order.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use anyhow::{Context, Result, anyhow, ensure};
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

use crate::md::leads;

const BOOK: &str = include_str!("../rust-rulebook.md");

#[derive(Clone, Copy, Debug)]
pub(super) struct Hint<'a> {
    pub(super) section: &'a str,
    pub(super) text: &'a str,
}

#[derive(Default, Debug)]
struct Index<'a> {
    by_id: BTreeMap<&'a str, Vec<Hint<'a>>>,
    #[cfg(test)]
    sections: Vec<Coverage<'a>>,
}

#[cfg(test)]
#[derive(Default, Debug)]
struct Coverage<'a> {
    title: &'a str,
    bullets: usize,
    ids: std::collections::BTreeSet<&'a str>,
}

pub(super) fn hints(id: &str) -> Result<&'static [Hint<'static>]> {
    static INDEX: LazyLock<Result<Index<'static>>> = LazyLock::new(|| index(BOOK));
    let book = INDEX.as_ref().map_err(|error| anyhow!("{error:#}"))?;
    Ok(book.by_id.get(id).map_or(&[], Vec::as_slice))
}

// A broken closing delimiter turns the opener into plain text. Recognize
// likely mistakes there too, but leave examples in code spans and fences alone.
fn looks_like_tag(source: &str) -> bool {
    source.strip_prefix("<!--").is_some_and(|rest| {
        rest.trim_start()
            .split(|c: char| !c.is_ascii_alphabetic())
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("lead") || s.eq_ignore_ascii_case("leads"))
    })
}

fn index(book: &str) -> Result<Index<'_>> {
    let mut parsed = Index::default();
    let mut section = None;
    let mut depth = 0;
    let mut item = None;
    let mut code = false;
    for (event, span) in Parser::new(book).into_offset_iter() {
        let raw = &book[span.clone()];
        match event {
            Event::Start(tag) => {
                match tag {
                    Tag::Heading {
                        level: HeadingLevel::H1,
                        ..
                    } if depth == 0 => section = None,
                    Tag::Heading {
                        level: HeadingLevel::H2,
                        ..
                    } if depth == 0 => {
                        section = raw.trim().strip_prefix("## ").map(str::trim);
                        #[cfg(test)]
                        if let Some(title) = section {
                            parsed.sections.push(Coverage {
                                title,
                                ..Coverage::default()
                            });
                        }
                    }
                    Tag::Item if depth == 1 => item = Some(raw.trim_end()),
                    Tag::CodeBlock(_) => code = true,
                    _ => {}
                }
                depth += 1;
            }
            Event::End(tag) => {
                depth -= 1;
                match tag {
                    TagEnd::Item if depth == 1 => item = None,
                    TagEnd::CodeBlock => code = false,
                    _ => {}
                }
            }
            Event::InlineHtml(_) | Event::Html(_) | Event::Text(_)
                if !code && looks_like_tag(&book[span.start..]) =>
            {
                annotate(&mut parsed, section, item, raw).with_context(|| {
                    let line = book[..span.start].bytes().filter(|&b| b == b'\n').count() + 1;
                    format!("rust-rulebook.md line {line}: invalid annotation")
                })?;
            }
            _ => {}
        }
    }
    Ok(parsed)
}

fn annotate<'a>(
    index: &mut Index<'a>,
    section: Option<&'a str>,
    item: Option<&'a str>,
    tag: &'a str,
) -> Result<()> {
    let section = section.context("missing ## section")?;
    let ids = tag
        .strip_prefix("<!-- leads:")
        .and_then(|s| s.strip_suffix("-->"))
        .context("malformed leads tag")?;
    let text = item
        .filter(|s| !s.contains('\n'))
        .context("expected a single-line top-level bullet")?
        .strip_suffix(tag)
        .context("put the leads tag last")?
        .strip_prefix("- ")
        .context("expected a single-line bullet")?
        .trim();
    ensure!(!text.is_empty(), "empty advice");
    for id in ids.split(',').map(str::trim) {
        ensure!(leads::ids().any(|known| known == id), "unknown lead '{id}'");
        let hints = index.by_id.entry(id).or_default();
        ensure!(
            !hints.iter().any(|hint| hint.text == text),
            "duplicate advice for '{id}'"
        );
        hints.push(Hint { section, text });
    }
    #[cfg(test)]
    if let Some(stats) = index.sections.last_mut() {
        stats.bullets += 1;
        stats.ids.extend(ids.split(',').map(str::trim));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rulebook_coverage() {
        let mapped = index(BOOK).expect("check rust-rulebook.md annotations");
        let remaining: Vec<_> = leads::ids()
            .filter(|id| !mapped.by_id.contains_key(id))
            .collect();
        assert!(
            remaining.is_empty(),
            "add rulebook advice for {remaining:?}"
        );
        let count: usize = mapped.sections.iter().map(|s| s.bullets).sum();
        println!(
            "{} detector IDs covered by {count} tagged bullets",
            leads::ids().count()
        );
        for Coverage {
            title,
            bullets,
            ids,
        } in mapped.sections
        {
            let ids = ids.into_iter().collect::<Vec<_>>().join(", ");
            println!("{title}: {bullets} tagged. {ids}");
        }
    }

    #[test]
    fn coverage_counts_source_bullets_and_distinct_ids_under_real_headings() {
        let book = "##   Names  \r\n- One. <!-- leads: doc-echo -->\r\n\
                    - One. <!-- leads: doc-count-mismatch -->\r\n\
                    - Two. <!-- leads: doc-echo -->\r\n\
                    ```md\r\n## Example\r\n```\r\n";
        let stats = index(book).expect("valid annotations").sections;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].title, "Names");
        assert_eq!(stats[0].bullets, 3);
        assert_eq!(stats[0].ids.len(), 2);
    }

    #[test]
    fn one_bullet_can_serve_two_leads_and_one_lead_can_collect_several_bullets() {
        let book = "## 1. Names\n- Use `name()`. <!-- leads: getter-style-mix, doc-echo -->\n\
                    ```md\n## Example\n- Ignored. <!-- leads: not-a-detector -->\n```\n\
                    > ## Not a section\n\n\
                    - Explain why. <!-- leads: doc-echo -->\n\
                    - Example `<!-- leads: nonsense -->`. <!-- leads: doc-echo -->\n";
        let mapped = index(book).expect("valid associations").by_id;
        assert_eq!(mapped["getter-style-mix"].len(), 1);
        let hints = &mapped["doc-echo"];
        assert_eq!(hints[0].text, "Use `name()`.");
        assert_eq!(hints[1].section, "1. Names");
        assert_eq!(hints[1].text, "Explain why.");
        assert_eq!(hints[2].text, "Example `<!-- leads: nonsense -->`.");
    }

    #[test]
    fn bad_tags_identify_the_source_line() {
        for bullet in [
            "- Advice. <!-- leads: typo -->",
            "- Advice. <!-- leads: doc-echo, doc-echo -->",
            "- Advice. <!-- leads: -->",
            "- Advice. <!-- lead: doc-echo -->",
            "- Advice. <!--Leads: doc-echo -->",
            "- Advice. <!-- leads: doc-echo ->",
            "- Advice. <!-- leads: doc-echo -->\n  unless otherwise specified.",
            "- Advice. <!-- leads: doc-echo --> More.",
            "Paragraph. <!-- leads: doc-echo -->",
        ] {
            let book = format!("## Heading\n{bullet}\n");
            let error = index(&book).expect_err(bullet);
            assert!(error.to_string().contains("line 2:"), "{error}");
        }
        assert!(index("## Old\n# New\n- Advice. <!-- leads: doc-echo -->").is_err());
    }
}
