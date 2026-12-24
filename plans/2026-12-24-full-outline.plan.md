# Page the full outline

Start at local commit `6e63006`. Keep the public API view, the single offline
file and the existing declaration addresses.

- [x] completed — Give the crate, each module and each type a page. Collapse the sidebar
  by module and route search, history and cross-crate links to the right page.
- [x] completed — Render documentation as prose and Markdown while keeping declarations,
  examples and resolved Rust links distinct.
- [x] completed — Check the report on Runvil Core in both themes, exercise navigation and
  update the tests and reference.

## Outcome

Full outline now opens one crate, module or declaration page at a time.
Module groups start collapsed. A Markdown parser renders comments with
separate styling for prose and examples. Code and resolved references keep
their source and destination links.

The Runvil Core browser check covered 1,330 pages across 21 targets and
retained 6,231 anchors. Navigation checks included cross-crate links, search,
Back, reload, switching modes and opening the sidebar on a narrow screen.
Formatting, Clippy and all 461 tests passed. The installed build regenerated
both local reports.
