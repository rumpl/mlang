use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeSet, path::Path};

#[derive(Clone, Debug)]
pub(super) struct Ty {
    pub name: String,
    pub args: Vec<Ty>,
    pub optional: bool,
}

#[derive(Clone)]
pub(super) struct Param {
    pub name: String,
    pub ty: Ty,
    pub variadic: bool,
}

#[derive(Clone)]
pub(super) enum Member {
    Spread(Ty),
    Embed(Ty),
    Field(Option<Ty>),
    Call {
        is_async: bool,
        params: Option<Vec<Param>>,
        output: Option<Ty>,
    },
}

#[derive(Clone)]
pub(super) struct Annotation {
    pub name: String,
    pub arg: Option<String>,
}
#[derive(Clone)]
pub(super) struct Item {
    pub location: String,
    pub name: String,
    pub annotations: Vec<Annotation>,
    pub member: Member,
}

#[derive(Clone)]
pub(super) enum ErrorCase {
    Named(String),
    Enum(String),
}

#[derive(Clone)]
pub(super) enum Decl {
    Import(String),
    External,
    Binding(
        Option<Ty>,
        std::collections::BTreeMap<mlang_core::Language, String>,
    ),
    Enum(Vec<String>),
    Errors(Vec<ErrorCase>),
    Type(Vec<Item>),
    Template(Vec<Item>),
    Extend(Vec<Item>),
    Function(Item),
    Constant(Ty),
}

#[derive(Clone)]
pub(super) struct Declaration {
    pub location: String,
    pub name: String,
    pub params: Vec<String>,
    pub annotations: Vec<Annotation>,
    pub decl: Decl,
}

struct Parser<'a> {
    path: &'a Path,
    len: usize,
    lines: Vec<usize>,
    rest: &'a str,
}

pub(super) fn parse(path: &Path, text: &str) -> Result<Vec<Declaration>> {
    let mut p = Parser {
        path,
        len: text.len(),
        lines: std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect(),
        rest: text,
    };
    let mut out = Vec::new();
    loop {
        p.space();
        if p.rest.is_empty() {
            return Ok(out);
        }
        out.push(p.declaration().with_context(|| p.location())?);
        p.separator();
    }
}

