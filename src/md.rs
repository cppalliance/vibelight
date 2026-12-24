//! Each target's Markdown outline combines the run's leads with the
//! facts of the crate.

pub(crate) mod leads;
pub(crate) mod slop;

/// How each target's outline presents its evidence in the `.md` file.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub(crate) enum Format {
    Markdown,
    Jsonl,
}
