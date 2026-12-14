use mlang_core::{Kind, Language};
use mlang_languages::{language, parse};

#[test]
fn rust_items_and_visibility() {
    assert_eq!(language("rs"), Some(Language::Rust));
    let file = parse(
        "lib.rs".into(),
        Language::Rust,
        r#"
pub mod api {
    pub struct Client<T>(T);
    pub(crate) enum State { Ready }
    pub type Id = u64;
    pub trait Fetch { fn fetch(&self, id: Id) -> String; }
    pub async fn connect() {}
}
impl<T> api::Client<T> {
    pub fn new(value: T) -> Self { Self(value) }
    fn helper(&mut self) {}
    pub(super) fn hidden(self: Box<Self>) {}
}
impl<T> api::Fetch for api::Client<T> {
    fn fetch(&self, id: api::Id) -> String { id.to_string() }
}
"#,
    )
    .unwrap();
    let symbols = &file.symbols;
    assert_eq!(symbols.len(), 11);
    assert!(symbols[0].public);
    assert!(!symbols[1].public);
    assert_eq!(symbols[4].owner.as_deref(), Some("Fetch"));
    assert!(symbols[4].public);
    assert_eq!(symbols[5].kind, Kind::Function);
    assert!(symbols[5].public);
    for s in &symbols[6..] {
        assert_eq!(s.owner.as_deref(), Some("Client"));
    }
    assert!(symbols[6].public);
    assert!(!symbols[7].public);
    assert!(!symbols[8].public);
    assert!(symbols[8].parameters.is_empty());
    assert_eq!(symbols[9].kind, Kind::Implementation);
    assert_eq!(symbols[9].trait_path.as_deref(), Some("api::Fetch"));
    assert!(symbols[10].public);
    assert_eq!(symbols[10].parameters.len(), 1);
    assert_eq!(
        symbols[10].parameters[0].annotation.as_deref(),
        Some("api::Id")
    );
}

#[test]
fn expands_grouped_imports() {
    let file = parse(
        "lib.rs".into(),
        Language::Rust,
        "pub use std::{io::{self, Read as Reader}, fmt::*}; use crate::Client;",
    )
    .unwrap();
    let paths: Vec<_> = file.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        paths,
        ["std::io", "std::io::Read", "std::fmt::*", "crate::Client"]
    );
}
