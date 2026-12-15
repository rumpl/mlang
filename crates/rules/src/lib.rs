mod capability;
mod expression;
mod go_name;
mod idl;
mod inventory;
use expression::Pattern;
mod policy;
mod rust;
mod signature;
use std::sync::Arc;
mod vocabulary;
use anyhow::{Context, Result, ensure};
use globset::{Glob, GlobMatcher};
pub use inventory::{Declaration, Difference};
use mlang_core::{Diagnostic, Kind, Language, Linter, Rule, Source, Symbol};
pub use policy::load_analysis;
pub use policy::{Policy, compile, load};
use regex::Regex;
use serde::Deserialize;
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum Generics {
    Count(usize),
    Names(Vec<String>),
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    id: String,
    #[serde(skip)]
    contract_member: Option<String>,
    // Only generated member rules have a corresponding required type rule.
    #[serde(skip)]
    required_owner: Option<String>,
    #[serde(skip)]
    require_class: bool,
    #[serde(skip)]
    allow_inferred_getter: bool,
    #[serde(skip)]
    sync_void: bool,
    #[serde(skip)]
    variadic_before_options: Option<String>,
    #[serde(default)]
    message: String,
    kind: Kind,
    language: Option<Language>,
    path: Option<String>,
    owner: Option<String>,
    #[serde(rename = "trait")]
    trait_name: Option<String>,
    receiver: Option<String>,
    #[serde(default)]
    implements: Vec<String>,
    #[serde(default)]
    associated_types: std::collections::BTreeMap<String, String>,
    public: Option<bool>,
    select: Option<String>,
    #[serde(default)]
    require: bool,
    name: Option<String>,
    canonical_name: Option<String>,
    forbid: Option<String>,
    forbid_type_path: Option<String>,
    #[serde(rename = "type")]
    field_type: Option<String>,
    signature: Option<signature::Signature>,
    parameters: Option<Vec<String>>,
    parameter_types: Option<Vec<String>>,
    returns: Option<String>,
    #[serde(rename = "static")]
    is_static: Option<bool>,
    #[serde(rename = "async")]
    is_async: Option<bool>,
    readonly: Option<bool>,
    getter: Option<bool>,
    optional: Option<bool>,
    variadic: Option<bool>,
    parameter_optional: Option<Vec<bool>>,
    parameter_variadic: Option<Vec<bool>>,
    parameter_readonly: Option<Vec<bool>>,
    generic_parameters: Option<Generics>,
    #[serde(default)]
    required_methods: Vec<String>,
    #[serde(default)]
    required_fields: Vec<String>,
    #[serde(default)]
    required_values: Vec<String>,
}

impl Definition {
    fn required(id: String, kind: Kind, language: Language, message: String) -> Self {
        Self {
            contract_member: Some(id.clone()),
            required_owner: None,
            require_class: false,
            allow_inferred_getter: false,
            sync_void: false,
            variadic_before_options: None,
            id: format!("{id}.{language:?}").to_lowercase(),
            kind,
            language: Some(language),
            message,
            public: Some(true),
            require: true,
            path: None,
            owner: None,
            trait_name: None,
            receiver: None,
            implements: vec![],
            associated_types: Default::default(),
            select: None,
            name: None,
            canonical_name: None,
            forbid: None,
            forbid_type_path: None,
            field_type: None,
            signature: None,
            parameters: None,
            parameter_types: None,
            returns: None,
            is_static: None,
            is_async: None,
            readonly: None,
            getter: None,
            optional: None,
            variadic: None,
            parameter_optional: None,
            parameter_variadic: None,
            parameter_readonly: None,
            generic_parameters: None,
            required_methods: vec![],
            required_fields: vec![],
            required_values: vec![],
        }
    }

