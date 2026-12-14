use mlang_core::{Kind, Language::Python};
use mlang_languages::{Project, parse};

#[test]
fn inherited_properties_and_generics_follow_imports_and_local_overrides() {
    let mut project = Project::default();
    project
        .add(
            "pkg/sdk/api.py".into(),
            Python,
            r#"
from ..base import Handle as Parent
class Mixin:
    id: str
class Item(Mixin, Parent[int]):
    def read(self) -> bytes: ...
class External(Handle): pass
"#,
        )
        .unwrap();
    project
        .add(
            "pkg/base/__init__.py".into(),
            Python,
            r#"
from typing import Generic
class Handle(Generic[T]):
    @property
    def id(self) -> str: ...
    @property
    def info(self) -> T: ...
    def read(self) -> str: ...
"#,
        )
        .unwrap();
    let files = project.finish(None, &[]).unwrap();
    let members: Vec<_> = files[0]
        .symbols
        .iter()
        .filter(|s| s.owner.as_deref() == Some("Item"))
        .collect();
    assert_eq!(members.len(), 3, "{members:?}");
    assert!(members.iter().any(|m| m.name == "id" && m.modifiers.getter));
    assert!(
        members
            .iter()
            .any(|m| m.name == "info" && m.field_type.as_deref() == Some("int"))
    );
    assert!(
        members
            .iter()
            .any(|m| m.name == "read" && m.returns.as_deref() == Some("bytes"))
    );
    assert!(
        !files[0]
            .symbols
            .iter()
            .any(|s| s.owner.as_deref() == Some("External"))
    );
}

#[test]
fn constructors_follow_helpers_but_not_nested_scopes_or_unrelated_methods() {
    let file = parse(
        "api.py".into(),
        Python,
        r#"
class Client:
    name: str
    def __init__(self, token: bytes):
        self.name = 'name'
        self.token = token
        self.limit: int = 10
        self._setup()
        def nested(): self.unrelated = 42
    def _setup(self):
        self.items = Items(self)
        self._setup()
    def later(self): self.ignored = True
"#,
    )
    .unwrap();
    let fields: Vec<_> = file
        .symbols
        .iter()
        .filter(|s| s.kind == Kind::Field)
        .map(|s| (s.name.as_str(), s.field_type.as_deref()))
        .collect();
    assert_eq!(fields.len(), 4, "{fields:?}");
    for pair in [
        ("name", Some("str")),
        ("limit", Some("int")),
        ("token", Some("bytes")),
        ("items", Some("Items")),
    ] {
        assert!(fields.contains(&pair), "{fields:?}");
    }
}

#[test]
fn enums_follow_imported_bases_and_only_use_own_values() {
    let mut project = Project::default();
    project
        .add(
            "base.py".into(),
            Python,
            "from enum import StrEnum as StatusEnum\nclass Open(StatusEnum): pass\n",
        )
        .unwrap();
    project.add("app.py".into(),Python,"import base as b\nclass State(b.Open):\n    READY = 'ready'\nclass Record:\n    FLAG = 'flag'\n").unwrap();
    let files = project.finish(None, &[]).unwrap();
    let values = |name: &str| {
        files[1]
            .symbols
            .iter()
            .find(|s| s.name == name)
            .unwrap()
            .enum_values
            .as_ref()
    };
    assert!(values("State").unwrap().values.contains("ready"));
    assert!(values("Record").is_none());
}

#[test]
fn diamond_uses_python_method_resolution_order() {
    let file=parse("api.py".into(),Python,"class Root:\n    def read(self) -> str: ...\nclass Left(Root): pass\nclass Right(Root):\n    def read(self) -> int: ...\nclass Child(Left, Right): pass\n").unwrap();
    let member = file
        .symbols
        .iter()
        .find(|s| s.owner.as_deref() == Some("Child") && s.name == "read")
        .unwrap();
    assert_eq!(member.returns.as_deref(), Some("int"));
}
