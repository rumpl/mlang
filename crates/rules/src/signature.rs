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
    #[serde(skip)]
    keyword: bool,
}

impl Item {
    pub(crate) fn keyword(name: String, annotation: String, optional: bool) -> Self {
        Self::Parameter(Expected {
            name: Some(name),
            annotation: Some(annotation),
            semantic: None,
            optional,
            variadic: false,
            readonly: None,
            keyword: true,
        })
    }
    pub(crate) fn argument(
        name: Option<String>,
        annotation: String,
        optional: bool,
        variadic: bool,
    ) -> Self {
        Self::Parameter(Expected {
            name,
            annotation: Some(annotation),
            semantic: None,
            optional,
            variadic,
            readonly: None,
            keyword: false,
        })
    }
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
        Self::List(vec![Item::argument(name, annotation, optional, false)])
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
        if expansion.parameters.iter().any(|p| p.keyword) {
            let mut names = std::collections::BTreeSet::new();
            for name in expansion.parameters.iter().filter_map(|p| p.name.as_ref()) {
                ensure!(
                    names.insert(name),
                    "duplicate parameter `{name}` in keyword signature"
                );
            }
        }
        Ok(Resolved::Parameters(expansion.parameters))
    }
}

impl Resolved {
    pub(crate) fn first_type(&self) -> Option<&str> {
        let Self::Parameters(params) = self else {
            return None;
        };
        let p = params.first()?;
        p.semantic
            .as_ref()
            .map(|s| s.concrete.as_str())
            .or(p.annotation.as_deref())
    }
    // IDL variadics specify an element type. TypeScript annotates the rest array.
    // Run after expansion: a rest argument followed by options is handled separately.
    pub(crate) fn typescript_rest(&mut self) {
        if let Self::Parameters(params) = self
            && let Some(last) = params.last_mut().filter(|p| p.variadic)
            && let Some(annotation) = &mut last.annotation
        {
            let array = |element: &str| {
                if element.contains(['|', '&'])
                    || element.starts_with("readonly ")
                    || element.contains("=>")
                {
                    format!("({element})[]")
                } else {
                    format!("{element}[]")
                }
            };
            *annotation = array(annotation);
            if let Some(semantic) = &mut last.semantic {
                semantic.concrete = array(&semantic.concrete);
                semantic.expression = array(&semantic.expression);
            }
        }
    }

    // Only after group expansion do we know whether an options/token parameter
    // follows a variadic argument. A final rest parameter stays variadic.
    pub(crate) fn lower_nonfinal_variadics(
        &mut self,
        wrapper: &str,
        vocab: &Vocabulary,
        lang: Language,
    ) -> Result<()> {
        ensure!(
            wrapper.contains("{T}"),
            "variadic_before_options requires {{T}}"
        );
        if let Self::Parameters(params) = self
            && let Some((_, leading)) = params.split_last_mut()
        {
            for p in leading.iter_mut().filter(|p| p.variadic) {
                let element = p
                    .annotation
                    .as_deref()
                    .context("array conversion requires an element type")?;
                let annotation = wrapper.replace("{T}", element);
                p.semantic = Some(
                    vocab
                        .types
                        .resolve(&annotation, lang)?
                        .context("missing variadic array representation")?,
                );
                p.annotation = Some(annotation);
                p.variadic = false;
            }
        }
        Ok(())
    }
    pub fn semantic(&self, index: usize) -> Option<&crate::expression::Semantic> {
        match self {
            Self::Parameters(p) => p.get(index)?.semantic.as_ref(),
            Self::Unmapped(_) | Self::MissingType(_) => None,
        }
    }
    pub(crate) fn parameter_semantic(
        &self,
        index: usize,
        actual: &Parameter,
    ) -> Option<&crate::expression::Semantic> {
        let Self::Parameters(params) = self else {
            return None;
        };
        expected_at(params, index, actual)?.semantic.as_ref()
    }
    pub fn mismatch(&self, actual: &[Parameter]) -> Option<String> {
        let expected = match self {
            Self::Parameters(list) => list,
            Self::Unmapped(reason) | Self::MissingType(reason) => return Some(reason.clone()),
        };
        for option in expected.iter().filter(|p| p.keyword) {
            let name = option.name.as_deref().expect("keyword has a name");
            if !actual
                .iter()
                .any(|p| p.name == name && !p.positional_only && !p.variadic)
            {
                return Some(format!("missing keyword `{name}`"));
            }
        }
        if expected.len() != actual.len() {
            return Some(format!(
                "expected {} parameters, found {}",
                expected.len(),
                actual.len()
            ));
        }
        for (index, a) in actual.iter().enumerate() {
            let Some(e) = expected_at(expected, index, a) else {
                return Some(format!("unexpected keyword `{}`", a.name));
            };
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
            if e.keyword {
                return Some(format!("keyword `{}`: {detail}", a.name));
            }
            return Some(format!("parameter {}: {detail}", index + 1));
        }
        None
    }
}

// Only the expanded options block is unordered. Ordinary arguments retain their positions.
fn expected_at<'a>(
    params: &'a [Expected],
    index: usize,
    actual: &Parameter,
) -> Option<&'a Expected> {
    if let Some(param) = params.get(index).filter(|p| !p.keyword) {
        return Some(param);
    }
    params
        .iter()
        .find(|p| p.keyword && p.name.as_ref() == Some(&actual.name))
}
