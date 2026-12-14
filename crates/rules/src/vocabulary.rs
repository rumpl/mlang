use super::Definition;
use anyhow::{Result, ensure};
use heck::{ToLowerCamelCase, ToSnakeCase, ToUpperCamelCase};
use mlang_core::Language;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Deserialize)]
pub(crate) enum Case {
    #[serde(rename = "PascalCase")]
    Pascal,
    #[serde(rename = "Go")]
    Go,
    #[serde(rename = "camelCase")]
    Camel,
    #[serde(rename = "snake_case")]
    Snake,
}

#[derive(Default)]
pub(crate) struct Vocabulary {
    pub casing: BTreeMap<Language, Case>,
    pub parameters: crate::signature::Groups,
    pub types: crate::expression::Types,
}

impl Vocabulary {
    pub(crate) fn spelling(&self, language: Language, name: &str) -> String {
        match self.casing.get(&language) {
            Some(Case::Pascal) => name.to_upper_camel_case(),
            Some(Case::Go) => crate::go_name::exported(name),
            Some(Case::Camel) => name.to_lower_camel_case(),
            Some(Case::Snake) => name.to_snake_case(),
            None => name.into(),
        }
    }

    pub fn expand(&self, def: Definition) -> Result<Vec<Definition>> {
        let semantic = def
            .field_type
            .iter()
            .chain(&def.returns)
            .chain(def.associated_types.values())
            .chain(def.parameter_types.iter().flatten())
            .any(|v| v.starts_with('$'));
        if !semantic
            && def.signature.is_none()
            && def.canonical_name.is_none()
            && (self.casing.is_empty()
                || (def.required_methods.is_empty() && def.required_fields.is_empty()))
        {
            return Ok(vec![def]);
        }
        let mut result = Vec::new();
        for language in crate::expression::LANGUAGES {
            if def.language.is_some_and(|l| l != language) {
                continue;
            }
            let mut rule = def.clone();
            rule.language = Some(language);
            if let Some(name) = &def.canonical_name {
                ensure!(!name.trim().is_empty(), "empty canonical_name");
                let expected = self.spelling(language, name);
                if rule.message.is_empty() {
                    rule.message = format!("Expected {expected}");
                }
                let exact = format!("^{}$", regex::escape(&expected));
                if rule.select.is_none() {
                    rule.select = Some(exact.clone());
                }
                ensure!(
                    rule.name.is_none(),
                    "name and canonical_name cannot be combined"
                );
                rule.name = Some(exact);
            }
            for name in rule
                .required_methods
                .iter_mut()
                .chain(&mut rule.required_fields)
            {
                *name = self.spelling(language, name);
            }

            result.push(rule);
        }
        Ok(result)
    }
}
