//! Logical configuration records are object types unless a profile supplies a
//! functional or builder binding. Never require a synthetic record in those SDKs.
use super::{
    Compiler, Map,
    parser::{Item, Member, Param, Ty},
};
use crate::{
    capability::{Adapters, FieldBinding, Group},
    signature::{Item as Argument, Signature},
};
use anyhow::{Context, Result, ensure};
use mlang_core::Language;
use serde::Deserialize;

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Strategy {
    #[default]
    Object,
    Functional,
    Builder,
    Positional,
    Keywords,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Options {
    strategy: Option<Strategy>,
    prefix: Option<String>,
    returns: Option<String>,
    argument: Option<String>,
    pub(super) owners: Vec<String>,
    types: Map<String>,
    fields: Map<Field>,
    variadic: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Field {
    name: Option<String>,
    owner: Option<String>,
    returns: Option<String>,
    #[serde(rename = "type")]
    ty: Option<String>,
    signature: Option<Signature>,
    // An extension provides an explicit signature instead of an inferred one.
    declaration: Option<String>,
}

#[derive(Default)]
pub(crate) struct Bindings {
    pub groups: Vec<Group>,
    pub adapters: Adapters,
}

impl Options {
    pub(super) fn strategy(&self, default: Strategy) -> Strategy {
        self.strategy.unwrap_or(default)
    }

    fn resolve(&mut self, name: &str, default: Strategy) {
        if self.strategy(default) == Strategy::Functional
            && default == Strategy::Functional
            && let Some(stem) = name.strip_suffix("Options")
        {
            self.prefix.get_or_insert_with(|| format!("With{stem}"));
            self.returns.get_or_insert_with(|| format!("{stem}Option"));
        }
    }
}

impl Param {
    pub(super) fn is_options_record(&self) -> bool {
        matches!(self.name.as_str(), "options" | "opts") && self.ty.name.ends_with("Options")
    }
}

impl Compiler<'_> {
    // A record used as `options: FooOptions` is a keyword group in Python.
    // A use elsewhere (a return, field, or ordinary parameter) still requires the record.
    pub(super) fn infer_keyword_records(&mut self, expanded: &Map<Vec<Item>>) -> Result<()> {
        if self.lang != Language::Python || self.profile.options_strategy != Strategy::Keywords {
            return Ok(());
        }
        use std::collections::BTreeSet;
        fn record_use<'a>(ty: &'a Ty, used: &mut BTreeSet<&'a str>) {
            used.insert(&ty.name);
            for arg in &ty.args {
                record_use(arg, used)
            }
        }
        let mut candidates = BTreeSet::new();
        let mut used = BTreeSet::new();
        for item in expanded.values().flatten().chain(&self.model.functions) {
            match &item.member {
                Member::Call { params, output, .. } => {
                    for p in params.iter().flatten() {
                        if p.is_options_record() && !p.variadic && p.ty.args.is_empty() {
                            candidates.insert(p.ty.name.as_str());
                        } else {
                            record_use(&p.ty, &mut used)
                        }
                    }
                    if let Some(ty) = output {
                        record_use(ty, &mut used)
                    }
                }
                Member::Field(Some(ty)) => record_use(ty, &mut used),
                _ => {}
            }
        }
        for name in candidates {
            let Some(items) = expanded.get(name) else {
                continue;
            };
            if self.options.contains_key(name)
                || !self.model.declarations[name].params.is_empty()
                || items.is_empty()
                || !items
                    .iter()
                    .all(|i| matches!(i.member, Member::Field(Some(_))))
            {
                continue;
            }
            self.register_options(name, items)
                .with_context(|| self.model.declarations[name].location.clone())?;
            self.keyword_records
                .insert(name.to_owned(), used.contains(name));
        }
        Ok(())
    }

    pub(super) fn is_options_argument(&self, p: &Param) -> bool {
        self.options.contains_key(&p.ty.name)
            && (!self.keyword_records.contains_key(&p.ty.name) || p.is_options_record())
    }

    pub(super) fn register_options(&mut self, name: &str, items: &[Item]) -> Result<()> {
        let default = self.profile.options_strategy;
        let mut config = self.profile.options.get(name).cloned().unwrap_or_default();
        config.resolve(name, default);
        let strategy = config.strategy(default);
        ensure!(
            matches!(
                (strategy, self.lang),
                (Strategy::Object, Language::Typescript)
                    | (Strategy::Functional, Language::Go)
                    | (Strategy::Builder, Language::Rust)
                    | (Strategy::Positional, Language::Go | Language::Rust)
                    | (Strategy::Keywords, Language::Python)
            ),
            "unsupported options strategy for {name} in {:?}",
            self.lang
        );
        ensure!(!items.is_empty(), "empty options type {name}");
        ensure!(
            config
                .fields
                .keys()
                .all(|k| items.iter().any(|i| &i.name == k)),
            "unknown field override for {name}"
        );
        ensure!(
            (strategy == Strategy::Builder) == !config.owners.is_empty(),
            "only builder options require owners: {name}"
        );
        ensure!(
            strategy == Strategy::Functional
                || (config.prefix.is_none()
                    && config.argument.is_none()
                    && config.returns.is_none()),
            "functional settings on {name}"
        );
        ensure!(
            strategy == Strategy::Positional || config.variadic.is_none(),
            "variadic requires positional options"
        );
        if matches!(strategy, Strategy::Positional | Strategy::Keywords) {
            let mut args = vec![];
            for (i, item) in items.iter().enumerate() {
                let Member::Field(Some(ty)) = &item.member else {
                    anyhow::bail!("{name}: expected a typed option field")
                };
                let variadic = config.variadic.as_ref() == Some(&item.name);
                ensure!(
                    !variadic || i + 1 == items.len(),
                    "{name}: variadic field must be last"
                );
                let field = config.fields.get(&item.name);
                ensure!(
                    field.is_none_or(|f| f.signature.is_none()
                        && f.returns.is_none()
                        && f.declaration.is_none()
                        && f.owner.is_none()),
                    "{name}: expanded fields only support name and type overrides"
                );
                let keyword = strategy == Strategy::Keywords;
                let actual = field.and_then(|f| f.name.clone()).unwrap_or_else(|| {
                    if keyword {
                        self.field_name(name, &item.name, Some(ty))
                    } else {
                        item.name.clone()
                    }
                });
                let annotation = field
                    .and_then(|f| f.ty.as_ref())
                    .or_else(|| config.types.get(&ty.name))
                    .cloned()
                    .unwrap_or(self.ty(ty, &[], false)?);
                args.push(if keyword {
                    ensure!(
                        item.annotations.is_empty(),
                        "{}: unexpected option annotation",
                        item.location
                    );
                    Argument::keyword(actual, self.binding(annotation)?, ty.optional)
                } else {
                    Argument::argument(Some(actual), annotation, false, variadic)
                });
            }
            ensure!(
                config
                    .variadic
                    .as_ref()
                    .is_none_or(|k| items.iter().any(|i| i.name == *k)),
                "{name}: unknown variadic field"
            );
            self.expanded_options.insert(name.to_owned(), args);
        }
        self.options.insert(name.to_owned(), config);
        Ok(())
    }

    pub(super) fn option_fields(&mut self, name: &str, items: &[Item]) -> Result<()> {
        let config = &self.options[name];
        let strategy = config.strategy(self.profile.options_strategy);
        let mut mapped = std::collections::BTreeSet::new();
        for item in items {
            let Member::Field(Some(ty)) = &item.member else {
                anyhow::bail!("{}: options require typed fields", item.location)
            };
            ensure!(
                item.annotations.is_empty(),
                "{}: unexpected option annotation",
                item.location
            );
            let field = Field::default();
            let field = config.fields.get(&item.name).unwrap_or(&field);
            let logical = format!("{name}.{}", item.name);
            let method = field.name.clone().unwrap_or_else(|| match strategy {
                Strategy::Object => self.field_name(name, &item.name, Some(ty)),
                _ => format!(
                    "{}{}",
                    config.prefix.as_deref().unwrap_or_default(),
                    self.spelling(&item.name)
                ),
            });
            let (owners, returns) = match strategy {
                Strategy::Functional => (
                    vec![],
                    Some(
                        field
                            .returns
                            .as_ref()
                            .or(config.returns.as_ref())
                            .with_context(|| format!("{logical}: missing option return type"))?
                            .clone(),
                    ),
                ),
                Strategy::Positional | Strategy::Keywords => unreachable!(),
                Strategy::Builder => (config.owners.clone(), Some("Self".into())),
                Strategy::Object => (
                    vec![field.owner.clone().unwrap_or_else(|| self.name(name))],
                    None,
                ),
            };
            ensure!(
                field.owner.is_none() || strategy == Strategy::Object,
                "{logical}: owner requires object strategy"
            );
            ensure!(
                field.returns.is_none() || strategy == Strategy::Functional,
                "{logical}: returns requires functional strategy"
            );
            ensure!(
                field.signature.is_none() || field.ty.is_none(),
                "{logical}: choose signature or type"
            );
            ensure!(
                ty.optional || strategy == Strategy::Object,
                "{logical}: required inputs must be ordinary arguments in this profile"
            );
            // Resolve the shared type even for custom signatures so misspelled
            // logical types cannot be hidden by an override.
            let base = self
                .ty(ty, &[], false)
                .with_context(|| item.location.clone())?;
            if let Some(function) = &field.declaration {
                ensure!(
                    strategy == Strategy::Functional
                        && field.signature.is_none()
                        && field.ty.is_none()
                        && field.name.is_none()
                        && field.returns.is_none(),
                    "{logical}: invalid declaration binding"
                );
                ensure!(
                    self.model.functions.iter().any(|f| f.name == *function
                        && matches!(
                            f.member,
                            Member::Call {
                                params: Some(_),
                                output: Some(ref ty),
                                is_async: false,
                            } if !ty.optional && ty.args.is_empty() && !matches!(ty.name.as_str(), "_" | "Void")
                        )),
                    "{logical}: missing explicit function {function}"
                );
                ensure!(
                    mapped.insert((owners, self.spelling(function))),
                    "{logical}: duplicate function binding"
                );
                continue;
            }
            ensure!(
                mapped.insert((owners.clone(), method.clone())),
                "{logical}: duplicate field binding"
            );
            let ty_name = field
                .ty
                .as_ref()
                .or_else(|| config.types.get(&ty.name))
                .cloned()
                .unwrap_or(base);
            let binding = FieldBinding {
                required_owner: strategy == Strategy::Object
                    && owners.first() == Some(&self.name(name)),
                language: self.lang,
                logical_field: format!("{logical} at {}", item.location),
                owners,
                name: method,
                returns,
                signature: field.signature.clone(),
            };
            let id = format!("idl.options.{logical}.{:?}", self.lang).to_lowercase();
            self.bindings.groups.push(Group::field(
                id,
                item.name.clone(),
                ty_name,
                ty.optional,
                binding,
                &mut self.bindings.adapters,
            )?);
        }
        Ok(())
    }

    pub(super) fn options_argument(
        &mut self,
        param: &Param,
        contextual: bool,
    ) -> Result<Vec<Argument>> {
        let Ty {
            name,
            optional,
            args,
        } = &param.ty;
        ensure!(
            args.is_empty() && !param.variadic,
            "expected a plain options argument"
        );
        let config = &self.options[name];
        let strategy = config.strategy(self.profile.options_strategy);
        ensure!(
            *optional || matches!(strategy, Strategy::Object | Strategy::Keywords),
            "required options cannot be erased or variadic"
        );
        let arg = match strategy {
            Strategy::Object => {
                let owner = self.name(name);
                if contextual {
                    self.option_owners.insert(owner.clone());
                }
                Some(Argument::argument(
                    (param.name != "_").then(|| self.vocab.spelling(self.lang, &param.name)),
                    owner,
                    *optional,
                    false,
                ))
            }
            Strategy::Positional | Strategy::Keywords => {
                return Ok(self.expanded_options[name].clone());
            }
            Strategy::Functional => Some(Argument::argument(
                None,
                config
                    .argument
                    .as_ref()
                    .or(config.returns.as_ref())
                    .context("missing variadic option type")?
                    .clone(),
                false,
                true,
            )),
            Strategy::Builder => None,
        };
        Ok(arg.into_iter().collect())
    }
}
