use anyhow::{Context, Result, bail, ensure};
use mlang_core::Language;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const LANGUAGES: [Language; 4] = [
    Language::Go,
    Language::Python,
    Language::Rust,
    Language::Typescript,
];

pub(crate) enum Pattern {
    Regex(regex::Regex),
    Semantic(Semantic),
    Missing(String),
}
impl Pattern {
    pub fn compile(
        text: &str,
        types: &Types,
        language: Option<Language>,
        strict: bool,
    ) -> Result<Self> {
        if !text.starts_with('$') {
            return Ok(Self::Regex(regex::Regex::new(text)?));
        }
        let lang = language.context("semantic expression requires language")?;
        match types.resolve(text, lang)? {
            Some(s) => Ok(Self::Semantic(s)),
            None => {
                ensure!(!strict, "missing {lang:?} mapping for {text}");
                Ok(Self::Missing(format!(
                    "missing {lang:?} mapping for {text}"
                )))
            }
        }
    }
    pub fn is_match(&self, text: &str) -> bool {
        match self {
            Self::Regex(r) => r.is_match(text),
            Self::Semantic(s) => s.matches(text),
            Self::Missing(_) => false,
        }
    }
    pub fn semantic(&self) -> Option<&Semantic> {
        if let Self::Semantic(s) = self {
            Some(s)
        } else {
            None
        }
    }
}

#[derive(Default, Deserialize)]
pub(crate) struct Alias {
    pub expression: Option<String>,
    #[serde(flatten)]
    pub mappings: BTreeMap<Language, String>,
}
#[derive(Default, Deserialize)]
pub(crate) struct Representation {
    pub parameters: Option<Vec<String>>,
    #[serde(flatten)]
    pub mappings: BTreeMap<Language, String>,
}

#[derive(Clone, Debug)]
enum Part {
    Text(String),
    Slot(String),
    Reference(String, Option<Vec<Expr>>),
}
#[derive(Clone, Debug)]
struct Expr(Vec<Part>);

struct Parser<'a> {
    rest: &'a str,
}
impl Parser<'_> {
    fn take(&mut self, c: char) -> bool {
        if let Some(rest) = self.rest.strip_prefix(c) {
            self.rest = rest;
            true
        } else {
            false
        }
    }
    fn word(&mut self) -> Result<String> {
        let len = self
            .rest
            .find(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.'))
            .unwrap_or(self.rest.len());
        ensure!(len > 0, "expected a name near `{}`", self.rest);
        let (word, rest) = self.rest.split_at(len);
        self.rest = rest;
        Ok(word.into())
    }
    fn reference(&mut self, depth: usize) -> Result<Part> {
        ensure!(depth < 64, "type expression nesting exceeds 64 levels");
        let name = self.word()?;
        if !self.take('<') {
            return Ok(Part::Reference(name, None));
        }
        let mut args = Vec::new();
        loop {
            self.rest = self.rest.trim_start();
            let arg = self.sequence(true, depth + 1)?;
            ensure!(!arg.0.is_empty(), "empty argument in ${name}");
            args.push(arg);
            if self.take('>') {
                break;
            }
            ensure!(self.take(','), "expected `,` or `>` in ${name}");
        }
        Ok(Part::Reference(name, Some(args)))
    }
    fn sequence(&mut self, argument: bool, depth: usize) -> Result<Expr> {
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut delimiters = Vec::new();
        while let Some(c) = self.rest.chars().next() {
            let arrow = c == '>' && text.ends_with(['-', '=']);
            if argument && delimiters.is_empty() && matches!(c, ',' | '>') && !arrow {
                break;
            }
            self.rest = &self.rest[c.len_utf8()..];
            match c {
                '$' | '{' => {
                    if !text.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                    }
                    if c == '$' {
                        parts.push(self.reference(depth)?);
                    } else {
                        let name = self.word()?;
                        ensure!(self.take('}'), "unclosed placeholder {{{name}}}");
                        parts.push(Part::Slot(name));
                    }
                }
                '}' => bail!("unexpected `}}` in type template"),
                _ => {
                    if !arrow {
                        match c {
                            '<' => delimiters.push('>'),
                            '(' => delimiters.push(')'),
                            '[' => delimiters.push(']'),
                            '>' | ')' | ']' => {
                                ensure!(delimiters.pop() == Some(c), "unbalanced delimiter `{c}`")
                            }
                            _ => {}
                        }
                    }
                    text.push(c);
                }
            }
        }
        ensure!(
            delimiters.is_empty(),
            "unclosed delimiter in type expression"
        );
        if argument {
            text.truncate(text.trim_end().len());
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        if argument && parts.len() > 1 && matches!(parts.first(), Some(Part::Reference(..))) {
            bail!("unexpected text after semantic argument; expected `,` or `>`");
        }
        Ok(Expr(parts))
    }
}
impl Expr {
    fn parse(text: &str) -> Result<Self> {
        let mut parser = Parser { rest: text.trim() };
        ensure!(
            parser.take('$'),
            "expected a $semantic_type or $representation<...>"
        );
        let part = parser.reference(0)?;
        ensure!(
            parser.rest.is_empty(),
            "unexpected trailing `{}` in `{text}`",
            parser.rest
        );
        Ok(Self(vec![part]))
    }
    fn template(text: &str) -> Result<Self> {
        ensure!(!text.trim().is_empty(), "empty representation template");
        Parser { rest: text }.sequence(false, 0)
    }
    fn canonical(&self) -> String {
        let mut out = String::new();
        for part in &self.0 {
            match part {
                Part::Text(value) => out.push_str(value),
                Part::Slot(key) => out.push_str(&format!("{{{key}}}")),
                Part::Reference(key, args) => {
                    out.push('$');
                    out.push_str(key);
                    if let Some(args) = args {
                        out.push('<');
                        out.push_str(
                            &args
                                .iter()
                                .map(Expr::canonical)
                                .collect::<Vec<_>>()
                                .join(", "),
                        );
                        out.push('>');
                    }
                }
            }
        }
        out
    }
}

