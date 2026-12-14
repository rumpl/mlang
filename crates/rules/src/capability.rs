use crate::expression::Semantic;
use crate::{
    signature::{Resolved, Signature},
    vocabulary::Vocabulary,
};
use anyhow::{Context, Result, ensure};
use mlang_core::{Diagnostic, Kind, Language, Parameter, Rule, Source, Symbol};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Adapters = BTreeMap<String, Adapter>;
#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Style {
    GoOption,
    TypescriptField,
    RustSetter,
    PythonKeyword,
}
impl Style {
    fn language(self) -> Language {
        match self {
            Self::GoOption => Language::Go,
            Self::TypescriptField => Language::Typescript,
            Self::RustSetter => Language::Rust,
            Self::PythonKeyword => Language::Python,
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Adapter {
    kind: Style,
    #[serde(default)]
    prefix: String,
    returns: Option<String>,
    receiver: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Group {
    pub id: String,
    #[serde(skip)]
    logical_field: Option<String>,
    #[serde(skip)]
    required_owner: bool,
    inputs: BTreeMap<String, Input>,
    bindings: BTreeMap<String, Binding>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(rename = "type")]
    ty: String,
    #[serde(default)]
    optional: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    #[serde(default)]
    owners: Vec<String>,
    operation: Option<String>,
    #[serde(default)]
    overrides: BTreeMap<String, Override>,
}
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Override {
    name: Option<String>,
    owners: Option<Vec<String>>,
    signature: Option<Signature>,
}
pub(super) struct Check {
    id: String,
    logical_field: String,
    required_owner: bool,
    style: Style,
    owner: Option<String>,
    name: String,
    operation: Option<String>,
    arguments: Resolved,
    keywords: Vec<String>,
    returns: Option<Semantic>,
    receiver: Option<String>,
}
fn spelling(v: &Vocabulary, lang: Language, ty: &str) -> Result<Semantic> {
    if ty.starts_with('$') {
        return v
            .types
            .resolve(ty, lang)?
            .with_context(|| format!("missing {lang:?} spelling for {ty}"));
    }
    Ok(Semantic {
        expression: ty.into(),
        concrete: ty.into(),
    })
}
/// Lower one logical IDL field to the existing capability engine. The adapter
/// is private to this binding: a Go option family can differ per field.
pub(crate) struct FieldBinding {
    pub language: Language,
    pub logical_field: String,
    pub required_owner: bool,
    pub owners: Vec<String>,
    pub name: String,
    pub returns: Option<String>,
    pub signature: Option<Signature>,
}

impl Group {
    pub(crate) fn field(
        id: String,
        input: String,
        ty: String,
        optional: bool,
        binding: FieldBinding,
        adapters: &mut Adapters,
    ) -> Result<Self> {
        let kind = match binding.language {
            Language::Go => Style::GoOption,
            Language::Rust => Style::RustSetter,
            Language::Typescript => Style::TypescriptField,
            Language::Python => anyhow::bail!("use a keyword capability for Python"),
        };
        let adapter = Adapter {
            kind,
            prefix: String::new(),
            returns: binding.returns,
            receiver: None,
        };
        ensure!(
            adapters.insert(id.clone(), adapter).is_none(),
            "duplicate adapter {id}"
        );
        let exception = Override {
            name: Some(binding.name),
            owners: None,
            signature: binding.signature,
        };
        let target = Binding {
            owners: binding.owners,
            operation: None,
            overrides: BTreeMap::from([(input.clone(), exception)]),
        };
        Ok(Self {
            id: id.clone(),
            logical_field: Some(binding.logical_field),
            required_owner: binding.required_owner,
            inputs: BTreeMap::from([(input, Input { ty, optional })]),
            bindings: BTreeMap::from([(id, target)]),
        })
    }

    pub(super) fn install(
        self,
        adapters: &Adapters,
        v: &Vocabulary,
        compiled: &mut super::Compiled,
    ) -> Result<()> {
        ensure!(
            !self.id.trim().is_empty() && !self.inputs.is_empty() && !self.bindings.is_empty(),
            "capability needs id, inputs and bindings"
        );
        for (key, mut binding) in self.bindings {
            let adapter = adapters
                .get(&key)
                .with_context(|| format!("{}: unknown adapter {key}", self.id))?;
            let style = adapter.kind;
            let lang = style.language();
            ensure!(
                (style == Style::PythonKeyword) == binding.operation.is_some(),
                "{key}: operation required only for Python keywords"
            );
            ensure!(
                adapter.receiver.is_none() || style == Style::RustSetter,
                "{key}: receiver requires Rust setter"
            );
            ensure!(
                adapter.returns.is_none() || matches!(style, Style::GoOption | Style::RustSetter),
                "{key}: returns requires option or setter"
            );
            ensure!(
                adapter
                    .receiver
                    .as_deref()
                    .is_none_or(|r| matches!(r, "self" | "mut self" | "&self" | "&mut self")),
                "{key}: invalid Rust setter receiver"
            );
            for (input, spec) in &self.inputs {
                ensure!(
                    !input.trim().is_empty() && !spec.ty.trim().is_empty(),
                    "{key}: empty input name or type"
                );
                let exception = binding.overrides.remove(input).unwrap_or_default();
                let owners = exception.owners.as_ref().unwrap_or(&binding.owners);
                ensure!(
                    !owners.is_empty() || matches!(style, Style::GoOption | Style::PythonKeyword),
                    "{key}: missing owners for {input}"
                );
                ensure!(
                    owners.is_empty() || style != Style::GoOption,
                    "{key}: Go options are free functions"
                );
                ensure!(
                    owners.iter().all(|o| !o.is_empty())
                        && owners.iter().collect::<BTreeSet<_>>().len() == owners.len(),
                    "{key}: invalid owners"
                );
                let name = exception
                    .name
                    .unwrap_or_else(|| format!("{}{}", adapter.prefix, v.spelling(lang, input)));
                ensure!(!name.trim().is_empty(), "{key}: missing name for {input}");
                ensure!(
                    style != Style::TypescriptField || exception.signature.is_none(),
                    "{key}: field cannot have a signature"
                );
                let signature = exception.signature.unwrap_or_else(|| {
                    Signature::single(
                        (style == Style::PythonKeyword).then(|| name.clone()),
                        spec.ty.clone(),
                        spec.optional
                            && matches!(style, Style::TypescriptField | Style::PythonKeyword),
                    )
                });
                let mut targets: Vec<_> = owners.iter().cloned().map(Some).collect();
                if targets.is_empty() {
                    targets.push(None);
                }
                for owner in targets {
                    let keywords = if style == Style::PythonKeyword {
                        signature.keyword_names(v, lang)?
                    } else {
                        vec![]
                    };
                    let arguments = signature
                        .resolve(v, lang, true)
                        .with_context(|| format!("{}.{} ({key})", self.id, input))?;
                    let check = std::sync::Arc::new(Check {
                        id: self.id.clone(),
                        required_owner: self.required_owner,
                        logical_field: self
                            .logical_field
                            .clone()
                            .unwrap_or_else(|| format!("{}.{input}", self.id)),
                        style,
                        owner,
                        name: name.clone(),
                        operation: binding.operation.clone(),
                        arguments,
                        keywords,
                        returns: adapter
                            .returns
                            .as_ref()
                            .map(|t| spelling(v, lang, t))
                            .transpose()?,
                        receiver: adapter.receiver.clone(),
                    });
                    compiled.capabilities.push(check.clone());
                    compiled.linter.add(super::CompiledRule(check));
                }
            }
            ensure!(
                binding.overrides.is_empty(),
                "{key}: unknown input override {:?}",
                binding.overrides.keys()
            );
        }
        Ok(())
    }
}
impl Check {
    pub(super) fn requirement(&self, lang: Language, s: &Symbol) -> Option<&str> {
        (lang == self.style.language()
            && s.kind == self.kind()
            && s.owner == self.owner
            && &s.name == self.operation.as_ref().unwrap_or(&self.name))
        .then_some(&self.id)
    }
    pub(super) fn hints<'a>(
        &'a self,
        lang: Language,
        s: &Symbol,
        hints: &mut super::inventory::Hints<'a>,
    ) {
        if self.requirement(lang, s).is_none() {
            return;
        }
        hints.returns.extend(
            self.returns
                .iter()
                .filter(|r| r.expression.starts_with('$')),
        );
        if self.style == Style::TypescriptField {
            hints.field.extend(self.arguments.semantic(0));
            return;
        }
        for (i, p) in s.parameters.iter().enumerate() {
            let index = if self.style == Style::PythonKeyword {
                self.keywords.iter().position(|k| k == &p.name)
            } else {
                Some(i)
            };
            hints.parameters[i].extend(index.and_then(|j| self.arguments.semantic(j)));
        }
    }
    fn kind(&self) -> Kind {
        match self.style {
            Style::TypescriptField => Kind::Field,
            Style::RustSetter => Kind::Method,
            _ if self.owner.is_some() => Kind::Method,
            _ => Kind::Function,
        }
    }
    fn mismatch(&self, s: &Symbol) -> Option<String> {
        if let Some(ret) = &self.returns
            && s.returns.as_ref().is_none_or(|v| !ret.matches(v))
        {
            return Some(format!(
                "expected return {}, found {}",
                ret.concrete,
                s.returns.as_deref().unwrap_or("<untyped>")
            ));
        }
        if self.style == Style::TypescriptField && s.modifiers.is_static {
            return Some("expected an instance field".into());
        }
        if self.style == Style::RustSetter {
            if s.modifiers.is_static {
                return Some("expected an instance setter".into());
            }
            if let Some(expected) = &self.receiver
                && s.receiver.as_ref() != Some(expected)
            {
                return Some(format!("expected receiver {expected}"));
            }
            if self.returns.is_none()
                && !matches!(s.returns.as_deref(), Some("Self" | "&mut Self"))
                && s.returns != self.owner
            {
                return Some("expected a fluent return of Self, &mut Self or the builder".into());
            }
        }
        match self.style {
            Style::TypescriptField => self.arguments.mismatch(&[Parameter {
                annotation: s.field_type.clone(),
                optional: s.modifiers.optional,
                ..Default::default()
            }]),
            Style::PythonKeyword => {
                let mut args = vec![];
                for key in &self.keywords {
                    let Some(arg) = s
                        .parameters
                        .iter()
                        .find(|p| &p.name == key && !p.positional_only)
                    else {
                        return Some(format!("missing keyword `{key}`"));
                    };
                    args.push(arg.clone());
                }
                self.arguments.mismatch(&args)
            }
            _ => self.arguments.mismatch(&s.parameters),
        }
    }
}
impl Rule for Check {
    fn check(&self, files: &[Source], out: &mut Vec<Diagnostic>) {
        let language = self.style.language();
        let name = self.operation.as_ref().unwrap_or(&self.name);
        let mut failure = None;
        let mut anchor = None;
        for file in files.iter().filter(|f| f.language == language) {
            if !self.required_owner {
                anchor.get_or_insert((file.path.as_str(), 1, 1));
            }
            for s in file.symbols.iter().filter(|s| s.public) {
                if s.kind == Kind::Type && Some(&s.name) == self.owner.as_ref() {
                    anchor = Some((&file.path, s.line, s.column));
                }
                if s.kind != self.kind() || &s.name != name || s.owner != self.owner {
                    continue;
                }
                let Some(detail) = self.mismatch(s) else {
                    return;
                };
                failure = Some((file.path.as_str(), s.line, s.column, detail));
            }
        }
        let Some((path, line, column)) = anchor else {
            return;
        };
        let (path, line, column, detail) =
            failure.unwrap_or_else(|| (path, line, column, "missing declaration".into()));
        let owner = self
            .owner
            .as_ref()
            .map(|o| format!("{o}."))
            .unwrap_or_default();
        out.push(Diagnostic {
            path: path.into(),
            line,
            column,
            language,
            rule: self.id.clone(),
            message: format!("{} ({owner}{name}): {detail}", self.logical_field),
        });
    }
}
