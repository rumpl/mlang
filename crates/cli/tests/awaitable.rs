use mlang_core::{Language::Rust, Source};
use mlang_languages::parse;
use mlang_rules::{compile, load};
use std::path::Path;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/awaitable");
const POLICY: &str = include_str!("../../../examples/awaitable/mlang.toml");
const LIB: &str = include_str!("../../../examples/awaitable/lib.rs");
const IMPL: &str = include_str!("../../../examples/awaitable/request.rs");
fn files(code: &str) -> [Source; 2] {
    [
        parse("lib.rs".into(), Rust, LIB).unwrap(),
        parse("request.rs".into(), Rust, code).unwrap(),
    ]
}

#[test]
fn real_impl_across_files_passes_and_lookalikes_fail() {
    let policy = compile(POLICY).unwrap();
    let result = policy.lint(&files(IMPL));
    assert!(result.is_empty(), "{result:?}");
    for source in [
        "impl CreateSandboxRequest { pub fn into_future(self) -> Ready<Result<Sandbox>> { todo!() } }",
        "impl NotIntoFuture for CreateSandboxRequest { type Output = Result<Sandbox>; }",
        "impl<T> IntoFuture for T { type Output = Result<Sandbox>; }",
        "impl IntoFuture for &CreateSandboxRequest { type Output = Result<Sandbox>; }",
        "use std::future::IntoFuture as Await; impl Await for CreateSandboxRequest { type Output = Result<Sandbox>; }",
    ] {
        let errors = policy.lint(&files(source));
        assert!(
            errors.iter().any(|e| e.rule == "request.awaitable"),
            "{source}: {errors:?}"
        );
        assert!(errors.iter().any(|e| e.rule == "request.output"));
    }
}

#[test]
fn output_is_scoped_to_the_selected_impl() {
    let policy = compile(POLICY).unwrap();
    let other = "impl Other for CreateSandboxRequest {type Output = Result<Sandbox>;} impl IntoFuture for OtherRequest {type Output = Result<Sandbox>;}";
    for value in [
        "type Output = Result<Volume>;",
        "type Output = Result<SandboxExtra>;",
        "",
    ] {
        let wrong = IMPL.replace("type Output = Result<Sandbox>;", value);
        for code in [wrong.clone(), format!("{wrong}\n{other}")] {
            let errors = policy.lint(&files(&code));
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert_eq!(errors[0].rule, "request.output");
            assert_eq!(errors[0].path, "request.rs");
            assert!(errors[0].message.contains("Output"));
        }
    }
    let wrong = IMPL.replace("into_future(self)", "into_future(&self)");
    let errors = policy.lint(&files(&wrong));
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].rule, "request.consume");
    assert!(errors[0].message.contains("&self"));
}

#[test]
fn receivers_are_not_semantic_arguments() {
    for (actual, expected) in [
        ("self, ", "self"),
        ("mut self, ", "mut self"),
        ("&self, ", "&self"),
        ("&mut self, ", "&mut self"),
        ("&'a mut self, ", "&mut self"),
        ("", "none"),
    ] {
        let code = format!("impl Builder {{ pub fn set<'a>({actual}id: &str) {{}} }}");
        let config = format!(
            "[[rule]]\nid='receiver'\nkind='method'\nselect='^set$'\nrequire=true\nreceiver='{expected}'\nsignature=[{{name='id',type='&str'}}]"
        );
        let src = files(&code);
        let result = compile(&config).unwrap().lint(&src);
        assert!(result.is_empty(), "{code}: {result:?}");
        assert_eq!(src[1].symbols[0].parameters.len(), 1);
    }
}

#[test]
fn generics_and_qualified_traits() {
    let code = "impl<T> crate::api::Convert<Vec<T>> for crate::CreateSandboxRequest<T> where T: Send {type Output = Vec<T>;}";
    let config = r#"
[[rule]]
id='type'
kind='type'
select='^CreateSandboxRequest$'
implements=['Convert']
[[rule]]
id='impl'
kind='implementation'
owner='^CreateSandboxRequest$'
trait='^crate::api::Convert$'
require=true
[rule.associated_types]
Output='^Vec<T>$'
"#;
    let errors = compile(config).unwrap().lint(&files(code));
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn inventory_and_comparison_preserve_impl_details() {
    let policy = load(&Path::new(ROOT).join("mlang.toml")).unwrap();
    let original = files(IMPL);
    let inventory = policy.inventory(&original);
    let implementation = inventory
        .iter()
        .find(|d| d.key == "implementation:create_sandbox_request.into_future")
        .unwrap();
    assert_eq!(
        implementation.symbol.trait_path.as_deref(),
        Some("std::future::IntoFuture")
    );
    assert_eq!(
        implementation.semantic_associated_types["Output"],
        "$sandbox_result"
    );
    let method = inventory
        .iter()
        .find(|d| d.key == "method:create_sandbox_request.into_future")
        .unwrap();
    assert_eq!(method.symbol.receiver.as_deref(), Some("self"));
    assert!(method.symbol.parameters.is_empty());
    assert!(policy.differences(&original, &original).is_empty());
    for (from, to, kind) in [
        ("Result<Sandbox>", "Result<Secret>", "implementation"),
        ("into_future(self)", "into_future(&mut self)", "method"),
        (
            "std::future::IntoFuture",
            "other::IntoFuture",
            "implementation",
        ),
    ] {
        let diff = policy.differences(&original, &files(&IMPL.replace(from, to)));
        assert!(
            diff.iter()
                .any(|d| d.key.starts_with(kind) && d.reason == "signature")
        );
    }
}

#[test]
fn rejects_invalid_rust_contracts() {
    for body in [
        "kind='field'\nreceiver='self'",
        "kind='method'\nreceiver='bogus'",
        "kind='type'\nimplements=['[']",
        "kind='method'\nimplements=['Foo']",
        "kind='type'\nassociated_types={Output='Foo'}",
        "kind='implementation'\nassociated_types={Output='$undefined'}",
        "kind='implementation'\nlanguage='go'\nrequire=true",
    ] {
        assert!(
            compile(&format!("[[rule]]\nid='test'\n{body}")).is_err(),
            "{body}"
        );
    }
}
