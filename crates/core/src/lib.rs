use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Go,
    Python,
    Rust,
    Typescript,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Type,
    Function,
    Method,
    Field,
    Constant,
    Variable,
    Embedding,
    Implementation,
    Enum,
    Import,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Parameter {
    #[serde(skip)]
    pub positional_only: bool,
    pub optional: bool,
    pub variadic: bool,
    pub readonly: bool,
    pub name: String,
    pub annotation: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Modifiers {
    #[serde(rename = "static")]
    pub is_static: bool,
    #[serde(rename = "async")]
    pub is_async: bool,
    pub readonly: bool,
    pub optional: bool,
    pub getter: bool,
    pub generic_parameters: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct EnumValues {
    pub values: std::collections::BTreeSet<String>,
    pub unresolved: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Symbol {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enum_values: Option<EnumValues>,
    #[serde(rename = "trait", skip_serializing_if = "Option::is_none")]
    pub trait_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impl_target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver: Option<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub associated_types: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    pub overload: bool,
    #[serde(skip)]
    pub is_class: bool,
    pub modifiers: Modifiers,
    pub field_type: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub referenced_paths: Vec<String>,
    pub kind: Kind,
    pub name: String,
    pub owner: Option<String>,
    pub public: bool,
    pub parameters: Vec<Parameter>,
    pub returns: Option<String>,
    /// Go result types without local result names. Keep `returns` for source regexes.
    #[serde(skip)]
    pub unnamed_returns: Option<String>,
    pub line: usize,
    pub column: usize,
}

#[derive(Debug)]
pub struct Source {
    pub path: String,
    pub language: Language,
    pub symbols: Vec<Symbol>,
}

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub path: String,
    pub language: Language,
    pub line: usize,
    pub column: usize,
    pub rule: String,
    pub message: String,
}

pub trait Rule {
    fn check(&self, sources: &[Source], findings: &mut Vec<Diagnostic>);
}

#[derive(Default)]
pub struct Linter(Vec<Box<dyn Rule>>);

impl Linter {
    pub fn add(&mut self, rule: impl Rule + 'static) {
        self.0.push(Box::new(rule));
    }

    pub fn lint(&self, sources: &[Source]) -> Vec<Diagnostic> {
        let mut findings = Vec::new();
        for rule in &self.0 {
            rule.check(sources, &mut findings);
        }
        findings.sort_by(|a, b| {
            (&a.path, a.line, a.column, &a.rule).cmp(&(&b.path, b.line, b.column, &b.rule))
        });
        findings
    }
}
