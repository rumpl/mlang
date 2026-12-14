use super::{Definition, Kind, Language, Source, Symbol};
use anyhow::{Result, ensure};
use regex::Regex;

pub(super) struct RustChecks {
    selector: Option<Regex>,
    required: Vec<Regex>,
    pub(super) associated: Vec<(String, super::Pattern)>,
}

impl Definition {
    pub(super) fn rust_only(&self) -> bool {
        self.kind == Kind::Implementation
            || self.trait_name.is_some()
            || !self.implements.is_empty()
            || self.receiver.is_some()
            || !self.associated_types.is_empty()
    }
}

fn trait_pattern(value: &str) -> Result<Regex> {
    ensure!(!value.trim().is_empty(), "empty trait pattern");
    // Bare identifiers and paths are exact; explicit regexes can select families.
    let pattern = if value
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | ':'))
    {
        format!("^{}$", regex::escape(value))
    } else {
        value.into()
    };
    Ok(Regex::new(&pattern)?)
}

fn matches_trait(pattern: &Regex, s: &Symbol) -> bool {
    let Some(full) = s.trait_path.as_deref() else {
        return false;
    };
    let path = full.split('<').next().unwrap_or(full).trim();
    pattern.is_match(full)
        || pattern.is_match(path)
        || pattern.is_match(path.rsplit("::").next().unwrap_or(path))
}

impl RustChecks {
    pub(super) fn compile(d: &Definition, types: &super::expression::Types) -> Result<Self> {
        ensure!(
            d.implements.is_empty() || d.kind == Kind::Type,
            "implements requires type"
        );
        ensure!(
            d.associated_types.is_empty() || d.kind == Kind::Implementation,
            "associated_types requires implementation"
        );
        ensure!(
            d.trait_name.is_none() || matches!(d.kind, Kind::Implementation | Kind::Method),
            "trait requires implementation or method"
        );
        if let Some(receiver) = &d.receiver {
            ensure!(d.kind == Kind::Method, "receiver requires method");
            ensure!(
                matches!(
                    receiver.as_str(),
                    "self" | "mut self" | "&self" | "&mut self" | "none"
                ),
                "invalid receiver {receiver}"
            );
        }
        let mut associated = Vec::new();
        for (key, value) in &d.associated_types {
            ensure!(
                !key.trim().is_empty() && !value.is_empty(),
                "empty associated type name or pattern"
            );
            associated.push((
                key.clone(),
                super::Pattern::compile(value, types, d.language, true)?,
            ));
        }
        Ok(Self {
            selector: d.trait_name.as_deref().map(trait_pattern).transpose()?,
            required: d
                .implements
                .iter()
                .map(|p| trait_pattern(p))
                .collect::<Result<_>>()?,
            associated,
        })
    }
    pub(super) fn selects(&self, s: &Symbol) -> bool {
        self.selector.as_ref().is_none_or(|p| matches_trait(p, s))
    }
    pub(super) fn check(
        &self,
        d: &Definition,
        s: &Symbol,
        files: &[Source],
        report: &mut impl FnMut(String),
    ) {
        if let Some(expected) = &d.receiver
            && s.receiver.as_ref() != Some(expected)
        {
            report(format!(
                "{}: expected receiver `{expected}`, found `{}`",
                s.name,
                s.receiver.as_deref().unwrap_or("none")
            ));
        }
        for (name, pattern) in d.implements.iter().zip(&self.required) {
            if !files
                .iter()
                .filter(|f| f.language == Language::Rust)
                .flat_map(|f| &f.symbols)
                .any(|i| {
                    i.kind == Kind::Implementation
                        && (!s.public || i.public)
                        && i.owner.as_ref() == Some(&s.name)
                        && matches_trait(pattern, i)
                })
            {
                report(format!("{} does not implement {name}", s.name));
            }
        }
        for (key, pattern) in &self.associated {
            let actual = s.associated_types.get(key);
            if !actual.is_some_and(|value| pattern.is_match(value)) {
                report(format!(
                    "{} for {}: associated type {key} is `{}`",
                    s.name,
                    s.owner.as_deref().unwrap_or("?"),
                    actual.map(String::as_str).unwrap_or("<missing>")
                ));
            }
        }
    }
}
