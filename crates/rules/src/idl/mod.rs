//! A declaration front end. The normal policy engine owns all SDK matching.
mod awaitable;
mod calls;
mod constraints;
mod errors;
mod model;
pub(crate) mod options;
mod parser;

use crate::{
    Definition, Generics,
    signature::{Item as Argument, Signature},
    vocabulary::Vocabulary,
};
use anyhow::{Context, Result, ensure};
use heck::ToSnakeCase;
use mlang_core::{Kind, Language};
pub(crate) use model::Model;
use parser::{Decl, Item, Member, Ty};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

type Map<T> = BTreeMap<String, T>;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Profile {
    pub extensions: Vec<PathBuf>,
    options: Map<options::Options>,
    options_strategy: options::Strategy,
    names: Map<String>,
    error_getters: Map<String>,
    argument_names: Map<String>,
    parameter_types: Map<String>,
    borrow_before: Map<String>,
    builders: Map<String>,
    rest_array: Option<String>,
    public_names: Option<String>,
    symbol_keys: BTreeSet<String>,
    fields: Map<constraints::FieldRequirement>,
    option_fields: Map<constraints::OptionField>,
    all_optional: BTreeSet<String>,
    native_types: BTreeSet<String>,
    types: Map<String>,
    before: Vec<Argument>,
    after: Vec<Argument>,
    fallback: Vec<Argument>,
    result: Option<String>,
    void: Option<String>,
    async_result: Option<String>,
    async_void: Option<String>,
    async_keyword: Option<bool>,
    optional: Option<String>,
    suffix: String,
    accessors: BTreeSet<String>,
    field_suffixes: Map<String>,
    variadic_before_options: Option<String>,
    open_enums: bool,
    awaitable: Option<String>,

    required_fields: BTreeSet<String>,
    optional_fields: bool,
    annotations: Map<Convention>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Convention {
    cancellable: bool,
    // A configuration group replaces the fallback options, not cancellation
    // parameters that must always appear before or after the arguments.
    options: Option<String>,
    options_parameter: Option<String>,
    argument_types: Map<String>,
    rest_array: Option<String>,
    returns: Option<String>,
    representation: Option<String>,
    property: bool,
    #[serde(rename = "static")]
    is_static: bool,
    no_fallback: bool,
    derive: Option<Derived>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Derived {
    name: String,
    returns: String,
    options: Option<String>,
}

pub(crate) fn compile(
    shared: Option<&Model>,
    profiles: &BTreeMap<Language, Profile>,
    conventions: &Map<Convention>,
    vocab: &Vocabulary,
    bindings: &mut options::Bindings,
) -> Result<Vec<Definition>> {
    let Some(shared) = shared else {
        ensure!(
            profiles.is_empty() && conventions.is_empty(),
            "profiles require contracts"
        );
        return Ok(vec![]);
    };
    ensure!(
        !profiles.is_empty(),
        "contracts require at least one profile"
    );
    let mut rules = vec![];
    for (&lang, profile) in profiles {
        let model = shared.extended(&profile.extensions, lang)?;
        let mut compiler = Compiler {
            lang,
            profile,
            conventions,
            vocab,
            model: &model,
            representations: Map::new(),
            awaitables: Map::new(),
            option_owners: BTreeSet::new(),
            options: Map::new(),
            expanded_options: Map::new(),
            keyword_records: Map::new(),
            bindings,
            rules: &mut rules,
        };
        compiler
            .run()
            .with_context(|| format!("{lang:?} contract"))?;
    }
    Ok(rules)
}

struct Compiler<'a> {
    lang: Language,
    profile: &'a Profile,
    conventions: &'a Map<Convention>,
    vocab: &'a Vocabulary,
    model: &'a Model,
    representations: Map<String>,
    awaitables: Map<String>,
    option_owners: BTreeSet<String>,
    options: Map<options::Options>,
    expanded_options: Map<Vec<Argument>>,
    // Inferred keyword records and whether a separate value use requires the class.
    keyword_records: Map<bool>,
    bindings: &'a mut options::Bindings,
    rules: &'a mut Vec<Definition>,
}
fn exact(s: &str) -> String {
    format!("^{}$", regex::escape(s))
}
fn wrap(pattern: &str, value: &str) -> String {
    pattern.replace("{T}", value)
}

impl<'a> Compiler<'a> {
    fn binding(&self, value: String) -> Result<String> {
        if value.starts_with('$') {
            // Keep semantic expressions intact for inventory and compare.
            Ok(value)
        } else {
            self.vocab.types.render_binding(&value, self.lang)
        }
    }
    fn assertion(&self, value: String) -> Result<String> {
        let value = self.binding(value)?;
        Ok(if value.starts_with('$') {
            value
        } else {
            exact(&value)
        })
    }
    fn convention(&self, tag: &str) -> Result<&Convention> {
        use std::sync::LazyLock;
        static CANCELLABLE: LazyLock<Convention> = LazyLock::new(|| Convention {
            cancellable: true,
            ..Default::default()
        });
        static ACCESSOR: LazyLock<Convention> = LazyLock::new(Convention::default);

        self.profile
            .annotations
            .get(tag)
            .or_else(|| self.conventions.get(tag))
            .or(match tag {
                "cancellable" => Some(&*CANCELLABLE),
                "accessor" => Some(&*ACCESSOR),

                _ => None,
            })
            .with_context(|| format!("unknown annotation @{tag}"))
    }
    fn name(&self, name: &str) -> String {
        self.profile
            .names
            .get(name)
            .cloned()
            .unwrap_or_else(|| name.to_owned())
    }
    fn spelling(&self, name: &str) -> String {
        self.profile
            .names
            .get(name)
            .cloned()
            .unwrap_or_else(|| self.vocab.spelling(self.lang, name))
    }
    fn field_name(&self, owner: &str, name: &str, ty: Option<&Ty>) -> String {
        let mut spelling = self
            .profile
            .names
            .get(&format!("{owner}.{name}"))
            .cloned()
            .unwrap_or_else(|| self.spelling(name));
        if let Some(suffix) = ty.and_then(|t| self.profile.field_suffixes.get(&t.name)) {
            spelling.push_str(suffix);
        }
        spelling
    }
    fn rule(&self, key: &str, kind: Kind, loc: &str) -> Definition {
        Definition::required(
            format!("idl.{key}"),
            kind,
            self.lang,
            format!("Expected {key} ({loc})"),
        )
    }
    fn run(&mut self) -> Result<()> {
        let mut expanded = Map::new();
        for d in self.model.declarations.values() {
            if matches!(d.decl, Decl::Type(_)) {
                let (tags, items) = self.model.members(d)?;
                for annotation in tags {
                    ensure!(
                        annotation.arg.is_none(),
                        "{}: type annotations do not take arguments",
                        d.location
                    );
                    let tag = annotation.name;
                    if tag == "options" {
                        ensure!(
                            d.params.is_empty(),
                            "{}: options cannot be generic",
                            d.location
                        );
                        self.register_options(&d.name, &items)
                            .with_context(|| d.location.clone())?;
                        continue;
                    }
                    let repr = self
                        .convention(&tag)
                        .with_context(|| d.location.clone())?
                        .representation
                        .clone()
                        .with_context(|| {
                            format!("{}: @{tag} is not a type representation", d.location)
                        })?;
                    if let Some(prev) = self.representations.insert(d.name.clone(), repr.clone()) {
                        ensure!(
                            prev == repr,
                            "{}: conflicting representations for {}",
                            d.location,
                            d.name
                        );
                    }
                }
                expanded.insert(d.name.clone(), items);
            } else if !matches!(d.decl, Decl::Template(_)) {
                ensure!(
                    d.annotations.is_empty(),
                    "{}: unexpected annotation",
                    d.location
                );
            }
        }
        self.error_groups()?;
        self.infer_keyword_records(&expanded)?;
        for key in self.profile.options.keys() {
            ensure!(
                self.options.contains_key(key),
                "unknown @options type {key}"
            );
        }
        let mut owners = BTreeSet::new();
        for d in self.model.declarations.values() {
            let kind = match &d.decl {
                Decl::Type(_) => Kind::Type,
                Decl::Enum(_) => Kind::Enum,
                Decl::Constant(ty) => {
                    let mut rule = self.rule(&d.name, Kind::Constant, &d.location);
                    let name = self
                        .profile
                        .names
                        .get(&format!("const.{}", d.name))
                        .cloned()
                        .unwrap_or_else(|| self.spelling(&d.name));
                    rule.select = Some(exact(&name));
                    rule.field_type = Some(self.assertion(self.ty(ty, &[], false)?)?);
                    self.rules.push(rule);
                    continue;
                }
                _ => continue,
            };
            if self.expanded_options.contains_key(&d.name)
                && self.keyword_records.get(&d.name) != Some(&true)
            {
                continue;
            }
            let is_options =
                self.options.contains_key(&d.name) && !self.keyword_records.contains_key(&d.name);
            if is_options {
                self.option_fields(&d.name, &expanded[&d.name])
                    .with_context(|| d.location.clone())?;
                if self.lang != Language::Typescript {
                    continue;
                }
            }
            let name = self.name(&d.name);
            ensure!(
                owners.insert(name.clone()),
                "{}: duplicate mapped type {name}",
                d.location
            );
            let mut rule = self.rule(&d.name, kind, &d.location);
            rule.select = Some(exact(&name));
            if let Decl::Enum(values) = &d.decl {
                rule.required_values = values.clone();
            }
            if !d.params.is_empty() {
                rule.generic_parameters = Some(Generics::Count(d.params.len()));
            }
            self.rules.push(rule);
            if !is_options && let Some(items) = expanded.get(&d.name) {
                let mut seen = BTreeSet::new();
                for item in items {
                    self.add_member(Some(&d.name), item, &d.params, &mut seen)?;
                }
            }
        }
        let mut seen = BTreeSet::new();
        for item in &self.model.functions {
            self.add_member(None, item, &[], &mut seen)?;
        }
        self.constraints()
    }
    fn add_member(
        &mut self,
        owner: Option<&str>,
        item: &Item,
        generics: &[String],
        seen: &mut BTreeSet<String>,
    ) -> Result<()> {
        for mut rule in self
            .member(owner, item, generics)
            .with_context(|| item.location.clone())?
        {
            let target = rule
                .select
                .as_ref()
                .expect("IDL declarations have exact selectors");
            ensure!(
                seen.insert(target.clone()),
                "{}: duplicate mapped member {target}",
                item.location
            );
            self.check_awaitable(&mut rule, &item.location)
                .with_context(|| item.location.clone())?;
            self.rules.push(rule);
        }
        Ok(())
    }
    fn ty(&self, ty: &Ty, generics: &[String], nested: bool) -> Result<String> {
        let name = self.base_type(ty, generics)?;
        if nested && ty.optional {
            return Ok(wrap(
                self.profile
                    .optional
                    .as_deref()
                    .context("nested optional requires profile.optional")?,
                &name,
            ));
        }
        Ok(name)
    }
    fn base_type(&self, ty: &Ty, generics: &[String]) -> Result<String> {
        if generics.contains(&ty.name) {
            ensure!(
                ty.args.is_empty(),
                "generic parameter {} cannot take arguments",
                ty.name
            );
            return Ok(ty.name.clone());
        }
        let d = self.model.type_declaration(&ty.name)?;
        ensure!(
            !matches!(
                d.decl,
                Decl::Template(_) | Decl::Errors(_) | Decl::Constant(_)
            ),
            "{} is not a type",
            ty.name
        );
        ensure!(
            d.params.len() == ty.args.len(),
            "{} expects {} type arguments",
            ty.name,
            d.params.len()
        );
        if self.model.extension_types.contains(&ty.name)
            && let Decl::Binding(_, mappings) = &d.decl
        {
            return Ok(mappings[&self.lang].clone());
        }
        if !self.model.declarations.contains_key(&ty.name) {
            ensure!(
                self.profile.types.contains_key(&ty.name)
                    || self.profile.native_types.contains(&ty.name)
                    || self.vocab.types.contains(&ty.name.to_snake_case()),
                "no {:?} mapping for standard type {}",
                self.lang,
                ty.name
            );
        }
        let base = if matches!(d.decl, Decl::External | Decl::Binding(..))
            && !self.profile.native_types.contains(&ty.name)
        {
            self.profile
                .types
                .get(&ty.name)
                .cloned()
                .unwrap_or_else(|| {
                    let key = ty.name.to_snake_case();
                    if ty.args.is_empty() && !self.vocab.types.contains(&key) {
                        ty.name.clone()
                    } else {
                        format!("${key}")
                    }
                })
        } else {
            self.name(&ty.name)
        };
        let mut name = if ty.args.is_empty() {
            base
        } else {
            let args = ty
                .args
                .iter()
                .map(|a| self.ty(a, generics, true))
                .collect::<Result<Vec<_>>>()?;
            if matches!(self.lang, Language::Go | Language::Python) && !base.starts_with('$') {
                format!("{base}[{}]", args.join(", "))
            } else {
                format!("{base}<{}>", args.join(", "))
            }
        };
        if let Some(repr) = self.representations.get(&ty.name) {
            name = wrap(repr, &name);
        }
        Ok(name)
    }
    fn member(
        &mut self,
        owner: Option<&str>,
        item: &Item,
        generics: &[String],
    ) -> Result<Vec<Definition>> {
        let key = owner.map_or_else(
            || format!("fn.{}", item.name),
            |o| format!("{o}.{}", item.name),
        );
        let name;
        let mut rule = self.rule(
            &key,
            if owner.is_some() {
                Kind::Method
            } else {
                Kind::Function
            },
            &item.location,
        );
        rule.required_owner = owner.map(|o| self.name(o));
        rule.owner = rule.required_owner.as_deref().map(exact);
        match &item.member {
            Member::Spread(_) => unreachable!(),
            Member::Embed(ty) => {
                ensure!(self.lang == Language::Go, "embed requires a Go profile");
                rule.kind = Kind::Embedding;
                name = self
                    .vocab
                    .types
                    .render_binding(&self.ty(ty, generics, false)?, self.lang)?;
            }
            Member::Field(ty) => {
                if let [tag] = item.annotations.as_slice()
                    && tag.name == "constant"
                {
                    let owner = owner.context("constants require an owner")?;
                    let ty = ty.as_ref().context("constant requires a type")?;
                    ensure!(
                        !ty.optional && tag.arg.is_none(),
                        "expected @constant name: Type"
                    );
                    rule.field_type = Some(self.assertion(self.ty(ty, generics, false)?)?);
                    let spelling = self.field_name(owner, &item.name, Some(ty));
                    let target = match self.lang {
                        Language::Go => {
                            rule.kind = Kind::Constant;
                            rule.owner = None;
                            format!("{}{spelling}", self.name(owner))
                        }
                        Language::Typescript => {
                            rule.kind = Kind::Field;
                            rule.is_static = Some(true);
                            rule.readonly = Some(true);
                            rule.optional = Some(false);
                            spelling
                        }
                        Language::Python => {
                            rule.kind = Kind::Field;
                            spelling.to_uppercase()
                        }
                        Language::Rust => anyhow::bail!("unsupported @constant in Rust"),
                    };
                    rule.select = Some(exact(&target));
                    return Ok(vec![rule]);
                }
                let required = match item.annotations.as_slice() {
                    [] => false,
                    [tag] if tag.name == "required" && tag.arg.is_none() => true,
                    _ => anyhow::bail!("expected a field or @required field"),
                };
                if required {
                    ensure!(
                        !ty.as_ref().is_some_and(|t| t.optional),
                        "a required field cannot be optional"
                    );
                    rule.optional = Some(false);
                }
                let owner = owner.context("fields require a type")?;
                name = self.field_name(owner, &item.name, ty.as_ref());
                let accessor = self.profile.accessors.contains(owner);
                let mut value = None;
                if let Some(t) = ty {
                    let mut text = self.ty(t, generics, false)?;
                    if t.optional
                        && let Some(fmt) = &self.profile.optional
                    {
                        text = wrap(fmt, &text);
                    }
                    if self.profile.optional_fields
                        || self.profile.required_fields.contains(owner)
                        || (self.lang == Language::Typescript
                            && (t.optional || self.model.extension_types.contains(owner)))
                    {
                        rule.optional = Some(t.optional);
                    }
                    value = Some(
                        if self.profile.open_enums
                            && matches!(
                                self.model.declarations.get(&t.name).map(|d| &d.decl),
                                Some(Decl::Enum(_))
                            )
                        {
                            format!(
                                r"^{}(?:\s*\|\s*\(string\s*&\s*\{{\s*\}}\))?$",
                                regex::escape(&text)
                            )
                        } else {
                            self.assertion(text)?
                        },
                    );
                }
                rule.is_static = Some(false);
                if accessor {
                    rule.signature = Some(Signature::List(vec![]));
                    rule.is_async = Some(false);
                    rule.returns = value;
                } else {
                    rule.kind = Kind::Field;
                    rule.field_type = value;
                }
            }
            Member::Call { .. } => return self.call(owner, item, generics, rule),
        }
        rule.select = Some(exact(&name));
        Ok(vec![rule])
    }
}