    fn validate(&self) -> Result<()> {
        let callable = matches!(self.kind, Kind::Method | Kind::Function);
        let member = matches!(self.kind, Kind::Method | Kind::Field);
        let legacy_parameters = self.parameters.is_some()
            || self.parameter_types.is_some()
            || self.parameter_optional.is_some()
            || self.parameter_variadic.is_some()
            || self.parameter_readonly.is_some()
            || self.variadic.is_some();
        ensure!(
            !(legacy_parameters && self.signature.is_some()),
            "signature cannot be combined with legacy parameter assertions or variadic"
        );
        let signature = legacy_parameters
            || self.signature.is_some()
            || self.returns.is_some()
            || self.is_async.is_some();
        let field = self.field_type.is_some() || self.readonly.is_some() || self.getter.is_some();
        let group = !self.required_methods.is_empty() || !self.required_fields.is_empty();
        ensure!(
            !self.id.trim().is_empty() && !self.message.trim().is_empty(),
            "empty id or message"
        );
        ensure!(
            self.require
                || !self.required_values.is_empty()
                || self.name.is_some()
                || self.forbid.is_some()
                || self.forbid_type_path.is_some()
                || signature
                || !self.implements.is_empty()
                || !self.associated_types.is_empty()
                || self.receiver.is_some()
                || field
                || group
                || self.is_static.is_some()
                || self.optional.is_some()
                || self.generic_parameters.is_some(),
            "missing assertion"
        );
        ensure!(
            member
                || ((self.owner.is_none()
                    || matches!(self.kind, Kind::Implementation | Kind::Embedding))
                    && self.is_static.is_none()
                    && self.optional.is_none()),
            "owner requires a method, field, embedding or implementation; static and optional require a method or field"
        );
        ensure!(
            self.kind != Kind::Import || self.public.is_none(),
            "imports have no visibility"
        );
        ensure!(
            self.forbid_type_path.is_none()
                || ((callable || matches!(self.kind, Kind::Field | Kind::Type | Kind::Enum))
                    && self.language == Some(Language::Typescript)),
            "forbid_type_path requires a TypeScript field, function, method, type or enum"
        );
        ensure!(
            !signature || callable,
            "signature requires method or function"
        );
        ensure!(
            !field
                || self.kind == Kind::Field
                || (matches!(self.kind, Kind::Constant | Kind::Variable)
                    && self.readonly.is_none()
                    && self.getter.is_none()),
            "type requires a field, constant or variable; readonly and getter require field"
        );
        ensure!(
            self.generic_parameters.is_none() || callable || self.kind == Kind::Type,
            "generic_parameters requires type, method or function"
        );
        ensure!(
            !group || self.kind == Kind::Type,
            "required members require type"
        );
        ensure!(
            self.required_values.is_empty() || self.kind == Kind::Enum,
            "required_values requires enum"
        );
        for names in [&self.required_methods, &self.required_fields] {
            let mut seen = HashSet::new();
            ensure!(
                names.iter().all(|n| !n.trim().is_empty() && seen.insert(n)),
                "empty or duplicate required member"
            );
        }
        let counts = [
            self.parameters.as_ref().map(Vec::len),
            self.parameter_types.as_ref().map(Vec::len),
            self.parameter_optional.as_ref().map(Vec::len),
            self.parameter_variadic.as_ref().map(Vec::len),
            self.parameter_readonly.as_ref().map(Vec::len),
        ];
        let mut counts = counts.into_iter().flatten();
        if let Some(n) = counts.next() {
            ensure!(counts.all(|v| v == n), "parameter counts disagree");
        }
        Ok(())
    }
}

struct Contract {
    def: Definition,
    rust: rust::RustChecks,
    signature: Option<signature::Resolved>,
    path: Option<GlobMatcher>,
    owner: Option<Regex>,
    select: Option<Regex>,
    name: Option<Regex>,
    forbid: Option<Regex>,
    forbid_type_path: Option<GlobMatcher>,
    parameters: Option<Vec<Regex>>,
    parameter_types: Option<Vec<Pattern>>,
    returns: Option<Pattern>,
    field_type: Option<Pattern>,
    generics: Option<Vec<Regex>>,
}

#[derive(Default)]
struct Compiled {
    linter: Linter,
    signatures: Vec<Arc<Contract>>,
    capabilities: Vec<Arc<capability::Check>>,
}
struct CompiledRule<T>(Arc<T>);
impl<T: Rule> Rule for CompiledRule<T> {
    fn check(&self, sources: &[Source], findings: &mut Vec<Diagnostic>) {
        self.0.check(sources, findings);
    }
}

