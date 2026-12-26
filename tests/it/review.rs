//! The default public report and the separate, complete outline share one file.
use std::fs;
use std::path::Path;

use crate::config::{MEMBERS, garden};
use crate::support::{data_block, unpack, vibelight_in, write_crate};
use serde_json::Value;

fn report(repo: &Path) -> Value {
    let result = vibelight_in(repo, &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let file = fs::read_to_string(repo.join(".vibelight/index.html")).expect("the HTML file");
    assert!(file.contains("prefers-color-scheme: dark"));
    assert!(file.contains(r#"<button class="vl-theme" type="button" value="system""#));
    assert!(file.contains("theme.setAttribute('aria-label', theme.title)"));
    data_block(&file)
}

fn public(data: &Value, stem: &str) -> String {
    let page = data["pages"]
        .as_array()
        .expect("the page list")
        .iter()
        .find(|v| v["stem"] == stem)
        .expect("the target page");
    unpack(page["review"].as_str().expect("a packed review"))
}

#[test]
fn the_same_public_review_follows_exports_in_every_library() {
    let (_tmp, repo) = garden(MEMBERS);
    let data = report(&repo);
    let root = public(&data, "index");
    assert!(root.contains("<em>workspace</em>"));
    assert!(root.contains("<th>Uses</th><th>Used by</th>"));
    assert!(!root.contains("Implementation crates"));
    let (first, rest) = root.split_once("</table>").unwrap();
    assert!(first.contains("Facades <small>1</small>"));
    assert!(first.contains("href=\"facade.html\""));
    assert!(rest.contains("Other crates <small>2</small>"));
    assert!(rest.find("href=\"alpha.html\"").unwrap() < rest.find("href=\"beta.html\"").unwrap());
    for name in ["alpha", "facade"] {
        let page = public(&data, name);
        assert!(page.contains("<em>struct</em> Meter"));
        assert!(page.contains(r##"href="#api.Meter""##));
        assert!(page.contains("Public data <small>4</small>"));
        assert!(page.contains("Public methods <small>1</small>"));
    }
    let facade = public(&data, "facade");
    assert!(facade.contains("alpha.html#api.Meter"));
    assert!(
        facade.contains(r##"<dt>Implements</dt><dd><a href="#api.Reads">alpha::Reads</a></dd>"##)
    );
    assert!(facade.contains("href=\"#api.Gauge\""));
    let other = report(&repo);
    assert_eq!(data, other);
}

#[test]
fn implemented_traits_link_to_public_definitions_across_crates() {
    let (_tmp, repo) = garden("crates = [\"sample\", \"crates/alpha\", \"crates/facade\"]\n");
    write_crate(
        &repo.join("sample"),
        "sample",
        "[dependencies]\nfacade = { path = \"../crates/facade\" }\n",
        &[(
            "src/lib.rs",
            r"
            use facade::Reads;
            pub struct Sensor;
            impl Reads for Sensor { fn read(&self) -> u32 { 1 } }
            pub trait SendTo<T> {}
            impl SendTo<u32> for Sensor {}
            trait Hidden {}
            impl Hidden for Sensor {}
        ",
        )],
    );
    let data = report(&repo);
    let sample = public(&data, "sample");
    let (_, row) = sample.split_once("<dt>Implements</dt><dd>").unwrap();
    let (traits, _) = row.split_once("</dd>").unwrap();
    assert!(
        traits.contains(r#"<a class="cross" href="alpha.html#api.Reads">Reads</a>"#),
        "{traits}"
    );
    assert!(
        traits.contains(r##"<a href="#api.SendTo">SendTo</a>&lt;u32&gt;"##),
        "{traits}"
    );
    assert!(traits.contains("Hidden") && !traits.contains("#api.Hidden"));
    assert!(public(&data, "alpha").contains(r#"id="api.Reads""#));
}

#[test]
fn public_members_keep_their_impl_conditions_and_skip_private_specializations() {
    let (_tmp, repo) = garden("crates = [\"sample\"]\n");
    write_crate(
        &repo.join("sample"),
        "sample",
        "",
        &[(
            "src/lib.rs",
            r"
            pub struct Wrapper<T>(T);
            struct Hidden;
            mod inner { pub struct Key; }
            pub use inner::Key as Token;
            pub trait SendTo<T> {}
            impl SendTo<Hidden> for Wrapper<u8> {}
            impl SendTo<u8> for Wrapper<Hidden> {}
            impl Wrapper<Hidden> {
                pub const SECRET: u8 = 1;
                pub fn hidden_op(&self) {}
            }
            impl Wrapper<u8> { pub fn read(&self) -> u8 { self.0 } }
            impl Wrapper<u16> { pub fn read(&self) -> u16 { self.0 } }
            impl Wrapper<inner::Key> { pub fn unlock() {} }
            impl<T> Wrapper<T> where T: Copy {
                /// Return a copy.
                pub fn copy(&self) -> T { self.0 }
            }
            impl<T: Clone> Wrapper<T> { pub fn duplicate(&self) -> T { self.0.clone() } }
            impl<T> Wrapper<T> { pub fn any(&self) -> &T { &self.0 } }
        ",
        )],
    );
    let data = report(&repo);
    let page = public(&data, "sample");
    let search = unpack(data["reviewSearch"].as_str().unwrap());
    let full = crate::support::page(&repo.join(".vibelight"), "sample");
    assert!(!page.contains("<dt>Implements</dt>"));
    for item in ["hidden_op", "SECRET"] {
        assert!(!page.contains(item), "{item}: {page}");
        assert!(!search.contains(item), "{item}: {search}");
        assert!(full.contains(item), "{item}: {full}");
    }
    let (synopsis, details) = page.split_once("<h2>Wrapper details</h2>").unwrap();
    for header in [
        "impl Wrapper&lt;u8&gt;",
        "impl Wrapper&lt;u16&gt;",
        "impl Wrapper&lt;inner::Key&gt;",
        "impl&lt;T&gt; Wrapper&lt;T&gt; where T: Copy",
        "impl&lt;T: Clone&gt; Wrapper&lt;T&gt;",
    ] {
        assert!(
            synopsis.contains(header) && details.contains(header),
            "{header}: {page}"
        );
    }
    assert!(!page.contains("impl&lt;T&gt; Wrapper&lt;T&gt;</code>"));
    assert!(synopsis.contains("Return a copy.") && details.contains("Return a copy."));
    assert_eq!(search.matches(".read\"").count(), 2);
    for name in ["unlock", "copy", "duplicate", "any"] {
        assert!(search.contains(&format!(".{name}\"")), "{name}: {search}");
    }
}

#[test]
fn omitted_default_arguments_specialize_an_otherwise_unbounded_impl() {
    let (_tmp, repo) = garden("crates = [\"sample\"]\n");
    write_crate(
        &repo.join("sample"),
        "sample",
        "",
        &[(
            "src/lib.rs",
            r"
            pub struct Batch<'a, T, const N: usize = 8>(&'a [T; N]);
            impl<'a, T> Batch<'a, T> { pub const DEFAULT_LEN: usize = 8; }
            impl<'a, T, const N: usize> Batch<'a, T, N> { pub fn len(&self) -> usize { N } }
        ",
        )],
    );
    let page = public(&report(&repo), "sample");
    assert_eq!(
        page.matches("impl&lt;'a, T&gt; Batch&lt;'a, T&gt;").count(),
        2
    );
    assert!(page.contains("<strong>len</strong>"));
    assert!(!page.contains("impl&lt;'a, T, const N"));
}

#[test]
fn configured_facades_change_the_groups_and_empty_groups_are_omitted() {
    for (globs, titles, order) in [
        (
            r#""crates/facade", "crates/beta""#,
            vec!["Facades", "Other crates"],
            ["beta", "facade", "alpha"],
        ),
        (
            r#""crates/*""#,
            vec!["Facades"],
            ["alpha", "beta", "facade"],
        ),
        ("", vec!["Targets"], ["alpha", "beta", "facade"]),
    ] {
        let (_tmp, repo) = garden(&format!("{MEMBERS}facades = [{globs}]\n"));
        let root = public(&report(&repo), "index");
        let groups: Vec<_> = root
            .split("<table><thead><tr><th>")
            .skip(1)
            .map(|s| s.split_once(" <small>").unwrap().0)
            .collect();
        assert_eq!(groups, titles);
        let names: Vec<_> = root
            .split("<tr><th><a href=\"")
            .skip(1)
            .map(|s| s.split_once(".html\"").unwrap().0)
            .collect();
        assert_eq!(names, order);
    }
}

const SAMPLE: &str = include_str!("review-sample.txt");

#[test]
fn each_public_module_lists_only_its_direct_exports_by_short_name() {
    let (_tmp, repo) = garden("crates = [\"sample\"]\n");
    write_crate(
        &repo.join("sample"),
        "sample",
        "",
        &[(
            "src/lib.rs",
            r"
            pub struct Entry;
            pub mod vfs {
                //! The file system.
                pub enum Mode { Read }
                pub struct Path;
                pub struct Entry;
                pub mod detail { pub struct Entry; }
            }
            mod inner { pub struct Entry; }
            pub use inner::Entry as Record;
            pub mod empty {}
        ",
        )],
    );
    let data = report(&repo);
    let page = public(&data, "sample");
    let (nav, main) = page.split_once("</nav>").unwrap();
    let section = |id: &str| {
        main.split_once(&format!("<section id=\"{id}\""))
            .unwrap()
            .1
            .split_once("</section>")
            .unwrap()
            .0
    };
    let root = section("overview");
    assert!(root.contains("Structs <small>2</small>"));
    assert!(root.contains("Modules <small>2</small>"));
    assert!(root.contains("href=\"#api.Record\">Record</a>"));
    assert!(!root.contains("api.vfs.Entry"));
    assert!(nav.contains(r##"<a href="#overview">Crate</a><small>2</small>"##));
    assert!(nav.contains("href=\"#api.vfs\">vfs</a><small>4</small>"));
    assert!(!nav.contains("vfs::") && !nav.contains("inner"));
    let vfs = section("api.vfs");
    assert!(vfs.contains("The file system."));
    assert!(vfs.contains("href=\"#api.vfs.Entry\">Entry</a>"));
    assert!(vfs.find(">Entry</a>").unwrap() < vfs.find(">Path</a>").unwrap());
    assert!(vfs.contains("Enums <small>1</small>"));
    assert!(!vfs.contains("api.vfs.detail.Entry"));
    let nested = section("api.vfs.detail");
    assert!(nested.contains("href=\"#api.vfs.detail.Entry\">Entry</a>"));
    assert!(section("api.vfs.detail.Entry").contains("vfs::detail::Entry"));
    assert!(!section("api.empty").contains("<table>"));
    assert!(unpack(data["reviewSearch"].as_str().unwrap()).contains("api.vfs.detail.Entry"));
}

#[test]
fn private_data_stops_after_one_level_and_only_public_names_are_searchable() {
    let (_tmp, repo) = garden("crates = [\"sample\"]\n");
    write_crate(
        &repo.join("sample"),
        "sample",
        "",
        &[("src/lib.rs", SAMPLE)],
    );
    let data = report(&repo);
    let page = public(&data, "sample");
    assert_eq!(
        page.replace("><", ">\n<").trim(),
        include_str!("review-expected.html").trim()
    );
    assert!(page.contains("Private data"));
    assert!(!page.contains("nested_secret"));
    assert!(!page.contains("private_method"));
    let search = unpack(
        data["reviewSearch"]
            .as_str()
            .expect("a public search index"),
    );
    assert!(search.contains("change"));
    assert!(!search.contains("Hidden"));
    let md = fs::read_to_string(repo.join(".vibelight/md/sample.md")).expect("the machine outline");
    assert!(md.contains("nested_secret") && md.contains("private_method"));
}
