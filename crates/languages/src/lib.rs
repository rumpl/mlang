mod enums;
mod go;
mod python;
mod python_surface;
mod rust;
mod rust_surface;
mod surface;
mod typescript;
pub use surface::Project;

use anyhow::{Context, Result, bail};
use mlang_core::{Kind, Language, Parameter, Source, Symbol};
use tree_sitter::{Node, Parser};

pub fn language(extension: &str) -> Option<Language> {
    match extension {
        "go" => Some(Language::Go),
        "py" | "pyi" => Some(Language::Python),
        "rs" => Some(Language::Rust),
        "ts" => Some(Language::Typescript),
        _ => None,
    }
}

pub fn parse(path: String, language: Language, code: &str) -> Result<Source> {
    let mut project = Project::default();
    project.add(path, language, code)?;
    Ok(project.finish(None, &[])?.remove(0))
}

fn parse_module(
    path: String,
    language: Language,
    code: &str,
    project: &mut Project,
) -> Result<Source> {
    let mut parser = Parser::new();
    let grammar = match language {
        Language::Go => tree_sitter_go::LANGUAGE,
        Language::Python => tree_sitter_python::LANGUAGE,
        Language::Rust => tree_sitter_rust::LANGUAGE,
        Language::Typescript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
    };
    parser.set_language(&grammar.into())?;
    let mut tree = parser.parse(code, None).context("parse interrupted")?;
    if language == Language::Go
        && tree.root_node().has_error()
        && let Some(reparsed) = go::retry_expression_calls(&mut parser, code, tree.root_node())
    {
        tree = reparsed;
    }
    let mut root = tree.root_node();
    if root.has_error() {
        while let Some(child) = root.children(&mut root.walk()).find(Node::has_error) {
            root = child;
        }
        let pos = root.start_position();
        bail!("{path}:{}:{}: syntax error", pos.row + 1, pos.column + 1);
    }
    let mut reader = Reader {
        code,
        symbols: Vec::new(),
        rust_info: Default::default(),
    };
    for child in children(root) {
        match language {
            Language::Go => reader.go(child, None),
            Language::Python => reader.python(child, None),
            Language::Rust => reader.rust(child),
            Language::Typescript => reader.typescript(child, false),
        }
    }
    project.enums.record(language, &path, root, &mut reader);
    if language == Language::Python {
        project.python.record(&path, root, &mut reader);
    }
    if language == Language::Rust {
        project
            .rust
            .insert(path.clone(), std::mem::take(&mut reader.rust_info));
    }
    if language == Language::Typescript {
        project.record(&path, root, &reader);
    }
    Ok(Source {
        path,
        language,
        symbols: reader.symbols,
    })
}

struct Reader<'a> {
    code: &'a str,
    symbols: Vec<Symbol>,
    rust_info: rust_surface::File,
}
fn children(n: Node<'_>) -> Vec<Node<'_>> {
    n.named_children(&mut n.walk())
        .filter(|c| !c.is_extra())
        .collect()
}
fn field<'a>(n: Node<'a>, key: &str) -> Option<Node<'a>> {
    n.child_by_field_name(key)
}
fn token(n: Node<'_>, kind: &str) -> bool {
    n.children(&mut n.walk()).any(|c| c.kind() == kind)
}

impl Reader<'_> {
    fn declaration(&self, n: Node<'_>, kind: Kind, name: Node<'_>, public: bool) -> Symbol {
        let mut s = self.symbol(kind, name, public);
        if let Some(params) = field(n, "type_parameters").or_else(|| field(n, "type_parameter")) {
            for p in children(params) {
                let names: Vec<_> = p.children_by_field_name("name", &mut p.walk()).collect();
                if names.is_empty() {
                    s.modifiers.generic_parameters.push(self.text(p).into());
                } else {
                    s.modifiers
                        .generic_parameters
                        .extend(names.into_iter().map(|id| self.text(id).to_owned()));
                }
            }
        }
        s.modifiers.is_async = token(n, "async")
            || children(n)
                .iter()
                .any(|c| c.kind() == "function_modifiers" && token(*c, "async"));
        s
    }
    fn text(&self, n: Node<'_>) -> &str {
        &self.code[n.byte_range()]
    }
    fn symbol(&self, kind: Kind, name: Node<'_>, public: bool) -> Symbol {
        let pos = name.start_position();
        Symbol {
            enum_values: None,
            trait_path: None,
            impl_target: None,
            receiver: None,
            associated_types: Default::default(),
            kind,
            name: self.text(name).trim_matches(['\'', '"', '`']).to_string(),
            owner: None,
            field_type: None,
            referenced_paths: Vec::new(),
            modifiers: Default::default(),
            overload: false,
            is_class: false,
            public,
            parameters: vec![],
            returns: None,
            unnamed_returns: None,
            line: pos.row + 1,
            column: pos.column + 1,
        }
    }
    fn import(&mut self, n: Node<'_>) {
        self.symbols.push(self.symbol(Kind::Import, n, false));
    }
    fn signature(&self, n: Node<'_>, s: &mut Symbol) {
        if let Some(params) = field(n, "parameters") {
            for p in children(params) {
                let name = field(p, "name")
                    .or_else(|| field(p, "pattern"))
                    .or_else(|| p.named_child(0))
                    .unwrap_or(p);
                if p.kind() == "positional_separator" {
                    for arg in &mut s.parameters {
                        arg.positional_only = true;
                    }
                }
                if matches!(
                    p.kind(),
                    "positional_separator" | "keyword_separator" | "self_parameter"
                ) {
                    continue;
                }
                s.parameters.push(Parameter {
                    name: self.text(name).trim_start_matches(['*', '.']).into(),
                    optional: p.kind() == "optional_parameter" || field(p, "value").is_some(),
                    variadic: matches!(p.kind(), "list_splat_pattern" | "dictionary_splat_pattern")
                        || matches!(
                            name.kind(),
                            "rest_pattern" | "list_splat_pattern" | "dictionary_splat_pattern"
                        ),
                    readonly: token(p, "readonly"),
                    positional_only: false,
                    annotation: field(p, "type")
                        .map(|t| self.text(t).trim_start_matches(':').trim().into()),
                });
            }
        }
        s.returns =
            field(n, "return_type").map(|t| self.text(t).trim_start_matches(':').trim().into());
    }
}
