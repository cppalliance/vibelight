//! Close counterexamples exercise the same collection and resolution path
//! as a Markdown review.

use super::IDS;
use crate::analysis::tests::MANIFEST;
use crate::md::leads::Mode;
use crate::md::leads::tests::{finds, leads_in, shows};

#[test]
fn method_tokens_distinguish_unwrap_and_expect_from_defaults_and_free_calls() {
    let source = r#"
        fn parse(input: &str) {
            let n = input.parse::<usize>().unwrap();
            println!("{}", input.get(..n).expect("validated length"));
            input.get(..n).unwrap();
        }
    "#;
    let other = r#"
        fn parse(input: Option<u8>) {
            input.unwrap_or(0);
            input.unwrap_or_else(|| 1);
            input.expect_err("example");
            expect(input);
            // input.unwrap();
            let _ = "input.expect(message)";
        }
    "#;
    for (name, id) in [
        ("unwrap", "unwrap-in-production"),
        ("expect", "expect-in-production"),
    ] {
        finds(id, source, &["parse"], other);
        shows(
            source,
            id,
            Mode::Lexical,
            &[],
            &format!("body tokens include `.{name}(...)`"),
        );
    }
}

#[test]
fn only_direct_debug_and_placeholder_macros_are_named() {
    let source = r#"
        fn trace() { dbg!(1); ::std::dbg!("x"); }
        fn build() { todo!() }
        fn dispatch() { std::unimplemented!() }
        fn both(b: bool) { if b { core::todo!() } else { unimplemented!() } }
    "#;
    let other = r"
        fn trace() {
            dbg(1);
            trace::dbg!();
            project::todo!();
            project::unimplemented!();
            stringify!(dbg!(todo!()));
            unreachable!();
            panic!();
        }
    ";
    finds("dbg-macro", source, &["trace"], other);
    finds(
        "unfinished-macro",
        source,
        &["both", "build", "dispatch"],
        other,
    );
    shows(
        source,
        "unfinished-macro",
        Mode::DirectSyntax,
        &[],
        "body invokes `todo!` and `unimplemented!`",
    );
}

#[test]
fn macro_names_respect_explicit_imports_and_local_definitions() {
    let source = r"
        use std::dbg as inspect;
        use core::todo as later;
        fn trace() { inspect!(1); inspect!(2); }
        fn build() { later!() }
    ";
    let other = r"
        use log::debug as dbg;
        macro_rules! todo { () => { 42 } }
        fn trace() { dbg!(1); }
        fn build() -> i32 { todo!() }
    ";
    finds("dbg-macro", source, &["trace"], other);
    finds("unfinished-macro", source, &["build"], other);
}

#[test]
fn quoted_tokens_are_not_production_method_calls() {
    let quoted = r#"
        fn text() { stringify!(reader.next().unwrap()); }
        fn emit() { quote::quote! { value.expect("missing") } }
    "#;
    let mixed = "fn run() { stringify!(read().unwrap()); read().unwrap(); }";
    finds("unwrap-in-production", mixed, &["run"], quoted);
    finds(
        "expect-in-production",
        "fn run() { read().expect(\"x\"); }",
        &["run"],
        quoted,
    );
}

#[test]
fn repeated_calls_and_aliases_trigger_one_lead_per_operation() {
    let source = r"
        use std::sync::mpsc::channel as pipe;
        use core::mem::transmute as cast;
        pub async fn process(xs: &[u32], buf: String) {
            for _ in 0..3 {
                save(buf.clone());
                save(buf.clone().into_bytes());
                xs.iter().cloned().collect::<Vec<_>>().len();
                xs.iter().cloned().rev().collect::<Vec<_>>().len();
                pipe::<u8>(); std::sync::mpsc::channel::<u8>();
                std::fs::read(path()); std::fs::write(path(), buf.as_bytes());
                unsafe { cast(1); core::mem::transmute(2); }
            }
        }
        pub use process as run;
    ";
    let ids: Vec<_> = leads_in(&[MANIFEST, ("src/lib.rs", source)])
        .into_iter()
        .map(|(id, _)| id)
        .filter(|id| IDS.contains(id))
        .collect();
    assert_eq!(
        ids,
        [
            "clone-in-loop",
            "cloned-copy-items",
            "collect-then-len",
            "blocking-in-async",
            "unbounded-channel",
            "transmute-call"
        ]
    );
}

