use mlang_core::Language;
use mlang_languages::parse;
use mlang_rules::compile;
use std::{fs, process::Command};

const POLICY: &str = r#"
[casing]
go='PascalCase'
typescript='camelCase'
python='snake_case'
rust='snake_case'
[types.duration]
go='time.Duration'
typescript='number'
python='datetime.timedelta'
rust='std::time::Duration'
[[rule]]
id='begin'
kind='method'
public=true
owner='^Client$'
canonical_name='begin_create'
parameter_types=['$duration']
require=true
[[rule]]
id='group'
kind='type'
public=true
select='^Client$'
require=true
required_methods=['begin_create']
"#;

#[test]
fn vocabulary_is_shared_and_type_spellings_are_literal() {
    let policy = compile(POLICY).unwrap();
    for (language, code) in [
        (
            Language::Go,
            "package sdk\ntype Client struct{}\nfunc (c Client) BeginCreate(wait time.Duration) {}\n",
        ),
        (
            Language::Python,
            "class Client:\n    def begin_create(self, wait: datetime.timedelta): ...\n",
        ),
        (
            Language::Rust,
            "pub struct Client; impl Client {pub fn begin_create(&self, wait: std::time::Duration) {}}",
        ),
        (
            Language::Typescript,
            "export interface Client {beginCreate(wait: number): void}",
        ),
    ] {
        let src = parse("api".into(), language, code).unwrap();
        let result = policy.lint(&[src]);
        assert!(result.is_empty(), "{result:?}");
    }
    let wrong = parse(
        "sdk.go".into(),
        Language::Go,
        "package sdk\ntype Client struct{}\nfunc (c Client) BeginCreate(wait timeXDuration) {}\n",
    )
    .unwrap();
    assert_eq!(policy.lint(&[wrong]).len(), 1);
    assert!(compile(&POLICY.replace("$duration", "$unknown")).is_err());
}

#[test]
fn compare_resolves_package_aliases_inheritance_and_exceptions() {
    let root = std::env::temp_dir().join(format!("mlang-surface-{}", std::process::id()));
    fs::create_dir_all(root.join("ts/src")).unwrap();
    fs::create_dir_all(root.join("go")).unwrap();
    let write = |p: &str, v: &str| fs::write(root.join(p), v).unwrap();
    write(
        "ts/package.json",
        r#"{"exports":{".":{"types":"./dist/public.d.ts","default":"./dist/public.js"}}}"#,
    );
    write("ts/src/public.ts", "export * from './barrel.js';");
    write(
        "ts/src/barrel.ts",
        "export { RealClient as Client } from './client';",
    );
    write(
        "ts/src/client.ts",
        "import { Base as Parent } from './base'; export class RealClient extends Parent { extra() {} } export interface Internal {bad_name: string}",
    );
    write(
        "ts/src/base.ts",
        "export class Base { private hidden(){} beginCreate(wait: number) {} }",
    );
    write(
        "go/sdk.go",
        "package sdk\ntype Client struct{}\nfunc (c Client) BeginCreate(wait time.Duration) {}\n",
    );
    write("mlang.toml", POLICY);
    let run = |args: &[&str], status| {
        let output = Command::new(env!("CARGO_BIN_EXE_mlang"))
            .args(args)
            .arg("--json")
            .current_dir(&root)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    run(&["ts"], 0);
    let inv = run(&["inventory", "ts"], 0);
    assert_eq!(inv.as_array().unwrap().len(), 3, "{inv}");
    assert_eq!(inv[0]["key"], "method:client.begin_create");
    assert_eq!(inv[0]["parameters"][0]["annotation"], "number");
    assert_eq!(inv[0]["semantic_parameter_types"][0], "$duration");
    assert_eq!(inv, run(&["inventory", "ts"], 0));
    let diff = run(&["compare", "go", "ts"], 1);
    assert_eq!(diff.as_array().unwrap().len(), 1, "{diff}");
    assert_eq!(diff[0]["key"], "method:client.extra");
    write(
        "mlang.toml",
        &format!("{POLICY}\n[compare.allow_missing]\ngo=['method:client.extra']"),
    );
    run(&["compare", "go", "ts"], 0);
    write(
        "ts/src/base.ts",
        "export class Base { beginCreate(wait: string) {} }",
    );
    assert_eq!(run(&["compare", "go", "ts"], 1)[0]["reason"], "signature");
    write(
        "ts/src/generated.ts",
        "export interface Wire { id: string }",
    );
    write(
        "ts/src/base.ts",
        "import type { Wire as Raw } from './generated'; export class Base { beginCreate(wait: number): Promise<Raw> { throw Error() } }",
    );
    write(
        "mlang.toml",
        &format!(
            "{POLICY}\n[[rule]]\nid='wire'\nkind='method'\nlanguage='typescript'\npublic=true\nforbid_type_path='**/generated.ts'\nmessage='Map wire types to domain models.'"
        ),
    );
    let leaks = run(&["ts"], 1);
    assert_eq!(leaks[0]["rule"], "wire");
    fs::remove_dir_all(root).unwrap();
}
