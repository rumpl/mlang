use mlang_core::Language::{self, *};
use mlang_languages::parse;
use mlang_rules::{Policy, compile, load};
use std::path::Path;

fn policy() -> Policy {
    load(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/signatures/shared.toml"
    )))
    .unwrap()
}
const GO: &str = "package sdk\ntype SandboxesClient interface {\n Get(ctx context.Context, id string) (*Sandbox, error)\n Create(ctx context.Context, opts ...CreateOption) (*Sandbox, error)\n}\n";
const TS: &str = "export interface SandboxesClient {get(id: string, options?: RequestOptions): Promise<Sandbox>; create(input?: CreateSandboxOptions): Promise<Sandbox>;}";
const RS: &str = "pub struct SandboxesClient; impl SandboxesClient {pub async fn get(&self, id: &str) -> Result<Sandbox> {todo!()} pub async fn create(&self, spec: SandboxSpec) -> Result<Sandbox> {todo!()} }";
const PY: &str = "class SandboxesClient:\n    def get(self, id: str) -> Sandbox: ...\n    def create(self, spec: SandboxSpec) -> Sandbox: ...\n";
fn source(lang: Language, code: &str) -> [mlang_core::Source; 1] {
    [parse("api".into(), lang, code).unwrap()]
}

#[test]
fn shared_policy_expands_four_languages() {
    let p = policy();
    for (lang, code) in [(Go, GO), (Typescript, TS), (Rust, RS), (Python, PY)] {
        let files = source(lang, code);
        let findings = p.linter.lint(&files);
        assert!(findings.is_empty(), "{lang:?}: {findings:?}");
    }
    let go = source(Go, GO);
    let ts = source(Typescript, TS);
    assert!(p.differences(&go, &ts).is_empty());
    let inventory = p.inventory(&go);
    let create = inventory
        .iter()
        .find(|d| d.key.ends_with(".create"))
        .unwrap();
    assert_eq!(create.signature_rules, ["sdk.create"]);
    assert_eq!(create.symbol.parameters.len(), 2);
    let wrong = source(Typescript, &TS.replace("options?", "options"));
    let changes = p.differences(&go, &wrong);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "method:sandboxes_client.get");
}

#[test]
fn mismatches_show_expanded_expectations() {
    let p = policy();
    for (lang, code, detail) in [
        (
            Go,
            GO.replace(
                "ctx context.Context, id string",
                "id string, ctx context.Context",
            ),
            "expected name `ctx`",
        ),
        (
            Go,
            GO.replace("...CreateOption", "CreateOption"),
            "variadic=true",
        ),
        (
            Go,
            GO.replacen("context.Context", "contextXContext", 1),
            "expected type `context.Context`",
        ),
        (
            Typescript,
            TS.replace("options?", "options"),
            "optional=true",
        ),
        (Rust, RS.replace("&str", "String"), "expected type `&str`"),
        (
            Python,
            PY.replace("id: str", "id: str, extra: int"),
            "expected 1 parameters",
        ),
        (
            Python,
            PY.replace("id: str", "id: str = ''"),
            "optional=false",
        ),
    ] {
        let errors = p.linter.lint(&source(lang, &code));
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].message.contains(detail), "{errors:?}");
    }
}

#[test]
fn named_lists_nested_groups_and_explicit_empty() {
    let text = r#"
[types.id]
python='str'
[parameters.lookup]
python=['$id']
go=[]
[parameters.id]
python=[{name='id',type='$id'}]
[[rule]]
id='lookup'
kind='function'
signature='$lookup'
"#;
    let linter = compile(text).unwrap();
    assert!(
        linter
            .lint(&source(Python, "def get(id: str): ..."))
            .is_empty()
    );
    assert!(
        linter
            .lint(&source(Go, "package sdk\nfunc Get() {}\n"))
            .is_empty()
    );
    assert_eq!(
        linter
            .lint(&source(Go, "package sdk\nfunc Get(x int) {}\n"))
            .len(),
        1
    );
    let missing = linter.lint(&source(Typescript, "export function get() {}"));
    assert!(missing[0].message.contains("no Typescript parameters"));
}

#[test]
fn rejects_invalid_signatures() {
    let base = "[parameters.args]\ngo=[]\n[[rule]]\nid='lookup'\nlanguage='go'\nkind='function'\nsignature=";
    for tail in [
        "'$missing'",
        "'args'",
        "'$args'\nparameters=[]",
        "[{type='$typo'}]",
        "[{type='int', typo=true}]",
        "[{}]",
        "'$args'\nparameter_optional=[]",
    ] {
        assert!(compile(&format!("{base}{tail}")).is_err(), "{tail}");
    }
    assert!(compile(&format!("{base}'$args'").replace("go=[]", "go=['$args']")).is_err());
    assert!(compile(&format!("{base}'$args'").replace("go=[]", "python=[]")).is_err());
    assert!(compile(&format!("{base}[]").replace("'function'", "'field'")).is_err());
}