#[derive(Default)]
struct Entry {
    params: Option<Vec<String>>,
    default: Option<Expr>,
    mappings: BTreeMap<Language, Expr>,
}
#[derive(Default)]
pub(crate) struct Types {
    definitions: BTreeMap<String, Entry>,
    reverse: BTreeMap<(Language, String), Option<String>>,
}
#[derive(Clone, Debug)]
pub(crate) struct Semantic {
    pub expression: String,
    pub concrete: String,
}
impl Semantic {
    pub fn matches(&self, text: &str) -> bool {
        normalize(text) == normalize(&self.concrete)
    }
}

impl Types {
    pub fn compile(
        aliases: BTreeMap<String, Alias>,
        representations: BTreeMap<String, Representation>,
    ) -> Result<Self> {
        let mut types = Self::default();
        for (name, alias) in aliases {
            ensure!(
                alias.expression.is_some() || !alias.mappings.is_empty(),
                "${name} has no language mappings or expression"
            );
            let default = alias
                .expression
                .as_deref()
                .map(Expr::parse)
                .transpose()
                .with_context(|| format!("types.{name}.expression"))?;
            let mut entry = Entry {
                default,
                ..Default::default()
            };
            for (lang, text) in alias.mappings {
                ensure!(
                    !text.trim().is_empty(),
                    "empty {lang:?} mapping for ${name}"
                );
                let expr = if text.starts_with('$') {
                    Expr::parse(&text).with_context(|| format!("types.{name}.{lang:?}"))?
                } else {
                    Expr(vec![Part::Text(text)])
                };
                entry.mappings.insert(lang, expr);
            }
            types.definitions.insert(name, entry);
        }
        for (name, repr) in representations {
            ensure!(
                !types.definitions.contains_key(&name),
                "ambiguous ${name}: both type and representation"
            );
            let params = repr
                .parameters
                .with_context(|| format!("{name}: missing parameters"))?;
            ensure!(
                !params.is_empty() && !repr.mappings.is_empty(),
                "{name}: expected parameters and language mappings"
            );
            let mut unique = BTreeSet::new();
            for p in &params {
                ensure!(
                    !p.is_empty() && p.chars().all(|c| c == '_' || c.is_alphanumeric()),
                    "invalid parameter `{p}` in {name}"
                );
                ensure!(unique.insert(p), "duplicate parameter {p} in {name}");
            }
            let mut entry = Entry {
                params: Some(params),
                ..Default::default()
            };
            for (lang, text) in repr.mappings {
                entry.mappings.insert(
                    lang,
                    Expr::template(&text)
                        .with_context(|| format!("representations.{name}.{lang:?}"))?,
                );
            }
            types.definitions.insert(name, entry);
        }
        for (name, entry) in &types.definitions {
            let params = entry.params.as_deref().unwrap_or_default();
            let args = params
                .iter()
                .map(|p| Expr(vec![Part::Text(p.clone())]))
                .collect();
            let expr = Expr(vec![Part::Reference(
                name.clone(),
                entry.params.as_ref().map(|_| args),
            )]);
            let mut mapped = false;
            for lang in LANGUAGES {
                let value = types
                    .render(&expr, lang)
                    .with_context(|| format!("${name} ({lang:?})"))?;
                if let Some(text) = value {
                    mapped = true;
                    if entry.params.is_none() {
                        types
                            .reverse
                            .entry((lang, normalize(&text)))
                            .and_modify(|v| *v = None)
                            .or_insert_with(|| Some(format!("${name}")));
                    }
                } else {
                    ensure!(
                        !entry.mappings.contains_key(&lang),
                        "missing {lang:?} mapping in definition ${name}"
                    );
                }
            }
            ensure!(mapped, "${name}: no language has all required mappings");
        }
        Ok(types)
    }
    fn render(&self, expr: &Expr, language: Language) -> Result<Option<String>> {
        let mut resolver = Resolver {
            types: self,
            language,
            stack: vec![],
            budget: 10000,
            missing: false,
        };
        let result = resolver.eval(expr, &BTreeMap::new())?;
        Ok((!resolver.missing).then_some(result))
    }
    /// Resolve embedded references in literal IDL bindings such as `Option<$text>`.
    pub(crate) fn render_binding(&self, text: &str, lang: Language) -> Result<String> {
        if !text.contains('$') {
            return Ok(text.to_owned());
        }
        let expr = Expr::template(text)?;
        self.render(&expr, lang)?
            .with_context(|| format!("missing {lang:?} mapping for {text}"))
    }

