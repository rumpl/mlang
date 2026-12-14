use super::{Pattern, Policy, expression::Semantic};

#[derive(Default)]
pub(super) struct Hints<'a> {
    pub returns: Vec<&'a Semantic>,
    pub field: Vec<&'a Semantic>,
    pub parameters: Vec<Vec<&'a Semantic>>,
    associated: BTreeMap<String, Vec<&'a Semantic>>,
}

fn no_types(types: &[Option<String>]) -> bool {
    types.iter().all(Option::is_none)
}
use heck::ToSnakeCase;
use mlang_core::{Kind, Language, Modifiers, Parameter, Source, Symbol};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Comparison {
    ignore: BTreeSet<String>,
    allow_missing: BTreeMap<Language, BTreeSet<String>>,
    signatures: Option<bool>,
}
impl Comparison {
    pub fn merge(&mut self, other: Self) {
        self.ignore.extend(other.ignore);
        for (language, keys) in other.allow_missing {
            self.allow_missing.entry(language).or_default().extend(keys);
        }
        self.signatures = other.signatures.or(self.signatures);
    }
}

#[derive(Serialize)]
pub struct Declaration {
    pub language: Language,
    pub path: String,
    pub key: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub signature_rules: Vec<String>,
    /// Explicit presence requirements selecting this declaration, not proof of conformance.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub required_by: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub required_values: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic_returns: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic_field_type: Option<String>,
    #[serde(skip_serializing_if = "no_types")]
    pub semantic_parameter_types: Vec<Option<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub semantic_associated_types: BTreeMap<String, String>,
    #[serde(flatten)]
    pub symbol: Symbol,
}

#[derive(Serialize)]
pub struct Difference {
    pub key: String,
    pub reason: &'static str,
    pub left: Vec<Declaration>,
    pub right: Vec<Declaration>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Signature {
    trait_path: Option<String>,
    impl_target: Option<String>,
    receiver: Option<String>,
    associated_types: BTreeMap<String, String>,
    enum_values: Option<mlang_core::EnumValues>,
    modifiers: Modifiers,
    parameters: ComparedParameters,
    returns: Option<String>,
    field_type: Option<String>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ComparedParameters {
    Concrete(Vec<Parameter>),
    Contracts(Vec<String>),
}

impl Declaration {
    fn signature(&self, shared: &BTreeSet<&str>, rust_details: bool) -> Signature {
        let s = &self.symbol;
        let contracts: Vec<_> = self
            .signature_rules
            .iter()
            .filter(|id| shared.contains(id.as_str()))
            .cloned()
            .collect();
        let parameters = if contracts.is_empty() {
            let mut actual = s.parameters.clone();
            for (i, p) in actual.iter_mut().enumerate() {
                if let Some(semantic) = &self.semantic_parameter_types[i] {
                    p.annotation = Some(semantic.clone());
                }
                p.name = p.name.to_snake_case();
            }
            ComparedParameters::Concrete(actual)
        } else {
            ComparedParameters::Contracts(contracts)
        };
        Signature {
            parameters,
            trait_path: if rust_details {
                s.trait_path.clone()
            } else {
                None
            },
            receiver: if rust_details {
                s.receiver.clone()
            } else {
                None
            },
            associated_types: s
                .associated_types
                .iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        self.semantic_associated_types
                            .get(key)
                            .unwrap_or(value)
                            .clone(),
                    )
                })
                .collect(),
            impl_target: s.impl_target.clone(),
            enum_values: s.enum_values.clone(),
            modifiers: s.modifiers.clone(),
            returns: self.semantic_returns.clone().or_else(|| s.returns.clone()),
            field_type: self
                .semantic_field_type
                .clone()
                .or_else(|| s.field_type.clone()),
        }
    }
}

fn same_signatures(left: &[Declaration], right: &[Declaration]) -> bool {
    fn ids(items: &[Declaration]) -> BTreeSet<&str> {
        items
            .iter()
            .flat_map(|d| d.signature_rules.iter().map(String::as_str))
            .collect()
    }
    let shared = ids(left).intersection(&ids(right)).copied().collect();
    let rust_details = left
        .iter()
        .chain(right)
        .all(|d| d.language == Language::Rust);
    let signatures = |items: &[Declaration]| {
        let mut v: Vec<_> = items
            .iter()
            .map(|item| item.signature(&shared, rust_details))
            .collect();
        v.sort();
        v
    };
    signatures(left) == signatures(right)
}

