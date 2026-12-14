use mlang_core::Language::*;
use mlang_languages::{Project, parse};
use mlang_rules::{compile, load_analysis};
use std::process::Command;

fn fixture(dir: &str, inventory: bool, status: i32) -> serde_json::Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mlang"));
    cmd.current_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/capabilities"
    ));
    if inventory {
        cmd.arg("inventory");
    }
    let output = cmd.args([dir, "--json"]).output().unwrap();
    assert_eq!(output.status.code(), Some(status), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}
#[test]
fn checks_each_builder_and_all_language_adapters() {
    assert_eq!(fixture("pass", false, 0), serde_json::json!([]));
    let errors = fixture("fail", false, 1);
    let errors = errors.as_array().unwrap();
    assert_eq!(errors.len(), 8, "{errors:?}");
    for language in ["rust", "python", "go", "typescript"] {
        let e: Vec<_> = errors
            .iter()
            .filter(|d| d["language"] == language)
            .collect();
        assert_eq!(e.len(), 2);
        assert!(e.iter().any(|d| {
            d["message"]
                .as_str()
                .unwrap()
                .contains("missing serialized value `stopped`")
        }));
        let msg = e.iter().find(|d| d["rule"] == "sandbox.create").unwrap()["message"]
            .as_str()
            .unwrap();
        assert!(msg.contains(match language {
            "rust" => "BeginCreateSandboxRequest.display_name",
            "go" => "WithLabel",
            "typescript" => "optional=true",
            _ => "expected type `str`",
        }));
    }
    let inv = fixture("fail", true, 0);
    assert!(
        !inv.as_array()
            .unwrap()
            .iter()
            .any(|d| d["key"] == "method:begin_create_sandbox_request.display_name")
    );
    let inv = fixture("pass", true, 0);
    let entries = inv.as_array().unwrap();
    assert!(
        entries
            .iter()
            .any(|d| d["key"] == "implementation:create_sandbox_request.default")
    );
    assert!(
        !entries
            .iter()
            .any(|d| d["name"] == "Hidden" || d["name"] == "Request")
    );
}

#[test]
fn capability_only_policy_reuses_adapters_and_overrides_owners() {
    let text = r#"
[adapters.setter]
kind='rust_setter'
[[capability]]
id='create'
inputs.count={type='u16'}
inputs.tags={type='String'}
bindings.setter.owners=['First','Second']
bindings.setter.overrides.tags={owners=['Second'],name='tag',signature=[{type='String'},{type='String'}]}
[[capability]]
id='update'
inputs.count={type='u16'}
bindings.setter.owners=['First']
"#;
    let policy = compile(text).unwrap();
    let code = "pub struct First; pub struct Second; impl First {pub fn count(self, n:u16)->Self {self}} impl Second {pub fn count(self, n:u16)->Self {self} pub fn tag(self,k:String,v:String)->Self {self}}";
    let check = |code: &str| policy.lint(&[parse("lib.rs".into(), Rust, code).unwrap()]);
    assert!(check(code).is_empty());
    assert_eq!(check(&code.replace("v:String", "v:u64")).len(), 1);
    assert_eq!(check(&code.replacen("->Self", "->u16", 1)).len(), 2);
    assert!(compile(&text.replace("overrides.tags", "overrides.unknown")).is_err());
    assert!(compile(&text.replace("type='u16'", "type='$unknown'")).is_err());
}

#[test]
fn python_keyword_cannot_be_positional_only() {
    let policy=compile("[adapters.kw]\nkind='python_keyword'\n[[capability]]\nid='create'\ninputs.name={type='str'}\nbindings.kw.operation='create'").unwrap();
    for (params, failures) in [
        ("name: str, /", 1),
        ("*, name: str", 0),
        ("extra: int, name: str", 0),
        ("name: str = ''", 1),
    ] {
        let code = format!("def create({params}): ...\n");
        let src = parse("sdk.py".into(), Python, &code).unwrap();
        assert_eq!(policy.lint(&[src]).len(), failures, "{code}");
    }
}