impl Parser<'_> {
    fn location(&self) -> String {
        let offset = self.len - self.rest.len();
        let line = self.lines.partition_point(|i| *i <= offset);
        let col = offset - self.lines[line - 1] + 1;
        format!("{}:{line}:{col}", self.path.display())
    }
    fn space(&mut self) {
        loop {
            self.rest = self.rest.trim_start();
            if !self.rest.starts_with("//") {
                break;
            }
            self.rest = self.rest.split_once('\n').map_or("", |(_, r)| r);
        }
    }
    fn take(&mut self, token: &str) -> bool {
        self.space();
        let Some(rest) = self.rest.strip_prefix(token) else {
            return false;
        };
        if token.starts_with(char::is_alphabetic)
            && rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')
        {
            return false;
        }
        self.rest = rest;
        true
    }
    fn expect(&mut self, token: &str) -> Result<()> {
        ensure!(self.take(token), "expected `{token}`");
        Ok(())
    }
    fn separator(&mut self) {
        if !self.take(",") {
            self.take(";");
        }
    }
    fn word(&mut self) -> Result<String> {
        self.space();
        let len = self
            .rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        ensure!(
            len > 0 && !self.rest.as_bytes()[0].is_ascii_digit(),
            "expected identifier"
        );
        let (word, rest) = self.rest.split_at(len);
        self.rest = rest;
        Ok(word.into())
    }
    fn string(&mut self) -> Result<String> {
        self.expect("\"")?;
        let (value, rest) = self.rest.split_once('"').context("unterminated string")?;
        ensure!(!value.contains('\n'), "multiline string");
        self.rest = rest;
        Ok(value.into())
    }
    fn annotations(&mut self) -> Result<Vec<Annotation>> {
        let mut out = vec![];
        while self.take("@") {
            let name = self.word()?;
            let arg = if self.take("(") {
                let arg = self.word()?;
                self.expect(")")?;
                Some(arg)
            } else {
                None
            };
            out.push(Annotation { name, arg });
        }
        Ok(out)
    }
    fn list<T>(
        &mut self,
        end: &str,
        mut element: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut items = vec![];
        while !self.take(end) {
            items.push(element(self)?);
            if !self.take(",") {
                self.expect(end)?;
                break;
            }
        }
        Ok(items)
    }
    fn ty(&mut self, depth: usize) -> Result<Ty> {
        ensure!(depth < 64, "type nesting limit");
        let name = self.word()?;
        let args = if self.take("<") {
            let args = self.list(">", |p| p.ty(depth + 1))?;
            ensure!(!args.is_empty(), "empty type arguments");
            args
        } else {
            vec![]
        };
        Ok(Ty {
            name,
            args,
            optional: self.take("?"),
        })
    }
    fn param(&mut self) -> Result<Param> {
        let variadic = self.take("...");
        let name = self.word()?;
        self.expect(":")?;
        Ok(Param {
            name,
            variadic,
            ty: self.ty(0)?,
        })
    }
    fn item(&mut self, annotations: Vec<Annotation>, location: String) -> Result<Item> {
        let is_async = self.take("async");
        let (name, member) = if self.take("fn") {
            self.expect_name_and_call(is_async)?
        } else if is_async {
            bail!("expected fn after async");
        } else if self.take("embed") {
            let ty = self.ty(0)?;
            ensure!(
                annotations.is_empty() && !ty.optional,
                "expected embed Type"
            );
            (ty.name.clone(), Member::Embed(ty))
        } else if self.take("...") {
            ensure!(
                annotations.is_empty(),
                "annotate the template, not its spread"
            );
            let ty = self.ty(0)?;
            ensure!(!ty.optional, "optional spread");
            (ty.name.clone(), Member::Spread(ty))
        } else {
            let name = self.word()?;
            self.expect(":")?;
            let ty = self.ty(0)?;
            ensure!(
                ty.name != "_" || (!ty.optional && ty.args.is_empty()),
                "wildcard field has no modifiers"
            );
            (name, Member::Field((ty.name != "_").then_some(ty)))
        };
        Ok(Item {
            location,
            name,
            member,
            annotations,
        })
    }
    fn expect_name_and_call(&mut self, is_async: bool) -> Result<(String, Member)> {
        let name = self.word()?;
        self.expect("(")?;
        let params = if self.take("*") {
            self.expect(")")?;
            None
        } else {
            let args = self.list(")", Self::param)?;
            let mut names = BTreeSet::new();
            for (i, p) in args.iter().enumerate() {
                ensure!(
                    p.name == "_" || names.insert(&p.name),
                    "duplicate argument {}",
                    p.name
                );
                ensure!(
                    !p.variadic || i + 1 == args.len(),
                    "variadic argument must be last"
                );
            }
            Some(args)
        };
        let output = if self.take("->") {
            Some(self.ty(0)?)
        } else {
            None
        };
        Ok((
            name,
            Member::Call {
                is_async,
                params,
                output,
            },
        ))
    }
    fn binding(&mut self, params: &[String], target: Option<Ty>) -> Result<Decl> {
        use mlang_core::Language;
        ensure!(params.is_empty(), "generic type bindings are not supported");
        let mut mappings = std::collections::BTreeMap::new();
        if self.take("{") {
            while !self.take("}") {
                let lang = match self.word()?.as_str() {
                    "go" => Language::Go,
                    "typescript" => Language::Typescript,
                    "rust" => Language::Rust,
                    "python" => Language::Python,
                    other => bail!("unknown language {other}"),
                };
                self.expect(":")?;
                ensure!(
                    mappings.insert(lang, self.string()?).is_none(),
                    "duplicate {lang:?} binding"
                );
                self.separator();
            }
            ensure!(!mappings.is_empty(), "empty type bindings");
        }
        Ok(Decl::Binding(target, mappings))
    }
    fn declaration(&mut self) -> Result<Declaration> {
        let location = self.location();
        let annotations = self.annotations()?;
        let mut params = vec![];
        let (name, decl) = if self.take("import") {
            ensure!(annotations.is_empty(), "unexpected import annotation");
            (String::new(), Decl::Import(self.string()?))
        } else if matches!(self.rest.split_whitespace().next(), Some("fn" | "async")) {
            let item = self.item(annotations.clone(), location.clone())?;
            (item.name.clone(), Decl::Function(item))
        } else {
            let kind = self.word()?;
            if kind == "extern" {
                self.expect("type")?;
            }
            let name = self.word()?;
            if self.take("<") {
                params = self.list(">", Self::word)?;
                ensure!(
                    !params.is_empty()
                        && params.iter().collect::<BTreeSet<_>>().len() == params.len(),
                    "invalid generic parameters"
                );
            }
            let decl = match kind.as_str() {
                "extern" if self.rest.starts_with('{') => self.binding(&params, None)?,
                "extern" => Decl::External,
                "const" => {
                    ensure!(params.is_empty(), "generic constant");
                    self.expect(":")?;
                    let ty = self.ty(0)?;
                    ensure!(!ty.optional, "optional constant");
                    Decl::Constant(ty)
                }
                "type" if self.take("=") => {
                    let target = self.ty(0)?;
                    self.binding(&params, Some(target))?
                }
                "errors" => {
                    ensure!(params.is_empty(), "generic error group");
                    self.expect("{")?;
                    let mut cases = vec![];
                    while !self.take("}") {
                        cases.push(if self.take("...") {
                            ErrorCase::Enum(self.word()?)
                        } else {
                            ErrorCase::Named(self.word()?)
                        });
                        self.separator();
                    }
                    ensure!(!cases.is_empty(), "empty error group");
                    Decl::Errors(cases)
                }
                "enum" => {
                    ensure!(params.is_empty(), "generic enum");
                    self.expect("{")?;
                    let mut values = vec![];
                    while !self.take("}") {
                        let name = self.word()?;
                        let value = if self.take("=") { self.string()? } else { name };
                        ensure!(!values.contains(&value), "duplicate enum value {value}");
                        values.push(value);
                        self.separator();
                    }
                    ensure!(!values.is_empty(), "empty enum");
                    Decl::Enum(values)
                }
                "type" | "template" | "extend" => {
                    self.expect("{")?;
                    let mut items = vec![];
                    while !self.take("}") {
                        let loc = self.location();
                        let tags = self.annotations()?;
                        items.push(self.item(tags, loc)?);
                        self.separator();
                    }
                    match kind.as_str() {
                        "type" => Decl::Type(items),
                        "template" => Decl::Template(items),
                        _ => Decl::Extend(items),
                    }
                }
                _ => bail!("unexpected declaration `{kind}`"),
            };
            (name, decl)
        };
        Ok(Declaration {
            location,
            name,
            params,
            annotations,
            decl,
        })
    }
}
