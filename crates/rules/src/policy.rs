use super::{
    Definition, build,
    inventory::Comparison,
    vocabulary::{Case, Vocabulary},
};
use anyhow::{Context, Result, ensure};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use mlang_core::Language;
use mlang_core::Linter;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Document {
    extends: Vec<PathBuf>,
    scan: Scan,
    rule: Vec<Definition>,
    casing: BTreeMap<Language, Case>,
    types: BTreeMap<String, super::expression::Alias>,
    representations: BTreeMap<String, super::expression::Representation>,
    parameters: super::signature::Groups,
    compare: Comparison,
    adapters: super::capability::Adapters,
    capability: Vec<super::capability::Group>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Scan {
    typescript_entrypoints: Vec<String>,
    include: Vec<String>,
    exclude: Vec<String>,
}

pub struct Policy {
    pub linter: Linter,
    pub(super) signatures: Vec<std::sync::Arc<super::Contract>>,
    pub(super) capabilities: Vec<std::sync::Arc<super::capability::Check>>,
    pub typescript_entrypoints: Vec<String>,
    pub(crate) vocabulary: Vocabulary,
    pub(crate) compare: Comparison,
    include: GlobSet,
    exclude: GlobSet,
}

impl Policy {
    pub fn validate_languages(&self, files: &[mlang_core::Source]) -> Result<()> {
        for contract in &self.signatures {
            if !files
                .iter()
                .any(|file| contract.def.language == Some(file.language) && contract.in_scope(file))
            {
                continue;
            }
            for p in contract
                .returns
                .iter()
                .chain(&contract.field_type)
                .chain(contract.parameter_types.iter().flatten())
            {
                if let super::Pattern::Missing(reason) = p {
                    anyhow::bail!("rule {}: {reason}", contract.def.id);
                }
            }
            if let Some(super::signature::Resolved::MissingType(reason)) = &contract.signature {
                anyhow::bail!("rule {}: {reason}", contract.def.id);
            }
        }
        Ok(())
    }
    pub fn includes(&self, path: &str) -> bool {
        (self.include.is_empty() || self.include.is_match(path)) && !self.exclude.is_match(path)
    }
}

fn globs(patterns: Vec<String>) -> Result<GlobSet> {
    let mut set = GlobSetBuilder::new();
    for p in patterns {
        set.add(GlobBuilder::new(&p).literal_separator(true).build()?);
    }
    Ok(set.build()?)
}

#[derive(Default)]
struct Loader {
    active: HashSet<PathBuf>,
    loaded: HashSet<PathBuf>,
    merged: Document,
}

impl Loader {
    fn visit(&mut self, path: &Path) -> Result<()> {
        let path = path
            .canonicalize()
            .with_context(|| format!("reading policy {}", path.display()))?;
        if self.loaded.contains(&path) {
            return Ok(());
        }
        ensure!(
            self.active.insert(path.clone()),
            "policy cycle at {}",
            path.display()
        );
        let doc: Document = toml::from_str(&fs::read_to_string(&path)?)
            .with_context(|| format!("invalid policy {}", path.display()))?;
        for base in doc.extends {
            self.visit(
                &path
                    .parent()
                    .context("missing policy directory")?
                    .join(base),
            )?;
        }
        self.merged.scan.include.extend(doc.scan.include);
        self.merged.scan.exclude.extend(doc.scan.exclude);
        self.merged.rule.extend(doc.rule);
        self.merged
            .scan
            .typescript_entrypoints
            .extend(doc.scan.typescript_entrypoints);
        self.merged.casing.extend(doc.casing);
        for (key, alias) in doc.types {
            let base = self.merged.types.entry(key).or_default();
            if alias.expression.is_some() {
                base.expression = alias.expression;
            }
            base.mappings.extend(alias.mappings);
        }
        for (key, repr) in doc.representations {
            let base = self.merged.representations.entry(key.clone()).or_default();
            if let Some(params) = repr.parameters {
                ensure!(
                    base.parameters.as_ref().is_none_or(|old| old == &params),
                    "conflicting parameters for representation {key}"
                );
                base.parameters = Some(params);
            }
            base.mappings.extend(repr.mappings);
        }
        for (key, values) in doc.parameters {
            self.merged
                .parameters
                .entry(key)
                .or_default()
                .extend(values);
        }
        self.merged.compare.merge(doc.compare);
        self.merged.adapters.extend(doc.adapters);
        self.merged.capability.extend(doc.capability);
        self.active.remove(&path);
        self.loaded.insert(path);
        Ok(())
    }
}

pub fn load(path: &Path) -> Result<Policy> {
    load_inner(Some(path), false)
}

pub fn load_analysis(path: Option<&Path>) -> Result<Policy> {
    load_inner(path, true)
}

fn load_inner(path: Option<&Path>, analysis: bool) -> Result<Policy> {
    let mut loader = Loader::default();
    if let Some(path) = path {
        loader.visit(path)?;
    }
    let doc = loader.merged;
    let vocabulary = Vocabulary {
        casing: doc.casing,
        types: super::expression::Types::compile(doc.types, doc.representations)?,
        parameters: doc.parameters,
    };
    let compiled = if analysis && doc.rule.is_empty() && doc.capability.is_empty() {
        super::Compiled::default()
    } else {
        build(doc.rule, &vocabulary, doc.capability, &doc.adapters)?
    };
    Ok(Policy {
        linter: compiled.linter,
        signatures: compiled.signatures,
        capabilities: compiled.capabilities,
        vocabulary,
        compare: doc.compare,
        typescript_entrypoints: doc.scan.typescript_entrypoints,
        include: globs(doc.scan.include)?,
        exclude: globs(doc.scan.exclude)?,
    })
}

pub fn compile(text: &str) -> Result<Linter> {
    let doc: Document = toml::from_str(text)?;
    ensure!(
        doc.extends.is_empty()
            && doc.scan.include.is_empty()
            && doc.scan.exclude.is_empty()
            && doc.scan.typescript_entrypoints.is_empty(),
        "use load(path) for extends or scan filters"
    );
    build(
        doc.rule,
        &Vocabulary {
            casing: doc.casing,
            types: super::expression::Types::compile(doc.types, doc.representations)?,
            parameters: doc.parameters,
        },
        doc.capability,
        &doc.adapters,
    )
    .map(|compiled| compiled.linter)
}
