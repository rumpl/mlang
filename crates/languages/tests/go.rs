use mlang_core::{Kind, Language};
use mlang_languages::parse;

#[test]
fn go_126_expression_allocations_preserve_declarations() {
    let code = r#"package sdk
var a = new("hello")
var b = new(42)
var c = new([]byte)
type Client struct{}
func (c *Client) Value() *int { return new(1 + 2) }
"#;
    let file = parse("sdk.go".into(), Language::Go, code).unwrap();
    let method = file
        .symbols
        .iter()
        .find(|s| s.kind == Kind::Method)
        .unwrap();
    assert_eq!(method.name, "Value");
    assert_eq!((method.line, method.column), (6, 18));
}

#[test]
fn expression_forms() {
    for arg in [
        "-1", "get()", "Point{}", "[]int{1}", "new(2)", "x + 1", "3.14",
    ] {
        let code = format!("package sdk\nvar p = new({arg})\n");
        parse("sdk.go".into(), Language::Go, &code).unwrap_or_else(|e| panic!("{arg}: {e}"));
    }
}

#[test]
fn malformed_go_still_fails() {
    for tail in ["new(1 + )", "new(42", "new(42)\nfunc broken("] {
        let code = format!("package sdk\nvar p = {tail}\n");
        assert!(parse("sdk.go".into(), Language::Go, &code).is_err());
    }
}