#[test]
fn test_only_support_and_standalone_test_functions_are_skipped() {
    let source = r#"
        #[cfg(test)] mod tests { fn check() { dbg!(1); } }
        #[test] fn first() { Some(1).unwrap(); }
        #[tokio::test(flavor = "current_thread")]
        async fn second() { std::thread::sleep(delay()); }
        #[bench] fn bench(b: &mut Bencher) { unimplemented!() }
        #[test]
        #[should_panic(expected = "bad {input};")]
        fn fails() { Some(1).unwrap(); }
        use tokio::test as async_check;
        #[async_check] async fn third() { dbg!(1); }
        #[cfg_attr(test, test)] fn always_compiled() { dbg!(1); }
        #[cfg(any(test, feature = "support"))] fn helper() { todo!() }
        #[cfg(any(test, feature = "support"))] struct Fixture;
        impl Fixture { fn run(&self) { dbg!(1); } }
        struct Client;
        #[cfg(any(test, feature = "support"))]
        impl Client { fn new() -> Self { todo!() } }
        #[cfg(any(test, feature = "support"))]
        mod helpers {
            impl super::Client { fn stub(&self) { todo!() } }
            mod inner { fn test_value() { Some(1).expect("fixture"); } }
        }
        #[cfg(not(test))]
        fn run() { dbg!(1); }
        #[doc = "A #[test] example."]
        fn demo() { todo!() }
    "#;
    let leads: Vec<_> = leads_in(&[MANIFEST, ("src/lib.rs", source)])
        .into_iter()
        .filter(|(id, _)| IDS.contains(id))
        .collect();
    assert_eq!(
        leads,
        [
            ("dbg-macro", "always_compiled".to_owned()),
            ("dbg-macro", "run".to_owned()),
            ("unfinished-macro", "demo".to_owned())
        ]
    );
}

#[test]
fn builtins_follow_the_parsed_attribute_not_its_spelling() {
    finds(
        "dbg-macro",
        "fn test() { dbg!(1); }",
        &["test"],
        "mod inner {
            #[ /* unit */ test] fn check() { dbg!(1); }
            #[ /* timing */ bench] fn speed(b: &mut Bencher) { dbg!(1); }
        }",
    );
}

#[test]
fn direct_buffer_clones_in_loop_bodies_and_conditions() {
    finds(
        "clone-in-loop",
        "struct Log { lines: Vec<String> }\n\
         impl Log { fn repeat(&self, msg: String) {\n\
            while send(msg.clone()) { save(self.lines.clone()); save(msg.clone()); }\n\
         } }\n\
         fn output(path: std::path::PathBuf) { for _ in 0..2 { save(path.clone()); } }",
        &["Log::repeat", "output"],
        "use std::sync::Arc;\n\
         fn repeat(msg: String, handle: Arc<String>, small: u8, items: Vec<String>) {\n\
            save(msg.clone());\n\
            for x in items.clone() { save(handle.clone()); save(small.clone()); save(x.clone()); }\n\
            loop { save(msg.as_bytes().clone()); break; }\n\
         }\n\
         mod custom { struct String; fn f(s: String) { loop { save(s.clone()); } } }",
    );
}

#[test]
fn getters_return_the_named_buffer_field_via_a_single_clone() {
    finds(
        "clone-getter",
        "struct Log { name: String, lines: Vec<String> }\n\
         impl Log {\n\
            fn name(&self) -> String { self.name.clone() }\n\
            fn get_lines(&self) -> Vec<String> { return self.lines.clone(); }\n\
         }",
        &["Log::get_lines", "Log::name"],
        "struct Log { name: String, handle: std::sync::Arc<String>, path: String }\n\
         impl Log {\n\
            fn name(&self) -> &str { &self.name }\n\
            fn handle(&self) -> std::sync::Arc<String> { self.handle.clone() }\n\
            fn get_name(&self, n: usize) -> String { self.name.clone() }\n\
            fn snapshot(&self) -> String { self.name.clone() }\n\
            fn path(&self) -> String { log(); self.path.clone() }\n\
            fn get_path(&self) -> String { self.name.clone() }\n\
         }",
    );
}

