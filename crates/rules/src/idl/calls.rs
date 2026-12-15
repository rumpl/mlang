use super::parser::{Item, Param};
use super::{Compiler, Derived, exact, wrap};
use crate::{
    Definition,
    signature::{Item as Argument, Signature},
};
use anyhow::{Result, ensure};

#[derive(Default)]
struct CallStyle {
    options: Option<String>,
    options_parameter: Option<String>,
    argument_types: super::Map<String>,
    rest_array: Option<String>,
    cancellable: bool,
    returns: Option<String>,
    derive: Option<Derived>,
    property: bool,
    is_static: bool,
    no_fallback: bool,
}

impl<'a> Compiler<'a> {
    fn style(&self, item: &Item) -> Result<CallStyle> {
        let mut style = CallStyle::default();
        for annotation in &item.annotations {
            let tag = &annotation.name;
            let mut used = false;
            let mut bind = |pattern: &str| -> Result<String> {
                if pattern.contains("{arg}") {
                    used = true;
                    let Some(arg) = annotation.arg.as_deref() else {
                        anyhow::bail!("@{tag} requires an argument")
                    };
                    Ok(pattern.replace("{arg}", arg))
                } else {
                    Ok(pattern.to_owned())
                }
            };
            let conv = self.convention(tag)?;
            ensure!(conv.representation.is_none(), "@{tag} applies to types");
            style.property |= conv.property;
            style.is_static |= conv.is_static;
            style.no_fallback |= conv.no_fallback;
            style.cancellable |= conv.cancellable;
            if let Some(pattern) = &conv.rest_array {
                ensure!(
                    pattern.contains("{T}") && style.rest_array.replace(pattern.clone()).is_none(),
                    "expected one rest_array template with {{T}}"
                );
            }
            if let Some(name) = &conv.options_parameter {
                ensure!(
                    style.options_parameter.replace(name.clone()).is_none(),
                    "multiple options parameters"
                );
            }
            for (key, pattern) in &conv.argument_types {
                ensure!(
                    style
                        .argument_types
                        .insert(key.clone(), bind(pattern)?)
                        .is_none(),
                    "duplicate mapping for {key}"
                );
            }
            if let Some(variant) = &conv.derive {
                ensure!(
                    style
                        .derive
                        .replace(Derived {
                            name: bind(&variant.name)?,
                            returns: bind(&variant.returns)?,
                            options: variant.options.as_deref().map(&mut bind).transpose()?
                        })
                        .is_none(),
                    "multiple derived methods"
                );
            }
            if let Some(group) = &conv.options {
                ensure!(
                    style.options.replace(bind(group)?).is_none(),
                    "multiple option groups"
                );
            }
            if let Some(pattern) = &conv.returns {
                ensure!(
                    style.returns.replace(bind(pattern)?).is_none(),
                    "multiple return conventions"
                );
            }
            ensure!(
                used || annotation.arg.is_none(),
                "unexpected argument for @{tag}"
            );
        }
        Ok(style)
    }

    // Argv describes a command argument vector, not a general-purpose variadic.
    fn argv(&self, name: Option<String>) -> Result<Argument> {
        use mlang_core::Language;
        let text = super::Ty {
            name: "Text".into(),
            args: vec![],
            optional: false,
        };
        let (ty, optional, variadic) = match self.lang {
            Language::Go | Language::Python => (self.ty(&text, &[], false)?, false, true),
            Language::Typescript => {
                let list = super::Ty {
                    name: "List".into(),
                    args: vec![text],
                    optional: false,
                };
                (self.ty(&list, &[], false)?, true, false)
            }
            Language::Rust => ("&[&str]".into(), false, false),
        };
        Ok(Argument::argument(
            name,
            self.binding(ty)?,
            optional,
            variadic,
        ))
    }

