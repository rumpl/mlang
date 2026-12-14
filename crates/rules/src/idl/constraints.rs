//! Expand profile-wide checks using the same rules as standalone policies.
use super::{Compiler, exact};
use crate::Definition;
use anyhow::{Result, ensure};
use mlang_core::{Kind, Language};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FieldRequirement {
    owners: String,
    validate_on: Option<String>,
    name: String,
    #[serde(rename = "type")]
    ty: String,
    optional: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OptionField {
    #[serde(rename = "type")]
    ty: String,
    optional: bool,
}

impl Compiler<'_> {
    pub(super) fn constraints(&mut self) -> Result<()> {
        let profile = self.profile;
        let public = |id: &str, kind: Kind, message: &str| {
            let mut rule =
                Definition::required(format!("profile.{id}"), kind, self.lang, message.into());
            rule.require = false;
            rule
        };
        if let Some(pattern) = &profile.public_names {
            for kind in [Kind::Function, Kind::Method, Kind::Field] {
                let mut rule = public(
                    &format!("names.{kind:?}"),
                    kind,
                    "Use the public naming convention.",
                );
                let mut allowed = vec![pattern.clone()];
                if kind == Kind::Method && !profile.symbol_keys.is_empty() {
                    ensure!(
                        self.lang == Language::Typescript,
                        "symbol_keys requires TypeScript"
                    );
                    allowed.push(r"\[Symbol\.[a-zA-Z]+\]".into());
                    for key in &profile.symbol_keys {
                        for quote in ['\'', '"'] {
                            allowed
                                .push(regex::escape(&format!("[Symbol.for({quote}{key}{quote})]")));
                        }
                    }
                }
                rule.name = Some(format!("^(?:{})$", allowed.join("|")));
                self.rules.push(rule);
            }
        } else {
            ensure!(
                profile.symbol_keys.is_empty(),
                "symbol_keys requires public_names"
            );
        }
        for (id, field) in &profile.fields {
            let message = format!(
                "Require {}: {} on matching public types.",
                field.name, field.ty
            );
            let mut owners = public(&format!("{id}.owners"), Kind::Type, &message);
            owners.require = true;
            owners.select = Some(field.owners.clone());
            owners.required_fields.push(field.name.clone());
            self.rules.push(owners);
            let mut member = public(id, Kind::Field, &message);
            member.owner = Some(field.validate_on.as_ref().unwrap_or(&field.owners).clone());
            member.require = true;
            member.select = Some(exact(&self.spelling(&field.name)));
            member.field_type = Some(self.assertion(field.ty.clone())?);
            member.optional = Some(field.optional);
            member.is_static = Some(false);
            self.rules.push(member);
        }
        for (name, field) in &profile.option_fields {
            let spelling = self.spelling(name);
            let pattern = self.assertion(field.ty.clone())?;
            for owner in &self.option_owners {
                let mut rule = public(
                    &format!("options.{owner}.{name}"),
                    Kind::Field,
                    &format!("Expected {owner}.{spelling}: {}", field.ty),
                );
                rule.require = true;
                if self.rules.iter().any(|r| {
                    r.language == Some(self.lang)
                        && r.require
                        && r.kind == Kind::Type
                        && r.select.as_ref() == Some(&exact(owner))
                }) {
                    rule.required_owner = Some(owner.clone());
                }
                rule.owner = Some(exact(owner));
                rule.select = Some(exact(&spelling));
                rule.optional = Some(field.optional);
                rule.is_static = Some(false);
                rule.field_type = Some(pattern.clone());
                self.rules.push(rule);
            }
        }
        for owner in &profile.all_optional {
            let mut rule = public(
                &format!("optional.{owner}"),
                Kind::Field,
                "All configuration fields must be optional.",
            );
            rule.owner = Some(exact(&self.name(owner)));
            rule.optional = Some(true);
            self.rules.push(rule);
        }
        Ok(())
    }
}
