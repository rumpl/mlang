use mlang_core::Language::*;
use mlang_languages::parse;
use mlang_rules::{compile, load};
use serde_json::Value;
use std::{path::Path, process::Command};
const ROOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/representations"
);
fn run(args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_mlang"))
        .current_dir(ROOT)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}
#[test]
fn four_language_policy_lints_and_surfaces_shape_errors() {
    assert_eq!(run(&["pass"], 0), serde_json::json!([]));
    let errors = run(&["fail"], 1);
    let errors = errors.as_array().unwrap();
    assert_eq!(errors.len(), 12, "{errors:?}");
    for (lang, rule, detail) in [
        ("go", "sdk.client", "**SandboxesClient"),
        ("rust", "sdk.client", "&SandboxesClient"),
        ("typescript", "sdk.list", "Promise<Page<Sandbox>>"),
        ("rust", "rust.create-output", "Result<Volume>"),
        ("rust", "sdk.create", "CreateSandboxRequest"),
        ("python", "sdk.create", "dict[str, str]"),
        ("go", "sdk.labels", "*CreateOption"),
        ("rust", "sdk.labels", "&BTreeMap"),
        ("typescript", "sdk.labels", "Record<string,number>"),
    ] {
        assert!(
            errors.iter().any(|e| e["language"] == lang
                && e["rule"] == rule
                && e["message"].as_str().unwrap().contains(detail)),
            "{lang}/{rule} missing {detail}: {errors:?}"
        );
    }
}
#[test]
fn inventory_and_compare_use_rule_specific_contracts() {
    assert_eq!(
        run(
            &[
                "compare",
                "pass/sdk.go",
                "pass/sdk.ts",
                "-c",
                "compare.toml"
            ],
            0
        ),
        serde_json::json!([])
    );
    let changes = run(
        &[
            "compare",
            "pass/sdk.go",
            "fail/sdk.ts",
            "-c",
            "compare.toml",
        ],
        1,
    );
    assert_eq!(changes[0]["key"], "function:list_sandboxes");
    let inventory = run(&["inventory", "pass"], 0);
    let find = |lang: &str, key: &str| {
        inventory
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["key"] == key && e["language"] == lang)
            .unwrap()
    };
    let ts = find("typescript", "function:list_sandboxes");
    assert_eq!(ts["returns"], "Promise<Page<Sandbox>>");
    assert_eq!(ts["semantic_returns"], "$result<$page<$handle<Sandbox>>>");
    assert_eq!(
        find("go", "function:list_sandboxes")["returns"],
        "(Page[*Sandbox],error)"
    );
    assert_eq!(
        find("rust", "function:create")["returns"],
        "CreateSandboxRequest"
    );
    for lang in ["python", "typescript", "rust", "go"] {
        let create = find(lang, "function:create");
        assert_eq!(create["semantic_returns"], "$create_request");
        assert_eq!(create["semantic_parameter_types"][0], "$map<$text, $text>");
        assert_eq!(
            find(lang, "field:client.sandboxes")["semantic_field_type"],
            "$resource_client<SandboxesClient>"
        );
    }
    assert_eq!(
        find("rust", "implementation:create_sandbox_request.into_future")["semantic_associated_types"]
            ["Output"],
        "$result<$handle<Sandbox>>"
    );
    assert_eq!(
        find("go", "function:with_labels")["semantic_returns"],
        "$handle<CreateOption>"
    );
    assert_eq!(
        find("rust", "method:create_sandbox_request.labels")["semantic_parameter_types"][0],
        "$map<$text, $text>"
    );
    let policy = load(&Path::new(ROOT).join("mlang.toml")).unwrap();
    let go = parse(
        "sdk.go".into(),
        Go,
        "package sdk\nfunc ListSandboxes(cursor *string) (Page[*Sandbox],error){panic(0)}\n",
    )
    .unwrap();
    let ts = |result: &str| {
        parse(
            "api.ts".into(),
            Typescript,
            &format!("export declare function listSandboxes(cursor: string|undefined): {result};"),
        )
        .unwrap()
    };
    assert!(
        policy
            .differences(std::slice::from_ref(&go), &[ts("Promise< Page<Sandbox> >")])
            .is_empty()
    );
    assert_eq!(policy.differences(&[go], &[ts("Page<Sandbox>")]).len(), 1);
}
#[test]
fn ambiguity_does_not_invent_a_contract() {
    let policy = load(&Path::new(ROOT).join("mlang.toml")).unwrap();
    let src=parse("sdk.ts".into(),Typescript,"export declare function other(): Promise<Sandbox>; export declare function client(): SandboxesClient;").unwrap();
    for item in policy.inventory(&[src]) {
        assert!(item.semantic_returns.is_none());
        assert!(item.symbol.returns.is_some());
    }
}
#[test]
fn invalid_definitions_are_actionable() {
    let rule = "\n[[rule]]\nid='test'\nkind='function'\nmessage='return'\nlanguage='rust'\n";
    let repr = "[representations.wrap]\nparameters=['T']\nrust='Wrapper<{T}>'\n";
    for (defs, expr, reason) in [
        (repr, "$absent<Foo>", "unknown representation"),
        (repr, "$absent", "unknown semantic type"),
        (repr, "$wrap<A,B>", "expects 1"),
        (repr, "$wrap<$wrap<Foo>", "expected `,` or `>`"),
        (repr, "$wrap<>", "empty argument"),
        (repr, "$wrap<Foo>>", "unexpected trailing"),
        (repr, "$wrap<$absent>", "unknown semantic type"),
        (
            "[representations.wrap]\nparameters=['T']\nrust='{Bad}'",
            "$wrap<A>",
            "unknown placeholder",
        ),
        (
            "[representations.wrap]\nparameters=['T','T']\nrust='{T}'",
            "$wrap<A>",
            "duplicate parameter",
        ),
        (
            "[types.a]\nexpression='$b'\n[types.b]\nexpression='$a'",
            "$a",
            "recursive",
        ),
        (
            "[representations.wrap]\nparameters=['T']\nrust='$wrap<{T}>'",
            "$wrap<A>",
            "recursive",
        ),
        (
            "[representations.wrap]\nparameters=['T']\ngo='*{T}'",
            "$wrap<A>",
            "missing Rust mapping",
        ),
        (
            "[types.wrap]\nrust='A'\n[representations.wrap]\nparameters=['T']\nrust='{T}'",
            "$wrap<A>",
            "ambiguous",
        ),
    ] {
        let cfg = format!("{defs}{rule}returns='{expr}'");
        let err = compile(&cfg)
            .err()
            .unwrap_or_else(|| panic!("accepted {cfg}"));
        assert!(format!("{err:#}").contains(reason), "{cfg}: {err:#}");
    }
}
#[test]
fn nested_template_composition_preserves_literal_regexes() {
    let cfg = r#"
[representations.boxed]
parameters=['T']
rust='Box<{T}>'
[representations.items]
parameters=['T']
rust='Vec<$boxed<{T}>>'
[[rule]]
id='nested'
kind='function'
language='rust'
returns='$items<$boxed<T>>'
parameter_types=['^&str$']
message='wrap twice'
"#;
    let policy = compile(cfg).unwrap();
    let src = parse(
        "api.rs".into(),
        Rust,
        "pub fn build(s:&str)->Vec<Box<Box<T>>> {todo!()}",
    )
    .unwrap();
    assert!(policy.lint(&[src]).is_empty());
}
