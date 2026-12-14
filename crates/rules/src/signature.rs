use crate::vocabulary::Vocabulary;
use anyhow::{Context, Result, ensure};
use mlang_core::{Language, Parameter};
use serde::Deserialize;
use std::collections::BTreeMap;

pub(crate) type Groups = BTreeMap<String, BTreeMap<Language, Vec<Item>>>;

#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Signature {
    Group(String),
    List(Vec<Item>),
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Item {
    Group(String),
    Parameter(Expected),
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Expected {
    name: Option<String>,
    #[serde(rename = "type")]
    annotation: Option<String>,
    #[serde(skip)]
    semantic: Option<crate::expression::Semantic>,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    variadic: bool,
    readonly: Option<bool>,
}

pub(crate) enum Resolved {
    Parameters(Vec<Expected>),
    Unmapped(String),
    MissingType(String),
}

struct Expansion<'a> {
    vocabulary: &'a Vocabulary,
    language: Language,
    stack: Vec<String>,
    parameters: Vec<Expected>,
    missing: Option<String>,
    missing_type: Option<String>,
}

impl Expansion<'_> {
    fn group(&mut self, reference: &str) -> Result<()> {
        let key = reference
            .strip_prefix('$')
            .filter(|s| !s.is_empty())
            .context("signature groups must start with $ and have a name")?;
        let group = self
            .vocabulary
            .parameters
            .get(key)
            .with_context(|| format!("unknown parameter group {reference}"))?;
        ensure!(
            !self.stack.iter().any(|s| s == key),
            "cyclic parameter group {reference}"
        );
        if let Some(items) = group.get(&self.language) {
            self.stack.push(key.into());
            self.items(items)?;
            self.stack.pop();
        } else {
            self.missing = Some(format!(
                "no {:?} parameters for {reference}; use [] for none",
                self.language
            ));
        }
        Ok(())
    }
    fn items(&mut self, items: &[Item]) -> Result<()> {
        for item in items {
            match item {
                Item::Group(reference) => self.group(reference)?,
                Item::Parameter(p) => {
                    let mut p = p.clone();
                    ensure!(
                        p.name.as_ref().is_none_or(|s| !s.trim().is_empty())
                            && p.annotation.as_ref().is_none_or(|s| !s.trim().is_empty()),
                        "empty parameter name or type"
                    );
                    ensure!(
                        p.name.is_some() || p.annotation.is_some(),
                        "signature parameter needs a name or type"
                    );
                    if let Some(text) = p.annotation.as_deref().filter(|s| s.starts_with('$')) {
                        p.semantic = self.vocabulary.types.resolve(text, self.language)?;
                        if p.semantic.is_none() {
                            self.missing_type =
                                Some(format!("no {:?} spelling for {text}", self.language));
                        }
                    }
                    self.parameters.push(p);
                }
            }
        }
        Ok(())
    }
}

impl Signature {
    pub fn single(name: Option<String>, annotation: String, optional: bool) -> Self {
        Self::List(vec![Item::Parameter(Expected {
            name,
            annotation: Some(annotation),
            semantic: None,
            optional,
            variadic: false,
            readonly: None,
        })])
    }
    pub fn keyword_names(
        &self,
        vocabulary: &Vocabulary,
        language: Language,
    ) -> Result<Vec<String>> {
        let Resolved::Parameters(parameters) = self.resolve(vocabulary, language, true)? else {
            unreachable!()
        };
        parameters
            .into_iter()
            .map(|p| {
                p.name
                    .context("Python keyword signature requires parameter names")
            })
            .collect()
    }
    pub fn resolve(
        &self,
        vocabulary: &Vocabulary,
        language: Language,
        strict: bool,
    ) -> Result<Resolved> {
        let mut expansion = Expansion {
            vocabulary,
            language,
            stack: vec![],
            parameters: vec![],
            missing: None,
            missing_type: None,
        };
        match self {
            Self::Group(group) => expansion.group(group)?,
            Self::List(items) => expansion.items(items)?,
        }
        if let Some(reason) = expansion.missing_type {
            ensure!(!strict, "{reason}");
            return Ok(Resolved::MissingType(reason));
        }
        if let Some(reason) = expansion.missing {
            ensure!(!strict, "{reason}");
            return Ok(Resolved::Unmapped(reason));
        }
        Ok(Resolved::Parameters(expansion.parameters))
    }
}

impl Resolved {
    pub fn semantic(&self, index: usize) -> Option<&crate::expression::Semantic> {
        match self {
            Self::Parameters(p) => p.get(index)?.semantic.as_ref(),
            Self::Unmapped(_) | Self::MissingType(_) => None,
        }
    }
    pub fn mismatch(&self, actual: &[Parameter]) -> Option<String> {
        let expected = match self {
            Self::Parameters(list) => list,
            Self::Unmapped(reason) | Self::MissingType(reason) => return Some(reason.clone()),
        };
        if expected.len() != actual.len() {
            return Some(format!(
                "expected {} parameters, found {}",
                expected.len(),
                actual.len()
            ));
        }
        for (index, (e, a)) in expected.iter().zip(actual).enumerate() {
            let detail = if let Some(name) = &e.name
                && name != &a.name
            {
                format!("expected name `{name}`, found `{}`", a.name)
            } else if e.optional != a.optional {
                format!("expected optional={}, found {}", e.optional, a.optional)
            } else if e.variadic != a.variadic {
                format!("expected variadic={}, found {}", e.variadic, a.variadic)
            } else if let Some(readonly) = e.readonly
                && readonly != a.readonly
            {
                format!("expected readonly={readonly}, found {}", a.readonly)
            } else if let Some(annotation) = &e.annotation {
                let actual = a.annotation.as_deref().unwrap_or("<untyped>");
                // Go's legacy parameter_types includes the variadic prefix.
                let actual = if a.variadic {
                    actual.strip_prefix("...").unwrap_or(actual)
                } else {
                    actual
                };
                if let Some(semantic) = &e.semantic {
                    if semantic.matches(actual) {
                        continue;
                    }
                    format!(
                        "expected type `{}` ({annotation}), found `{actual}`",
                        semantic.concrete
                    )
                } else if annotation == actual {
                    continue;
                } else {
                    format!("expected type `{annotation}`, found `{actual}`")
                }
            } else {
                continue;
            };
            return Some(format!("parameter {}: {detail}", index + 1));
        }
        None
    }
}
