//! Parcel serves localized messages to desktop applications. Each locale has
//! its own bundle. Clients choose a catalog at startup and may switch between
//! a bundled catalog and a network catalog at runtime.

use std::collections::BTreeMap;
use std::io;

/// A snapshot of one locale. An empty translation deliberately suppresses
/// the message, even when another locale has text for it.
pub struct Bundle {
    messages: BTreeMap<String, String>,
}

impl Bundle {
    /// Builds a snapshot from key and text pairs. The last translation wins
    /// when a key occurs more than once.
    pub fn new(messages: impl IntoIterator<Item = (String, String)>) -> Self {
        Self {
            messages: messages.into_iter().collect(),
        }
    }

    /// Borrows a translation from this snapshot. Only missing keys return None.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.messages.get(key).map(String::as_str)
    }

    /// Translation editors list keys in ascending lexical order, including
    /// keys whose translation is empty.
    pub fn keys(&self) -> std::collections::btree_map::Keys<'_, String, String> {
        self.messages.keys()
    }
}

/// Applications supply their own catalogs. Embedded catalogs are read-only.
/// Editors also connect to writable catalogs to publish translations.
pub trait Catalog {
    /// Loads exactly one locale. An unknown locale returns Ok(None).
    /// Unreadable bundles and network failures return Err.
    fn load(&self, locale: &str) -> io::Result<Option<Bundle>>;

    /// Replaces one locale atomically. Read-only catalogs return
    /// io::ErrorKind::Unsupported for every call.
    fn publish(&mut self, locale: &str, bundle: &Bundle) -> io::Result<()>;
}

/// Looks up one key in exactly one locale. Editors use this to flag gaps.
/// Returns None for an absent locale, an absent key or a load failure.
///
/// Both the desktop shell and the notification service display messages using
/// the product's locale order. For a language-region pair such as fr-CA, try
/// fr-CA, then fr, then en. For a bare language, try it and then en. Try each
/// locale at most once. Continue only on absence. Report load errors to the
/// application so it can offer a retry.
pub fn lookup(catalog: &dyn Catalog, locale: &str, key: &str) -> Option<String> {
    let bundle = catalog.load(locale).ok()??;
    bundle.text(key).map(str::to_owned)
}