fn build(
    rules: Vec<Definition>,
    vocab: &vocabulary::Vocabulary,
    capabilities: Vec<capability::Group>,
    adapters: &capability::Adapters,
) -> Result<Compiled> {
    ensure!(
        !rules.is_empty() || !capabilities.is_empty(),
        "empty policy"
    );
    let mut ids = HashSet::new();
    let mut compiled = Compiled::default();
    for group in capabilities {
        ensure!(
            ids.insert(group.id.clone()),
            "duplicate capability or rule: {}",
            group.id
        );
        group.install(adapters, vocab, &mut compiled)?;
    }
    for mut def in rules {
        if def.kind == Kind::Enum && def.message.is_empty() {
            def.message = format!("Required by {}", def.id);
        }
        if def.rust_only() {
            ensure!(
                def.language.is_none_or(|lang| lang == Language::Rust),
                "rule {}: trait and receiver checks require Rust",
                def.id
            );
            def.language = Some(Language::Rust);
            if def.message.is_empty() {
                def.message = format!("Required by {}", def.id);
            }
        }
        if def.message.is_empty()
            && (!def.required_methods.is_empty() || !def.required_fields.is_empty())
        {
            def.message = format!("Required by {}", def.id);
        }
        let id = def.id.clone();
        ensure!(ids.insert(id.clone()), "duplicate rule: {id}");
        let strict = def.language.is_some();
        for rule in vocab.expand(def).with_context(|| format!("rule {id}"))? {
            let contract =
                Contract::new(rule, vocab, strict).with_context(|| format!("rule {id}"))?;
            if contract.def.require
                || contract.signature.is_some()
                || contract.parameter_types.is_some()
                || contract.returns.is_some()
                || contract.field_type.is_some()
                || !contract.def.associated_types.is_empty()
            {
                let shared = Arc::new(contract);
                compiled.signatures.push(shared.clone());
                compiled.linter.add(CompiledRule(shared));
            } else {
                compiled.linter.add(contract);
            }
        }
    }
    Ok(compiled)
}

fn patterns(list: &[String]) -> Result<Vec<Regex>, regex::Error> {
    list.iter().map(|p| Regex::new(p)).collect()
}
fn matches_list<T, U>(
    expected: Option<&[T]>,
    actual: &[U],
    check: impl Fn(&T, &U) -> bool,
) -> bool {
    expected.is_none_or(|list| {
        list.len() == actual.len() && list.iter().zip(actual).all(|(a, b)| check(a, b))
    })
}
fn matches_text(pattern: &Option<Regex>, value: &Option<String>) -> bool {
    pattern
        .as_ref()
        .is_none_or(|r| value.as_ref().is_some_and(|v| r.is_match(v)))
}

