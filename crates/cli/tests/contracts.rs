use mlang_core::{Diagnostic, Language};
use mlang_languages::parse;
use mlang_rules::compile;

fn lint(language: Language, code: &str, rule: &str) -> Vec<Diagnostic> {
    let policy = format!(
        "[[rule]]\nid='contract'\nmessage='SDK contract'\nrequire=true\npublic=true\n{rule}"
    );
    let src = parse("sdk".into(), language, code).unwrap();
    compile(&policy).unwrap().lint(&[src])
}

#[test]
fn fields_across_languages() {
    let rule = "kind='field'\nowner='^SandboxInfo$'\nselect='(?i)^displayname$'\ntype='^(string|String|str)$'";
    for (lang, code) in [
        (
            Language::Go,
            "package sdk\ntype SandboxInfo struct { ID, DisplayName string `json:\"name\"` }\n",
        ),
        (
            Language::Rust,
            "pub struct SandboxInfo {pub displayname: String}",
        ),
        (
            Language::Python,
            "class SandboxInfo:\n    displayName: str\n",
        ),
        (
            Language::Typescript,
            "export type SandboxInfo = {displayName: string};",
        ),
        (
            Language::Typescript,
            "export interface SandboxInfo {displayName: string}",
        ),
        (
            Language::Typescript,
            "export class SandboxInfo {constructor(public readonly displayName: string) {}}",
        ),
    ] {
        assert!(lint(lang, code, rule).is_empty(), "{code}");
        assert_eq!(
            lint(
                lang,
                code,
                &rule.replace("^(string|String|str)$", "^number$")
            )
            .len(),
            1
        );
    }
}

#[test]
fn typescript_modifiers() {
    let code = "export class Client { static async cloud<T>(options: Options, ...rest: T[]): Promise<Client> {throw Error()} }";
    let rule = "kind='method'\nselect='^cloud$'\nstatic=true\nasync=true\ngeneric_parameters=['^T$']\nparameter_optional=[false,false]\nparameter_variadic=[false,true]\nvariadic=true";
    assert!(lint(Language::Typescript, code, rule).is_empty());
    for changed in [
        code.replace("static ", ""),
        code.replace("options:", "options?:"),
        code.replace("async ", ""),
        code.replace("...", ""),
        code.replace("<T>", "<V>"),
    ] {
        assert_eq!(
            lint(Language::Typescript, &changed, rule).len(),
            1,
            "{changed}"
        );
    }
}

#[test]
fn fields_and_getters() {
    let code = "export class A {readonly value?: string; get displayName(): string {return ''} private bad_field: string; }";
    let field = "kind='field'\nreadonly=true\ntype='^string$'";
    assert!(
        lint(
            Language::Typescript,
            code,
            &format!("{field}\nselect='^value$'\noptional=true")
        )
        .is_empty()
    );
    assert!(
        lint(
            Language::Typescript,
            code,
            &format!("{field}\nselect='displayName'\ngetter=true")
        )
        .is_empty()
    );
    assert!(lint(Language::Typescript, code, "kind='field'\nforbid='_' ").is_empty());
    let py = "class A:\n    @property\n    def display_name(self) -> str: ...\n";
    assert!(
        lint(
            Language::Python,
            py,
            "kind='field'\ngetter=true\ntype='^str$'"
        )
        .is_empty()
    );
}

#[test]
fn required_groups_are_per_public_type() {
    let rule = "kind='type'\nselect='^Sandbox$'\nrequired_methods=['start','stop','refresh']\nrequired_fields=['limit','nextPageCursor']";
    let code = "export class Sandbox { start(){} private stop(){} limit: number; } export class Other {refresh(){} }";
    let errors = lint(Language::Typescript, code, rule);
    assert_eq!(errors.len(), 3);
    for member in ["Sandbox.stop", "Sandbox.refresh", "Sandbox.nextPageCursor"] {
        assert!(errors.iter().any(|e| e.message.contains(member)));
    }
}

#[test]
fn non_ts_modifiers() {
    assert!(
        lint(
            Language::Python,
            "class Client:\n    @staticmethod\n    async def cloud(opt=None, *args): ...\n",
            "kind='method'\nstatic=true\nasync=true\nparameter_optional=[true,false]\nvariadic=true"
        )
        .is_empty()
    );
    assert!(
        lint(
            Language::Rust,
            "impl Client { pub async fn cloud<T>(opt:T) {} }",
            "kind='method'\nstatic=true\nasync=true\ngeneric_parameters=1"
        )
        .is_empty()
    );
    assert!(
        lint(
            Language::Go,
            "package sdk\nfunc Cloud[T any](args ...T) {}\n",
            "kind='function'\nvariadic=true\ngeneric_parameters=['^T$']"
        )
        .is_empty()
    );
}