#[test]
fn cloned_applies_to_primitive_slices_or_vectors_directly() {
    finds(
        "cloned-copy-items",
        "fn sum(xs: &[u32]) -> u32 { xs.iter().cloned().sum() }\n\
         struct Row { flags: Vec<bool> }\n\
         impl Row { fn any(&self) -> bool { self.flags.iter().cloned().any(|b| b) } }",
        &["Row::any", "sum"],
        "fn sum(xs: &[u32]) -> u32 { xs.iter().copied().sum() }\n\
         fn names(xs: &[String]) { xs.iter().cloned(); }\n\
         fn generic<T: Clone>(xs: &[T]) { xs.iter().cloned(); }\n\
         fn mapped(xs: &[u8]) { xs.iter().map(convert).cloned(); }",
    );
}

#[test]
fn collect_then_len_needs_one_chain_and_does_not_infer_the_collection() {
    let source = "fn size(xs: &[u8]) -> usize { xs.iter().collect::<Vec<_>>().len() }";
    finds(
        "collect-then-len",
        source,
        &["size"],
        "fn size(xs: &[u8]) -> usize { let v = xs.iter().collect::<Vec<_>>(); v.len() }\n\
         fn count(xs: &[u8]) -> usize { xs.iter().count() }\n\
         fn later(xs: &[u8]) -> usize { xs.iter().collect::<Vec<_>>().as_slice().len() }",
    );
    shows(
        source,
        "collect-then-len",
        Mode::DirectSyntax,
        &[],
        "successive `collect` and `len` methods in a chain from `xs`",
    );
}

#[test]
fn async_blocking_requires_a_known_path_and_skips_offloaded_work() {
    finds(
        "blocking-in-async",
        "use std::fs as disk;\n\
         async fn sleep() { std::thread::sleep(duration()); }\n\
         async fn load() { disk::read_to_string(path()); }\n\
         async fn wait() { futures::executor::block_on(job()); }\n\
         async fn fetch() { reqwest::blocking::get(url()); }",
        &["fetch", "load", "sleep", "wait"],
        "fn sync() { std::fs::read(path()); }\n\
         async fn runtime() { tokio::time::sleep(duration()).await; tokio::fs::read(path()).await; }\n\
         async fn callback() { let read = std::fs::read; }\n\
         async fn custom() { local::thread::sleep(duration()); block_on(job()); }\n\
         async fn worker() { tokio::task::spawn_blocking(|| std::fs::read(path())).await; }\n\
         async fn handle(rt: Runtime) { rt.spawn_blocking(|| std::fs::write(path(), b\"\")); }\n\
         async fn pool() { spawn_blocking(|| std::fs::File::open(path())).await; }\n\
         async fn thread() { std::thread::spawn(|| std::thread::sleep(duration())); }",
    );
    shows(
        "use std::fs::read as load;\n\
         async fn run() { std::thread::sleep(delay()); load(path()); load(path()); }",
        "blocking-in-async",
        Mode::DirectSyntax,
        &[],
        "`async fn` body calls `std::fs::read`, `std::thread::sleep`",
    );
}

#[test]
fn known_unbounded_channels_exclude_bounded_and_unrelated_channels() {
    finds(
        "unbounded-channel",
        "use std::sync::mpsc::channel as pipe;\n\
         fn local() { pipe::<u8>(); }\n\
         fn remote() { tokio::sync::mpsc::unbounded_channel::<String>(); }\n\
         fn workers() { crossbeam_channel::unbounded::<u8>(); }",
        &["local", "remote", "workers"],
        "fn queue() { std::sync::mpsc::sync_channel(1); tokio::sync::mpsc::channel(4); channel(); }\n\
         fn custom() { other::unbounded(); let create = std::sync::mpsc::channel::<u8>; }",
    );
}

#[test]
fn transmute_is_a_call_and_not_a_claim_about_safety_comments() {
    finds(
        "transmute-call",
        "use core::mem::transmute as cast;\n\
         fn bits(n: f32) -> u32 { unsafe { cast(n) } }\n\
         fn copy(n: f32) -> u32 { unsafe { std::mem::transmute_copy(&n) } }",
        &["bits", "copy"],
        "fn transmute(n: u32) -> u32 { n }\n\
         fn bits(n: f32) -> u32 { transmute(n.to_bits()) }\n\
         fn reference() { let f = std::mem::transmute::<u8, i8>; }",
    );
}