impl Contract {
    fn new(mut def: Definition, vocab: &vocabulary::Vocabulary, strict: bool) -> Result<Self> {
        if def.signature.is_some() && def.message.is_empty() {
            def.message = format!("Required by {}", def.id);
        }
        def.validate()?;
        let rust = rust::RustChecks::compile(&def, &vocab.types)?;
        let type_pattern =
            |text: &String| Pattern::compile(text, &vocab.types, def.language, strict);
        let mut signature = def
            .signature
            .take()
            .map(|s| {
                s.resolve(
                    vocab,
                    def.language.context("signature needs a language")?,
                    strict,
                )
            })
            .transpose()?;
        if let (Some(sig), Some(wrapper)) = (&mut signature, &def.variadic_before_options) {
            sig.lower_nonfinal_variadics(
                wrapper,
                vocab,
                def.language.context("variadic mapping requires language")?,
            )?;
        }
        if def.contract_member.is_some()
            && def.language == Some(Language::Typescript)
            && let Some(sig) = &mut signature
        {
            sig.typescript_rest();
        }
        let pattern = |s: &Option<String>| s.as_deref().map(Regex::new).transpose();
        Ok(Self {
            path: def
                .path
                .as_deref()
                .map(Glob::new)
                .transpose()?
                .map(|g| g.compile_matcher()),
            signature,
            rust,
            owner: pattern(&def.owner)?,
            select: pattern(&def.select)?,
            name: pattern(&def.name)?,
            forbid: pattern(&def.forbid)?,
            forbid_type_path: def
                .forbid_type_path
                .as_deref()
                .map(Glob::new)
                .transpose()?
                .map(|g| g.compile_matcher()),
            returns: def.returns.as_ref().map(type_pattern).transpose()?,
            field_type: def.field_type.as_ref().map(type_pattern).transpose()?,
            parameters: def.parameters.as_deref().map(patterns).transpose()?,
            parameter_types: def
                .parameter_types
                .as_ref()
                .map(|ps| ps.iter().map(type_pattern).collect::<Result<Vec<_>>>())
                .transpose()?,
            generics: match &def.generic_parameters {
                Some(Generics::Names(names)) => Some(patterns(names)?),
                _ => None,
            },
            def,
        })
    }
    fn selects(&self, s: &Symbol) -> bool {
        (s.kind == self.def.kind
            || (self.def.kind == Kind::Enum
                && (s.enum_values.is_some() || (s.kind == Kind::Type && self.select.is_some()))))
            && self.def.public.is_none_or(|p| p == s.public)
            && matches_text(&self.owner, &s.owner)
            && self.rust.selects(s)
            && self.select.as_ref().is_none_or(|r| r.is_match(&s.name))
    }
    fn sync_void_error(&self, s: &Symbol) -> Option<String> {
        if !self.def.sync_void {
            return None;
        }
        let expected = match self.def.language? {
            Language::Go => None,
            Language::Rust if s.returns.is_none() => return None,
            Language::Rust => Some("()"),
            Language::Typescript => Some("void"),
            Language::Python if s.returns.is_none() => return None,
            Language::Python => Some("None"),
        };
        (s.returns.as_deref() != expected).then(|| {
            format!(
                "return: expected `{}`, found `{}`",
                expected.unwrap_or("no result"),
                s.returns.as_deref().unwrap_or("<untyped>")
            )
        })
    }
    fn type_error(&self, s: &Symbol) -> Option<String> {
        if let Some(error) = self.sync_void_error(s) {
            return Some(error);
        }
        if let Some(expected) = self.def.is_async
            && expected != s.modifiers.is_async
        {
            return Some(format!(
                "expected async={expected}, found async={}",
                s.modifiers.is_async
            ));
        }
        let mismatch = |label: &str, pattern: &Pattern, actual: Option<&str>| match pattern {
            Pattern::Missing(reason) => Some(reason.clone()),
            Pattern::Semantic(expected) if !actual.is_some_and(|v| expected.matches(v)) => {
                Some(format!(
                    "{label}: expected `{}` ({}), found `{}`",
                    expected.concrete,
                    expected.expression,
                    actual.unwrap_or("<untyped>")
                ))
            }
            Pattern::Regex(expected) if !actual.is_some_and(|v| expected.is_match(v)) => {
                Some(format!(
                    "{label}: expected `{expected}`, found `{}`",
                    actual.unwrap_or("<untyped>")
                ))
            }
            _ => None,
        };
        self.returns
            .as_ref()
            .and_then(|p| mismatch("return", p, s.returns.as_deref()))
            .or_else(|| {
                self.field_type
                    .as_ref()
                    .and_then(|p| mismatch("field", p, s.field_type.as_deref()))
            })
            .or_else(|| {
                self.parameter_types
                    .iter()
                    .flatten()
                    .enumerate()
                    .find_map(|(i, p)| {
                        mismatch(
                            &format!("parameter {}", i + 1),
                            p,
                            s.parameters.get(i).and_then(|p| p.annotation.as_deref()),
                        )
                    })
            })
    }
    fn mismatch(&self, s: &Symbol) -> Option<String> {
        if let Some(reason) = self
            .signature
            .as_ref()
            .and_then(|sig| sig.mismatch(&s.parameters))
        {
            return Some(format!("{}: {reason}", s.name));
        }
        (!self.accepts(s)).then(|| {
            self.type_error(s)
                .map_or_else(|| s.name.clone(), |reason| format!("{}: {reason}", s.name))
        })
    }
    fn accepts(&self, s: &Symbol) -> bool {
        let d = &self.def;
        let m = &s.modifiers;
        let p = &s.parameters;
        (!d.require_class || s.is_class)
            && self.sync_void_error(s).is_none()
            && self.name.as_ref().is_none_or(|r| r.is_match(&s.name))
            && !self.forbid.as_ref().is_some_and(|r| r.is_match(&s.name))
            && self.returns.as_ref().is_none_or(|p| {
                s.returns.as_ref().is_some_and(|v| p.is_match(v))
                    || (p.semantic().is_some()
                        && s.unnamed_returns.as_ref().is_some_and(|v| p.is_match(v)))
            })
            && self.field_type.as_ref().is_none_or(|p| {
                s.field_type
                    .as_ref()
                    .map_or(d.allow_inferred_getter && m.getter, |v| p.is_match(v))
            })
            && d.is_static.is_none_or(|v| v == m.is_static)
            && d.is_async.is_none_or(|v| v == m.is_async)
            && d.readonly.is_none_or(|v| v == m.readonly)
            && d.getter.is_none_or(|v| v == m.getter)
            && d.optional.is_none_or(|v| v == m.optional)
            && d.variadic.is_none_or(|v| v == p.iter().any(|p| p.variadic))
            && !matches!(d.generic_parameters,Some(Generics::Count(n)) if n!=m.generic_parameters.len())
            && matches_list(self.generics.as_deref(), &m.generic_parameters, |r, v| {
                r.is_match(v)
            })
            && matches_list(self.parameters.as_deref(), p, |r, v| r.is_match(&v.name))
            && matches_list(self.parameter_types.as_deref(), p, |r, v| {
                v.annotation.as_ref().is_some_and(|t| r.is_match(t))
            })
            && matches_list(d.parameter_optional.as_deref(), p, |b, v| *b == v.optional)
            && matches_list(d.parameter_variadic.as_deref(), p, |b, v| *b == v.variadic)
            && matches_list(d.parameter_readonly.as_deref(), p, |b, v| *b == v.readonly)
    }
    fn in_scope(&self, file: &Source) -> bool {
        self.path.as_ref().is_none_or(|g| g.is_match(&file.path))
    }

