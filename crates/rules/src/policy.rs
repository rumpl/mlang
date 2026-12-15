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
use std::collections::{BTreeMap, BTreeSet};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Document {
    extends: Vec<PathBuf>,
    contracts: Vec<PathBuf>,
    profiles: BTreeMap<Language, toml::Table>,
    annotations: BTreeMap<String, super::idl::Convention>,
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
    contract_languages: BTreeSet<Language>,
    pub(crate) vocabulary: Vocabulary,
    pub(crate) compare: Comparison,
    include: GlobSet,
    exclude: GlobSet,
}

impl Policy {
    pub fn validate_languages(&self, files: &[mlang_core::Source]) -> Result<()> {
        if !self.contract_languages.is_empty() {
            for file in files {
                ensure!(
                    self.contract_languages.contains(&file.language),
                    "no contract profile for {:?} ({})",
                    file.language,
                    file.path
                );
            }
        }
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
    builtins: BTreeSet<Language>,
    documents: Vec<(Document, PathBuf)>,
}

// Keep explicit false, empty arrays and custom overrides. Named mappings merge
// by key, while a setting such as fallback is replaced in its entirety.
fn overlay(base: &mut toml::Table, settings: toml::Table) {
    for (key, value) in settings {
        if let (Some(toml::Value::Table(existing)), toml::Value::Table(extra)) =
            (base.get_mut(&key), &value)
        {
            existing.extend(extra.clone());
        } else {
            base.insert(key, value);
        }
    }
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
        let mut doc: Document = toml::from_str(&fs::read_to_string(&path)?)
            .with_context(|| format!("invalid policy {}", path.display()))?;
        for base in std::mem::take(&mut doc.extends) {
            if let Some(name) = base.to_str().and_then(|s| s.strip_prefix("builtin:")) {
                self.builtins.insert(match name {
                    "typescript" => Language::Typescript,
                    "go" => Language::Go,
                    "python" => Language::Python,
                    "rust" => Language::Rust,
                    _ => anyhow::bail!("unknown built-in profile {name}"),
                });
                continue;
            }
            self.visit(
                &path
                    .parent()
                    .context("missing policy directory")?
                    .join(base),
            )?;
        }
        let dir = path.parent().context("missing policy directory")?;
        self.documents.push((doc, dir.to_owned()));
        self.active.remove(&path);
        self.loaded.insert(path);
        Ok(())
    }

    fn merge(&mut self, doc: Document, dir: &Path) -> Result<()> {
        self.merged
            .contracts
            .extend(doc.contracts.iter().map(|p| dir.join(p)));
        for (lang, mut profile) in doc.profiles {
            if let Some(paths) = profile.get_mut("extensions") {
                for extension in paths
                    .as_array_mut()
                    .context("extensions must be an array")?
                {
                    let resolved =
                        dir.join(extension.as_str().context("extension must be a path")?);
                    *extension = toml::Value::String(
                        resolved.to_str().context("non-UTF8 extension path")?.into(),
                    );
                }
            }
            if self.builtins.contains(&lang) {
                overlay(self.merged.profiles.entry(lang).or_default(), profile);
            } else {
                self.merged.profiles.insert(lang, profile);
            }
        }
        self.merged.annotations.extend(doc.annotations);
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
    // Defaults precede every explicit document, independent of import order.
    for (lang, source) in [
        (Language::Typescript, include_str!("typescript.toml")),
        (Language::Go, include_str!("go.toml")),
        (Language::Python, include_str!("python.toml")),
        (Language::Rust, include_str!("rust.toml")),
    ] {
        if loader.builtins.contains(&lang) {
            loader.merge(toml::from_str(source)?, Path::new(""))?;
        }
    }
    for (doc, dir) in std::mem::take(&mut loader.documents) {
        loader.merge(doc, &dir)?;
    }
    let mut doc = loader.merged;
    let profiles = doc
        .profiles
        .into_iter()
        .map(|(lang, table)| {
            let profile: super::idl::Profile = table
                .try_into()
                .with_context(|| format!("invalid {lang:?} profile"))?;
            Ok((lang, profile))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let shared = (!doc.contracts.is_empty())
        .then(|| super::idl::Model::load(&doc.contracts, &mut doc.types))
        .transpose()?;
    let vocabulary = Vocabulary {
        casing: doc.casing,
        types: super::expression::Types::compile(doc.types, doc.representations)?,
        parameters: doc.parameters,
    };
    let mut bindings = super::idl::options::Bindings::default();
    doc.rule.extend(super::idl::compile(
        shared.as_ref(),
        &profiles,
        &doc.annotations,
        &vocabulary,
        &mut bindings,
    )?);
    doc.capability.extend(bindings.groups);
    for (id, adapter) in bindings.adapters {
        ensure!(
            doc.adapters.insert(id.clone(), adapter).is_none(),
            "duplicate adapter {id}"
        );
    }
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
        contract_languages: profiles.keys().copied().collect(),
        include: globs(doc.scan.include)?,
        exclude: globs(doc.scan.exclude)?,
    })
}

pub fn compile(text: &str) -> Result<Linter> {
    let doc: Document = toml::from_str(text)?;
    ensure!(
        doc.extends.is_empty()
            && doc.contracts.is_empty()
            && doc.profiles.is_empty()
            && doc.annotations.is_empty()
            && doc.scan.include.is_empty()
            && doc.scan.exclude.is_empty()
            && doc.scan.typescript_entrypoints.is_empty(),
        "use load(path) for extends, contracts or scan filters"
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