    /// Inspect a direct representation application without splitting nested arguments.
    pub(crate) fn arguments(text: &str, representation: &str) -> Result<Option<Vec<String>>> {
        if !text.starts_with('$') {
            return Ok(None);
        }
        let expr = Expr::parse(text)?;
        match expr.0.as_slice() {
            [Part::Reference(name, Some(args))] if name == representation => {
                Ok(Some(args.iter().map(Expr::canonical).collect()))
            }
            _ => Ok(None),
        }
    }

    pub fn resolve(&self, text: &str, language: Language) -> Result<Option<Semantic>> {
        let expr =
            Expr::parse(text).with_context(|| format!("invalid type expression `{text}`"))?;
        Ok(self.render(&expr, language)?.map(|concrete| Semantic {
            expression: expr.canonical(),
            concrete,
        }))
    }
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.definitions.contains_key(name)
    }
    pub fn infer(&self, lang: Language, actual: &str) -> Option<String> {
        self.reverse
            .get(&(lang, normalize(actual)))
            .cloned()
            .flatten()
    }
}
struct Resolver<'a> {
    types: &'a Types,
    language: Language,
    stack: Vec<String>,
    budget: usize,
    missing: bool,
}
impl Resolver<'_> {
    fn eval(&mut self, expr: &Expr, slots: &BTreeMap<String, String>) -> Result<String> {
        let mut out = String::new();
        for part in &expr.0 {
            ensure!(
                self.budget > 0 && self.stack.len() < 64,
                "type expansion limit exceeded"
            );
            self.budget -= 1;
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Slot(key) => out.push_str(
                    slots
                        .get(key)
                        .with_context(|| format!("unknown placeholder {{{key}}}"))?,
                ),
                Part::Reference(name, args) => {
                    let entry = self.types.definitions.get(name).with_context(|| {
                        if args.is_some() {
                            format!("unknown representation ${name}")
                        } else {
                            format!("unknown semantic type ${name}")
                        }
                    })?;
                    let mut values = BTreeMap::new();
                    match (&entry.params, args) {
                        (None, None) => {}
                        (Some(params), Some(args)) => {
                            ensure!(
                                params.len() == args.len(),
                                "${name} expects {} arguments, got {}",
                                params.len(),
                                args.len()
                            );
                            for (param, arg) in params.iter().zip(args) {
                                values.insert(param.clone(), self.eval(arg, slots)?);
                            }
                        }
                        (Some(_), None) => bail!("representation ${name} needs arguments"),
                        (None, Some(_)) => bail!("semantic type ${name} takes no arguments"),
                    }
                    ensure!(
                        !self.stack.contains(name),
                        "recursive type definition: {} -> {name}",
                        self.stack.join(" -> ")
                    );
                    if let Some(template) = entry
                        .mappings
                        .get(&self.language)
                        .or(entry.default.as_ref())
                    {
                        self.stack.push(name.clone());
                        out.push_str(&self.eval(template, &values)?);
                        self.stack.pop();
                    } else {
                        self.missing = true;
                    }
                }
            }
            ensure!(out.len() <= 65536, "expanded type exceeds 64 KiB");
        }
        Ok(out)
    }
}

// Ignore spacing around punctuation without joining adjacent words or changing quoted literals.
pub(crate) fn normalize(text: &str) -> String {
    let mut result = String::new();
    let mut space = false;
    let mut quote = None;
    let mut escape = false;
    let word = |c: char| c.is_alphanumeric() || c == '_';
    for c in text.chars() {
        if let Some(q) = quote {
            result.push(c);
            if !escape && c == q {
                quote = None;
            }
            escape = !escape && c == '\\';
            continue;
        }
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && word(c) && result.ends_with(word) {
            result.push(' ');
        }
        space = false;
        if matches!(c, '"' | '\'' | '`') {
            quote = Some(c);
        }
        result.push(c);
    }
    result
}
