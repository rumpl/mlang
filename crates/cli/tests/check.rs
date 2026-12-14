use mlang_core::Language;
use mlang_languages::parse;
use mlang_rules::compile;
use std::process::Command;

fn run(dir: &str, status: i32) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_mlang"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args([dir, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn examples() {
    assert_eq!(run("examples/pass", 0), serde_json::json!([]));
    let errors = run("examples/fail", 1);
    let ids: Vec<_> = errors
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["rule"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "client-entry-point",
            "go-reader",
            "client-methods",
            "ts-methods",
            "python-transport",
            "public-types"
        ]
    );
    assert_eq!(errors[1]["line"], 6);
    assert_eq!(errors[0]["language"], "python");
}

#[test]
fn same_contract_across_languages() {
    let rule = r#"[[rule]]
id='lookup'
kind='method'
owner='^Client$'
public=true
select='(?i)^lookup$'
parameters=['^key$']
parameter_types=['^(&?str|string)$']
returns='^(str|string|String)$'
require=true
message='Lookup needs a string key and returns a string.'"#;
    let sources = [
        (
            Language::Go,
            "package sdk\ntype Client interface { Lookup(key string) string }\n",
        ),
        (
            Language::Python,
            "class Client:\n    @classmethod\n    def lookup(cls, key: str) -> str: ...\n",
        ),
        (
            Language::Rust,
            "pub struct Client; impl Client { pub fn lookup(&self, key: &str) -> String { key.into() } }",
        ),
        (
            Language::Typescript,
            "export interface Client { lookup(key: string): string; }",
        ),
    ];
    for (language, code) in sources {
        let source = parse("test".into(), language, code).unwrap();
        let errors = compile(rule).unwrap().lint(std::slice::from_ref(&source));
        assert!(errors.is_empty(), "{source:?} {errors:?}");
        assert_eq!(
            compile(&rule.replace("^key$", "^id$"))
                .unwrap()
                .lint(&[source])
                .len(),
            1
        );
    }
}

#[test]
fn private_methods_and_other_owners_are_out_of_scope() {
    let source = parse(
        "a.ts".into(),
        Language::Typescript,
        "export class Client { private bad(): void {} } export interface Other { bad(): void; }",
    )
    .unwrap();
    assert_eq!(source.symbols.len(), 4);
    let rules=compile("[[rule]]\nid='test'\nkind='method'\nowner='^Client$'\npublic=true\nforbid='bad'\nmessage='no bad'").unwrap();
    assert!(rules.lint(&[source]).is_empty());
}

#[test]
fn invalid_inputs_do_not_pass() {
    assert!(parse("a.py".into(), Language::Python, "def broken(:").is_err());
    assert!(parse("a.rs".into(), Language::Rust, "pub fn broken(").is_err());
    let base = "[[rule]]\nid='unique'\nkind='type'\nmessage='name it'\n";
    for extra in [
        "",
        "name='['",
        "name='ok'\npublik=true",
        "parameters=[]",
        "name='ok'\n[[rule]]\nid='unique'\nkind='type'\nmessage='other'\nrequire=true",
    ] {
        assert!(compile(&format!("{base}{extra}")).is_err(), "{extra}");
    }
}