impl Policy {
    pub fn inventory(&self, files: &[Source]) -> Vec<Declaration> {
        let mut declarations = Vec::new();
        for file in files {
            for original in file
                .symbols
                .iter()
                .filter(|s| s.public && s.kind != Kind::Import)
            {
                let symbol = original.clone();
                let language = file.language;
                let mut hints = Hints {
                    parameters: vec![vec![]; symbol.parameters.len()],
                    ..Default::default()
                };
                let mut required_by = BTreeSet::new();
                let mut required_values = BTreeSet::new();
                for check in &self.capabilities {
                    if let Some(id) = check.requirement(language, original) {
                        required_by.insert(id.to_owned());
                    }
                    check.hints(language, original, &mut hints);
                }
                let mut signature_rules = vec![];
                for c in self.signatures.iter().filter(|c| {
                    c.def.language.is_none_or(|l| l == language)
                        && c.in_scope(file)
                        && c.selects(original)
                }) {
                    if c.def.require {
                        required_by.insert(c.def.id.clone());
                        required_values.extend(c.def.required_values.iter().cloned());
                    }
                    hints
                        .returns
                        .extend(c.returns.as_ref().and_then(Pattern::semantic));
                    hints
                        .field
                        .extend(c.field_type.as_ref().and_then(Pattern::semantic));
                    for (i, list) in hints.parameters.iter_mut().enumerate() {
                        list.extend(
                            c.parameter_types
                                .as_ref()
                                .and_then(|v| v.get(i))
                                .and_then(Pattern::semantic),
                        );
                        list.extend(
                            c.signature
                                .as_ref()
                                .and_then(|s| s.parameter_semantic(i, &symbol.parameters[i])),
                        );
                    }
                    for (key, pattern) in &c.rust.associated {
                        hints
                            .associated
                            .entry(key.clone())
                            .or_default()
                            .extend(pattern.semantic());
                    }
                    if c.signature
                        .as_ref()
                        .is_some_and(|sig| sig.mismatch(&symbol.parameters).is_none())
                    {
                        // Profiles lower the same logical method to different argument lists.
                        signature_rules
                            .push(c.def.contract_member.as_ref().unwrap_or(&c.def.id).clone());
                    }
                }
                let choose = |actual: &str, candidates: Vec<&Semantic>| {
                    if candidates.is_empty() {
                        return self.vocabulary.types.infer(language, actual);
                    }
                    let matches: BTreeSet<_> = candidates
                        .iter()
                        .filter(|s| s.matches(actual))
                        .map(|s| s.expression.clone())
                        .collect();
                    if matches.len() == 1 {
                        matches.into_iter().next()
                    } else {
                        None
                    }
                };
                let semantic_returns = symbol.returns.as_deref().and_then(|actual| {
                    choose(actual, hints.returns.clone()).or_else(|| {
                        symbol
                            .unnamed_returns
                            .as_deref()
                            .and_then(|ty| choose(ty, hints.returns))
                    })
                });
                let semantic_field_type = symbol
                    .field_type
                    .as_deref()
                    .and_then(|actual| choose(actual, hints.field));
                let semantic_parameter_types = symbol
                    .parameters
                    .iter()
                    .zip(hints.parameters)
                    .map(|(p, list)| {
                        p.annotation.as_deref().and_then(|actual| {
                            choose(
                                if p.variadic {
                                    actual.strip_prefix("...").unwrap_or(actual)
                                } else {
                                    actual
                                },
                                list,
                            )
                        })
                    })
                    .collect();
                let semantic_associated_types = symbol
                    .associated_types
                    .iter()
                    .filter_map(|(key, actual)| {
                        choose(actual, hints.associated.remove(key).unwrap_or_default())
                            .map(|v| (key.clone(), v))
                    })
                    .collect();
                let owner = symbol
                    .owner
                    .as_ref()
                    .map(|o| format!("{}.", o.to_snake_case()))
                    .unwrap_or_default();
                let key = format!("{:?}:{owner}{}", symbol.kind, symbol.name.to_snake_case())
                    .to_lowercase();
                signature_rules.sort();
                declarations.push(Declaration {
                    semantic_returns,
                    semantic_field_type,
                    semantic_parameter_types,
                    semantic_associated_types,
                    signature_rules,
                    required_by,
                    required_values,
                    language,
                    path: file.path.clone(),
                    key,
                    symbol,
                });
            }
        }
        declarations.sort_by(|a, b| {
            (&a.key, a.language, &a.path, a.symbol.line, a.symbol.column).cmp(&(
                &b.key,
                b.language,
                &b.path,
                b.symbol.line,
                b.symbol.column,
            ))
        });
        declarations
    }

    fn grouped(&self, files: &[Source]) -> BTreeMap<String, Vec<Declaration>> {
        let mut result = BTreeMap::new();
        for d in self.inventory(files) {
            result.entry(d.key.clone()).or_insert_with(Vec::new).push(d);
        }
        result
    }

    pub fn differences(&self, left: &[Source], right: &[Source]) -> Vec<Difference> {
        let allowed = |sources: &[Source], key: &str| {
            sources.iter().all(|f| {
                self.compare
                    .allow_missing
                    .get(&f.language)
                    .is_some_and(|set| set.contains(key))
            })
        };
        let mut a = self.grouped(left);
        let mut b = self.grouped(right);
        let keys: BTreeSet<_> = a.keys().chain(b.keys()).cloned().collect();

        let mut differences = Vec::new();
        for key in keys {
            if self.compare.ignore.contains(&key) {
                continue;
            }
            let l = a.remove(&key).unwrap_or_default();
            let r = b.remove(&key).unwrap_or_default();
            let reason = if l.is_empty() {
                if allowed(left, &key) {
                    continue;
                }
                "missing_left"
            } else if r.is_empty() {
                if allowed(right, &key) {
                    continue;
                }
                "missing_right"
            } else if self.compare.signatures.unwrap_or(true) && !same_signatures(&l, &r) {
                "signature"
            } else {
                continue;
            };
            differences.push(Difference {
                key,
                reason,
                left: l,
                right: r,
            });
        }
        differences
    }
}