    fn arguments(
        &mut self,
        params: &[Param],
        generics: &[String],
        style: &CallStyle,
    ) -> Result<Vec<Argument>> {
        ensure!(
            style.rest_array.is_none() || params.last().is_some_and(|p| p.variadic),
            "rest_array requires a final variadic argument"
        );
        for key in style.argument_types.keys() {
            ensure!(
                params.iter().any(|p| &p.name == key),
                "no argument named {key}"
            );
        }
        let mut args = Vec::new();
        for (index, p) in params.iter().enumerate() {
            // Go parameter names are local, not exported PascalCase members.
            let name = (p.name != "_").then(|| {
                self.profile
                    .argument_names
                    .get(&p.name)
                    .cloned()
                    .unwrap_or_else(|| match self.lang {
                        mlang_core::Language::Go => p.name.clone(),
                        _ => self.vocab.spelling(self.lang, &p.name),
                    })
            });
            if p.ty.name == "Argv" {
                ensure!(
                    index + 1 == params.len()
                        && !p.variadic
                        && !p.ty.optional
                        && p.ty.args.is_empty(),
                    "Argv must be a plain final parameter"
                );
                args.push(self.argv(name)?);
                continue;
            }
            if self.is_options_argument(p) {
                args.extend(self.options_argument(p, name, style.cancellable)?);
                continue;
            }
            let mut ty = self.ty(&p.ty, generics, false)?;
            if let Some(pattern) = self.profile.parameter_types.get(&p.ty.name) {
                ty = wrap(pattern, &ty);
            }
            if let Some(next) = params.get(index + 1)
                && self.profile.borrow_before.get(&p.name) == Some(&next.ty.name)
            {
                ty = format!("&{ty}");
            }
            if let Some(pattern) = style.argument_types.get(&p.name) {
                ty = wrap(pattern, &ty);
            }
            let array = style
                .rest_array
                .as_ref()
                .or(self.profile.rest_array.as_ref())
                .filter(|_| p.variadic);
            let as_array = array.is_some();
            if let Some(pattern) = array {
                ty = wrap(pattern, &ty);
            }
            args.push(Argument::argument(
                name,
                self.binding(ty)?,
                (as_array || p.ty.optional)
                    && matches!(
                        self.lang,
                        mlang_core::Language::Typescript | mlang_core::Language::Python
                    ),
                p.variadic && !as_array,
            ));
        }
        Ok(args)
    }

    fn signature(
        &self,
        contextual: bool,
        params: &[Argument],
        options: Option<&String>,
        no_fallback: bool,
    ) -> Signature {
        let mut args = vec![];
        if contextual {
            args.extend(self.profile.before.clone());
        }
        args.extend_from_slice(params);
        if let Some(g) = options {
            args.push(Argument::Group(g.clone()));
        } else if contextual && !no_fallback {
            args.extend(self.profile.fallback.clone());
        }
        if contextual {
            args.extend(self.profile.after.clone());
        }
        Signature::List(args)
    }

    fn collect_options(&mut self, group: Option<&String>, no_fallback: bool) -> Result<()> {
        if self.profile.option_fields.is_empty() {
            return Ok(());
        }
        let options = match group {
            Some(g) => Signature::Group(g.clone()),
            None if no_fallback => return Ok(()),
            None => Signature::List(self.profile.fallback.clone()),
        };
        let resolved = options.resolve(self.vocab, self.lang, true)?;
        if let Some(owner) = resolved.first_type() {
            ensure!(
                !owner.is_empty()
                    && owner
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_' || c == '$'),
                "option fields require a named options object, found {owner}"
            );
            self.option_owners.insert(owner.to_owned());
        }
        Ok(())
    }

    fn wrap_result(
        value: Option<String>,
        wrapper: Option<&str>,
        void: Option<&str>,
    ) -> Option<String> {
        match (value, wrapper) {
            (Some(inner), Some(pattern)) => Some(wrap(pattern, &inner)),
            (value @ Some(_), None) => value,
            (None, _) => void.map(str::to_owned),
        }
    }