const ENUM: &str = "[[rule]]\nid='state'\nkind='enum'\npublic=true\nrequire=true\nselect='^State$'\nrequired_values=['in-progress','ready']";
#[test]
fn serialized_values_and_unresolved_declarations() {
    let policy = compile(ENUM).unwrap();
    for (lang, code) in [
        (
            Python,
            "class State(str, Enum):\n    ACTIVE = 'in-progress'\n    DONE = 'ready'\n",
        ),
        (
            Python,
            "State = typing.Literal['in-progress', 'ready', 'extra']",
        ),
        (
            Typescript,
            "type Active = 'in-progress'; export type State = 'ready' | Active;",
        ),
        (
            Rust,
            "#[serde(rename_all=\"kebab-case\")] pub enum State {InProgress, #[serde(rename=\"ready\")] Done}",
        ),
        (
            Go,
            "package sdk\ntype State string\nconst A, B State = `in-progress`, `ready`\n",
        ),
    ] {
        let src = parse("sdk".into(), lang, code).unwrap();
        let errors = policy.lint(&[src]);
        assert!(errors.is_empty(), "{code}: {errors:?}");
    }
    for (lang, code) in [
        (Typescript, "export type State = Unknown | 'ready';"),
        (Go, "package sdk\ntype State int\nconst A State = iota\n"),
        (Python, "class State(Enum):\n    READY = auto()\n"),
    ] {
        let errors = policy.lint(&[parse("sdk".into(), lang, code).unwrap()]);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("unresolved"), "{errors:?}");
    }
}
#[test]
fn cycles_and_untyped_go_declarations_are_not_missing_values() {
    let policy = compile(ENUM).unwrap();
    for (lang, code) in [
        (
            Typescript,
            "type A = State; export type State = 'ready' | A;",
        ),
        (Go, "package sdk\ntype State string\n"),
    ] {
        let errors = policy.lint(&[parse("sdk".into(), lang, code).unwrap()]);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("unresolved"));
    }
}

#[test]
fn cross_file_enum_resolution() {
    let mut project = Project::default();
    for (path, lang, code) in [
        (
            "index.ts",
            Typescript,
            "import type { Base as Local } from './other'; export type State = Local | 'ready';",
        ),
        ("other.ts", Typescript, "export type Base = 'in-progress';"),
        ("model.go", Go, "package sdk\ntype State string\n"),
        (
            "values.go",
            Go,
            "package sdk\nconst A State = \"in-progress\"\nconst B State = \"ready\"\n",
        ),
    ] {
        project.add(path.into(), lang, code).unwrap();
    }
    let files = project.finish(None, &["index.ts".into()]).unwrap();
    let errors = compile(ENUM).unwrap().lint(&files);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn rust_aliases_expose_generic_methods_but_not_other_specializations() {
    let mut project = Project::default();
    project.add("lib.rs".into(), Rust, "mod handles; pub use handles::Wrapper; pub struct Info { pub r#type: Kind } pub type Book = Wrapper<Info>; type Private = Wrapper<Info>;").unwrap();
    project.add("handles.rs".into(),Rust,"pub struct Wrapper<T>(T); impl<T: Clone> Wrapper<T> { pub fn info(&self) -> T {todo!()} pub fn set(&self, val:T) {} } impl Wrapper<Other> {pub fn unrelated(&self) {}} ").unwrap();
    let files = project.finish(None, &[]).unwrap();
    let public: Vec<_> = files
        .iter()
        .flat_map(|s| &s.symbols)
        .filter(|s| s.public)
        .collect();
    let member = |owner: &str, name: &str| {
        public
            .iter()
            .copied()
            .find(|s| s.owner.as_deref() == Some(owner) && s.name == name)
    };
    assert_eq!(
        member("Book", "info").unwrap().returns.as_deref(),
        Some("Info")
    );
    assert_eq!(
        member("Book", "set").unwrap().parameters[0]
            .annotation
            .as_deref(),
        Some("Info")
    );
    assert!(member("Book", "unrelated").is_none());
    assert!(member("Private", "info").is_none());
    assert!(member("Info", "type").is_some());
}

#[test]
fn rust_follows_public_modules_and_reexports_not_private_lookalikes() {
    let mut p = Project::default();
    for (path, code) in [
        (
            "src/lib.rs",
            "mod hidden; pub mod api; mod methods; pub use api::*;",
        ),
        (
            "src/api/mod.rs",
            "pub mod nested; pub use crate::hidden::Original as Client;",
        ),
        ("src/api/nested.rs", "pub struct Nested;"),
        (
            "src/hidden.rs",
            "pub struct Original; pub struct Client; impl Client {pub fn wrong(&self) {}} pub fn leaked() {}",
        ),
        (
            "src/methods.rs",
            "use super::hidden::Original as Inner; impl Inner { pub fn ok(&self) {} } impl Default for crate::hidden::Original {fn default()->Self {Self}}",
        ),
        ("src/unlinked.rs", "pub struct Unlinked;"),
    ] {
        p.add(path.into(), Rust, code).unwrap();
    }
    let files = p.finish(None, &[]).unwrap();
    let inventory = load_analysis(None).unwrap().inventory(&files);
    let names: Vec<_> = inventory.into_iter().map(|d| d.key).collect();
    assert_eq!(
        names,
        [
            "implementation:client.default",
            "method:client.default",
            "method:client.ok",
            "type:client",
            "type:nested"
        ]
    );
    let policy=compile("[[rule]]\nid='public'\nkind='method'\nselect='^wrong$'\npublic=true\nrequire=true\nmessage='Wrong is missing'").unwrap();
    assert_eq!(policy.lint(&files).len(), 1);
}