    fn check_group(
        &self,
        sources: &[Source],
        file: &Source,
        s: &Symbol,
        mut report: impl FnMut(String),
    ) {
        let d = &self.def;
        if d.required_methods.is_empty() && d.required_fields.is_empty() {
            return;
        }
        let members: Vec<_> = sources
            .iter()
            .filter(|f| {
                f.language == file.language
                    && self.in_scope(f)
                    && match file.language {
                        Language::Go => {
                            std::path::Path::new(&file.path).parent()
                                == std::path::Path::new(&f.path).parent()
                        }
                        Language::Rust => true,
                        _ => file.path == f.path,
                    }
            })
            .flat_map(|f| &f.symbols)
            .filter(|m| m.owner.as_ref() == Some(&s.name) && (!s.public || m.public))
            .collect();
        for (kind, label, names) in [
            (Kind::Method, "method", &d.required_methods),
            (Kind::Field, "field", &d.required_fields),
        ] {
            for name in names {
                if !members.iter().any(|m| m.kind == kind && &m.name == name) {
                    report(format!("missing {label} {}.{name}", s.name));
                }
            }
        }
    }
}

impl Rule for Contract {
    fn check(&self, sources: &[Source], findings: &mut Vec<Diagnostic>) {
        let mut languages = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for file in sources {
            if self.def.language.is_some_and(|l| l != file.language) {
                continue;
            }
            languages.insert(file.language);
            if !self.in_scope(file) {
                continue;
            }
            let mut overloads = HashSet::new();
            for s in file.symbols.iter().filter(|s| self.selects(s)) {
                seen.insert(file.language);
                let mut report = |what: String| {
                    findings.push(Diagnostic {
                        path: file.path.clone(),
                        language: file.language,
                        line: s.line,
                        column: s.column,
                        rule: self.def.id.clone(),
                        message: format!("{what}: {}", self.def.message),
                    })
                };
                if s.overload && self.def.require && self.def.select.is_some() {
                    if !overloads.insert((&s.owner, &s.name)) {
                        continue;
                    }
                    let variants = file.symbols.iter().filter(|v| {
                        v.overload && v.owner == s.owner && v.name == s.name && self.selects(v)
                    });
                    if let Some(reasons) = variants
                        .map(|v| self.mismatch(v))
                        .collect::<Option<BTreeSet<_>>>()
                    {
                        report(format!(
                            "no matching overload: {}",
                            reasons.into_iter().collect::<Vec<_>>().join("; ")
                        ));
                    }
                } else if let Some(reason) = self.mismatch(s) {
                    report(reason);
                }
                if let Some(glob) = &self.forbid_type_path {
                    for path in &s.referenced_paths {
                        if glob.is_match(path) {
                            report(format!("{} exposes a type from {path}", s.name));
                        }
                    }
                }
                if self.def.kind == Kind::Enum {
                    if let Some(values) = s.enum_values.as_ref().filter(|v| !v.unresolved) {
                        for expected in &self.def.required_values {
                            if !values.values.contains(expected) {
                                report(format!(
                                    "{}: missing serialized value `{expected}`",
                                    s.name
                                ));
                            }
                        }
                    } else {
                        report(format!("{}: unresolved serialized enum values", s.name));
                    }
                }
                self.rust.check(&self.def, s, sources, &mut report);
                self.check_group(sources, file, s, report);
            }
        }
        if self.def.require {
            for &language in languages.difference(&seen) {
                if let Some(owner) = &self.def.required_owner
                    && !sources
                        .iter()
                        .filter(|f| f.language == language)
                        .flat_map(|f| &f.symbols)
                        .any(|s| s.public && s.kind == Kind::Type && &s.name == owner)
                {
                    continue;
                }
                findings.push(Diagnostic {
                    path: self.def.path.clone().unwrap_or_else(|| ".".into()),
                    language,
                    line: 1,
                    column: 1,
                    rule: self.def.id.clone(),
                    message: format!("missing {:?}: {}", self.def.kind, self.def.message),
                });
            }
        }
    }
}
