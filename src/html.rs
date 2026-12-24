//! The HTML outline: each declaration laid out as styled lines, the document
//! a crate's page is built from, the renderer that prints it, a facade's
//! page, the overview, and the one file that holds every page.

pub(crate) mod browse;
mod comments;
pub(crate) mod document;
pub(crate) mod facade_page;
pub(crate) mod layout;
mod legend;
pub(crate) mod order;
pub(crate) mod render_html;
mod render_style;
pub(crate) mod review;
pub(crate) mod root_page;
mod wrap;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::html::layout::{Block, Line, span_text};
    use crate::model::{Crate, TypeRef};
    use crate::{attach, collect, modtree, resolve};

    pub(super) fn test_crate(source: &str) -> Crate {
        let dir = Path::new("");
        let tree = modtree::walk_text(dir, "src/lib.rs", source);
        let mut krate = collect::collect(tree, dir, "t", "t");
        resolve::resolve(&mut krate);
        attach::attach(&mut krate);
        krate
    }

    pub(super) fn line_text(line: &Line, refs: &[TypeRef]) -> String {
        line.spans.iter().map(|s| span_text(s, refs)).collect()
    }

    pub(super) fn block_lines(krate: &Crate, block: &Block) -> Vec<String> {
        block
            .lines
            .iter()
            .map(|l| format!("{}{}", " ".repeat(l.indent), line_text(l, &krate.refs)))
            .collect()
    }
}
