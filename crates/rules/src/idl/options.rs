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

impl Compiler<'_> {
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
        if strategy == Strategy::Positional {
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
                    "{name}: positional fields only support name and type overrides"
                );
                let actual = field
                    .and_then(|f| f.name.clone())
                    .unwrap_or_else(|| item.name.clone());
                let annotation =
                    field
                        .and_then(|f| f.ty.clone())
                        .unwrap_or(self.ty(ty, &[], false)?);
                args.push(Argument::argument(
                    Some(actual),
                    annotation,
                    false,
                    variadic,
                ));
            }
            ensure!(
                config
                    .variadic
                    .as_ref()
                    .is_none_or(|k| items.iter().any(|i| i.name == *k)),
                "{name}: unknown variadic field"
            );
            self.positional.insert(name.to_owned(), args);
        } else {
            ensure!(
                config.variadic.is_none(),
                "variadic requires positional options"
            );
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
                Strategy::Positional => unreachable!(),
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

    /// Split off the final logical options argument before adding cancellation.
    pub(super) fn options_argument<'p>(
        &mut self,
        params: &'p [Param],
        contextual: bool,
    ) -> Result<(&'p [Param], Vec<Argument>)> {
        let Some((last, leading)) = params.split_last() else {
            return Ok((params, vec![]));
        };
        ensure!(
            !leading
                .iter()
                .any(|p| self.options.contains_key(&p.ty.name)),
            "options must be the final argument"
        );
        let Ty {
            name,
            optional,
            args,
        } = &last.ty;
        if !self.options.contains_key(name) {
            return Ok((params, vec![]));
        }
        ensure!(
            args.is_empty() && !last.variadic,
            "expected a plain options argument"
        );
        let config = &self.options[name];
        let strategy = config.strategy(self.profile.options_strategy);
        ensure!(
            *optional || strategy == Strategy::Object,
            "required options cannot be erased or variadic"
        );
        let arg = match strategy {
            Strategy::Object => {
                let owner = self.name(name);
                if contextual {
                    self.option_owners.insert(owner.clone());
                }
                Some(Argument::argument(
                    (last.name != "_").then(|| self.vocab.spelling(self.lang, &last.name)),
                    owner,
                    *optional,
                    false,
                ))
            }
            Strategy::Positional => return Ok((leading, self.positional[name].clone())),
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
        Ok((leading, arg.into_iter().collect()))
    }
}