    pub(super) fn call(
        &mut self,
        owner: Option<&str>,
        item: &Item,
        generics: &[String],
        mut rule: Definition,
    ) -> Result<Vec<Definition>> {
        let super::parser::Member::Call {
            is_async,
            params,
            output,
        } = &item.member
        else {
            unreachable!()
        };
        let mut style = self.style(item)?;
        let contextual = style.cancellable;
        let is_async = *is_async;
        let (fallible, output) = match output.as_ref() {
            Some(ty) if ty.name == "Result" => {
                ensure!(ty.args.len() == 1 && !ty.optional, "expected Result<T>");
                (true, Some(&ty.args[0]))
            }
            other => (false, other),
        };
        let output = match output {
            Some(ty) if ty.name == "Void" => {
                ensure!(ty.args.is_empty() && !ty.optional, "expected Void");
                None
            }
            other => other,
        };
        // A named options object can precede a cursor. It already carries
        // cancellation; do not append a second fallback object.
        if contextual
            && style.options.is_none()
            && style.options_parameter.is_none()
            && !style.no_fallback
            && let Some(param) = params
                .iter()
                .flatten()
                .find(|p| p.is_options_record() && !self.is_options_argument(p))
        {
            style.options_parameter = Some(param.name.clone());
        }
        if let Some(key) = &style.options_parameter {
            ensure!(
                style.options.is_none(),
                "cannot combine options_parameter and options"
            );
            let Some(p) = params.iter().flatten().find(|p| &p.name == key) else {
                anyhow::bail!("no options parameter named {key}")
            };
            ensure!(
                p.ty.args.is_empty() && !p.variadic,
                "expected a named options object"
            );
            if contextual {
                self.option_owners.insert(self.name(&p.ty.name));
            }
            style.no_fallback = true;
        }
        if is_async
            && let Some(last) = params.as_deref().and_then(|params| params.last())
            && let Some(config) = self.options.get(&last.ty.name)
            && config.strategy(self.profile.options_strategy) == super::options::Strategy::Builder
            && style.returns.is_none()
        {
            style.returns = self.infer_builder(owner, &item.name, config)?;
        }
        let params = params.as_deref();
        if let Some(list) = params
            && let Some(index) = list.iter().position(|p| self.is_options_argument(p))
        {
            ensure!(
                style.options.is_none()
                    && !style.derive.as_ref().is_some_and(|v| v.options.is_some()),
                "cannot combine a declared options object with an options group"
            );
            let trailing = &list[index + 1..];
            ensure!(
                trailing.is_empty()
                    || (self.keyword_records.contains_key(&list[index].ty.name)
                        && !trailing.iter().any(|p| self.is_options_argument(p))),
                "options must be the final argument"
            );
            style.no_fallback = true;
        }
        if contextual {
            self.collect_options(style.options.as_ref(), style.no_fallback)?;
            if let Some(variant) = &style.derive
                && variant.options.is_some()
            {
                self.collect_options(variant.options.as_ref(), style.no_fallback)?;
            }
        }
        let arguments = params
            .map(|list| self.arguments(list, generics, &style))
            .transpose()?;
        let suffix = if is_async {
            self.profile.suffix.as_str()
        } else {
            ""
        };
        let mapped = format!("{}{suffix}", self.spelling(&item.name));
        // The parser treats leading underscores as private, including Python constructors.
        if self.lang == mlang_core::Language::Python && owner.is_some() && mapped == "__init__" {
            rule.public = None;
        }
        rule.select = Some(exact(&mapped));
        if style.is_static {
            ensure!(
                rule.owner.is_some() && !style.property,
                "static requires a method"
            );
            rule.is_static = Some(true);
        }
        if params.is_some() {
            if !is_async {
                rule.is_async = Some(false);
            } else if self.profile.async_keyword {
                rule.is_async = Some(true);
            }
        }
        // First lower the fallible result, then wrap the invocation. Neither
        // step changes cancellation or adds parameters to the signature.
        let mut value = output
            .filter(|ty| ty.name != "_")
            .map(|ty| self.ty(ty, generics, true))
            .transpose()?;
        if fallible {
            value = Self::wrap_result(
                value,
                self.profile.result.as_deref(),
                self.profile.void.as_deref(),
            );
        }
        if is_async {
            value = Self::wrap_result(
                value,
                self.profile.async_result.as_deref(),
                self.profile.async_void.as_deref(),
            );
        }
        let result = |pattern: Option<&str>| -> Result<Option<String>> {
            let text = if let Some(pattern) = pattern {
                ensure!(
                    value.is_some() || !pattern.contains("{T}"),
                    "return convention requires a result"
                );
                Some(wrap(pattern, value.as_deref().unwrap_or_default()))
            } else {
                value.clone()
            };
            text.filter(|s| s != "_")
                .map(|s| self.assertion(s))
                .transpose()
        };
        if !output.as_ref().is_some_and(|ty| ty.name == "_") {
            rule.returns = result(style.returns.as_deref())?;
        }
        rule.sync_void =
            params.is_some() && value.is_none() && output.is_none() && style.returns.is_none();
        if style.property {
            ensure!(
                rule.owner.is_some()
                    && !is_async
                    && !fallible
                    && !contextual
                    && params.is_some_and(<[_]>::is_empty)
                    && output.is_some()
                    && style.options.is_none()
                    && style.derive.is_none(),
                "a property requires a synchronous zero-argument instance method with a result"
            );
            rule.kind = mlang_core::Kind::Field;
            rule.is_async = None;
            rule.is_static = Some(false);
            rule.readonly = Some(true);
            rule.field_type = rule.returns.take();
            rule.allow_inferred_getter = true;
            return Ok(vec![rule]);
        }
        let Some(args) = arguments else {
            ensure!(
                !is_async
                    && !fallible
                    && !contextual
                    && style.options.is_none()
                    && style.derive.is_none(),
                "wildcard arguments cannot carry calling conventions"
            );
            return Ok(vec![rule]);
        };
        rule.variadic_before_options
            .clone_from(&self.profile.variadic_before_options);
        rule.signature =
            Some(self.signature(contextual, &args, style.options.as_ref(), style.no_fallback));
        let Some(variant) = style.derive else {
            return Ok(vec![rule]);
        };
        let logical = variant.name.replace("{name}", &item.name);
        let mapped = format!("{}{suffix}", self.spelling(&logical));
        let mut second = rule.clone();
        second.id.push_str(".derived");
        second.sync_void = false;
        if let Some(id) = &mut second.contract_member {
            id.push_str(".derived");
        }
        second.message = format!(
            "Expected {mapped} derived from {} ({})",
            item.name, item.location
        );
        second.select = Some(exact(&mapped));
        second.signature = Some(self.signature(
            contextual,
            &args,
            variant.options.as_ref().or(style.options.as_ref()),
            style.no_fallback,
        ));
        second.returns = result(Some(&variant.returns))?;
        Ok(vec![rule, second])
    }
}
