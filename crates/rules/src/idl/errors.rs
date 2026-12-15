//! Named error classifications describe public API shape, not runtime matching.
use super::{Compiler, Decl, exact, parser::ErrorCase};
use anyhow::{Result, bail, ensure};
use heck::ToUpperCamelCase;
use mlang_core::{Kind, Language};
use std::collections::BTreeSet;

impl Compiler<'_> {
    pub(super) fn error_groups(&mut self) -> Result<()> {
        for group in self.profile.error_getters.keys() {
            ensure!(
                self.lang == Language::Typescript
                    && matches!(
                        self.model.declarations.get(group).map(|d| &d.decl),
                        Some(Decl::Errors(_))
                    ),
                "invalid error getter group {group}"
            );
        }
        let mut targets = BTreeSet::new();
        for d in self.model.declarations.values() {
            let Decl::Errors(cases) = &d.decl else {
                continue;
            };
            let mut names = vec![];
            for case in cases {
                match case {
                    ErrorCase::Named(name) => names.push(name.clone()),
                    ErrorCase::Enum(name) => {
                        let Some(Decl::Enum(values)) =
                            self.model.declarations.get(name).map(|d| &d.decl)
                        else {
                            bail!("{}: expected enum {name}", d.location)
                        };
                        names.extend(values.iter().map(|v| v.to_upper_camel_case()));
                    }
                }
            }
            let getter = self.profile.error_getters.get(&d.name);
            for name in names {
                let key = format!("{}.{name}", d.name);
                let (kind, default) = match self.lang {
                    Language::Go => (Kind::Variable, format!("Err{}", self.spelling(&name))),
                    Language::Typescript if getter.is_some() => {
                        (Kind::Field, format!("is{}", name.to_upper_camel_case()))
                    }
                    Language::Typescript | Language::Python => {
                        (Kind::Type, format!("{}Error", name.to_upper_camel_case()))
                    }
                    Language::Rust => bail!("unsupported errors group in Rust"),
                };
                let target = self.profile.names.get(&key).cloned().unwrap_or(default);
                ensure!(
                    targets.insert((getter, target.clone())),
                    "{}: duplicate error target {target}",
                    d.location
                );
                let mut rule = self.rule(&key, kind, &d.location);
                rule.select = Some(exact(&target));
                rule.message = format!("Expected {key} as {target} ({})", d.location);
                if let Some(owner) = getter {
                    rule.owner = Some(exact(owner));
                    rule.getter = Some(true);
                    rule.is_static = Some(false);
                    rule.readonly = Some(true);
                    rule.field_type = Some(exact("boolean"));
                } else if kind == Kind::Variable {
                    rule.field_type = Some(exact("error"));
                } else {
                    rule.require_class = true;
                }
                self.rules.push(rule);
            }
        }
        Ok(())
    }
}
