use super::parser::{self, Annotation, Decl, Declaration, Item, Member, Ty};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Default)]
pub(crate) struct Model {
    pub(super) declarations: BTreeMap<String, Declaration>,
    pub(super) functions: Vec<Item>,
    pub(super) extension_types: BTreeSet<String>,
    extensions: Vec<Declaration>,
    seen: BTreeSet<PathBuf>,
    active: BTreeSet<PathBuf>,
}

impl Model {
    // Look up the prelude only after local declarations, including extensions.
    // Its entries are types, never required SDK declarations.
    pub(super) fn type_declaration(&self, name: &str) -> Result<&Declaration> {
        use std::sync::LazyLock;
        static PRELUDE: LazyLock<BTreeMap<String, Declaration>> = LazyLock::new(|| {
            parser::parse(Path::new("prelude.mlang"), include_str!("prelude.mlang"))
                .expect("valid built-in type declarations")
                .into_iter()
                .map(|d| (d.name.clone(), d))
                .collect()
        });
        self.declarations
            .get(name)
            .or_else(|| PRELUDE.get(name))
            .with_context(|| format!("unknown type {name}"))
    }
    pub(crate) fn load(
        paths: &[PathBuf],
        aliases: &mut BTreeMap<String, crate::expression::Alias>,
    ) -> Result<Self> {
        use heck::ToSnakeCase;
        let mut model = Self::default();
        for path in paths {
            model.visit(path)?;
        }
        for d in model.declarations.values() {
            if let Decl::Binding(target, mappings) = &d.decl {
                let key = d.name.to_snake_case();
                let expression = target
                    .as_ref()
                    .map(|t| model.alias_target(t))
                    .transpose()
                    .with_context(|| d.location.clone())?;
                let alias = crate::expression::Alias {
                    expression,
                    mappings: mappings.clone(),
                };
                ensure!(
                    aliases.insert(key.clone(), alias).is_none(),
                    "{}: duplicate semantic type ${key}",
                    d.location
                );
            }
        }
        Ok(model)
    }
    fn alias_target(&self, ty: &Ty) -> Result<String> {
        use heck::ToSnakeCase;
        let d = self.type_declaration(&ty.name)?;
        ensure!(
            !ty.optional && d.params.len() == ty.args.len(),
            "invalid alias target {}",
            ty.name
        );
        let mut text = match d.decl {
            Decl::External | Decl::Binding(..) => format!("${}", ty.name.to_snake_case()),
            Decl::Type(_) | Decl::Enum(_) if ty.args.is_empty() => ty.name.clone(),
            _ => anyhow::bail!("invalid alias target {}", ty.name),
        };
        if !ty.args.is_empty() {
            let args = ty
                .args
                .iter()
                .map(|a| self.alias_target(a))
                .collect::<Result<Vec<_>>>()?;
            text.push_str(&format!("<{}>", args.join(", ")));
        }
        Ok(text)
    }
    pub(super) fn extended(
        &self,
        extensions: &[PathBuf],
        lang: mlang_core::Language,
    ) -> Result<Self> {
        let mut model = self.clone();
        let shared: BTreeSet<_> = model.declarations.keys().cloned().collect();
        for path in extensions {
            model.visit(path)?;
        }
        model.extension_types = model
            .declarations
            .keys()
            .filter(|n| !shared.contains(*n))
            .cloned()
            .collect();
        for name in &model.extension_types {
            let d = &model.declarations[name];
            if let Decl::Binding(target, mappings) = &d.decl {
                ensure!(
                    target.is_none()
                        && mappings.len() == 1
                        && mappings.get(&lang).is_some_and(|s| !s.trim().is_empty()),
                    "{}: expected a native {lang:?} binding for {name}",
                    d.location
                );
            }
        }
        for d in std::mem::take(&mut model.extensions) {
            let Some(Declaration {
                decl: Decl::Type(items),
                ..
            }) = model.declarations.get_mut(&d.name)
            else {
                anyhow::bail!("{}: cannot extend {}", d.location, d.name)
            };
            ensure!(
                d.params.is_empty() && d.annotations.is_empty(),
                "{}: extend takes only a name",
                d.location
            );
            if let Decl::Extend(extra) = d.decl {
                items.extend(extra);
            }
        }
        Ok(model)
    }
    fn visit(&mut self, path: &Path) -> Result<()> {
        let path = path
            .canonicalize()
            .with_context(|| format!("loading {}", path.display()))?;
        if self.seen.contains(&path) {
            return Ok(());
        }
        ensure!(
            self.active.len() < 64,
            "import depth exceeds 64 at {}",
            path.display()
        );
        ensure!(
            self.active.insert(path.clone()),
            "import cycle at {}",
            path.display()
        );
        for d in parser::parse(&path, &fs::read_to_string(&path)?)? {
            match d.decl {
                Decl::Import(ref file) => self
                    .visit(&path.parent().unwrap().join(file))
                    .with_context(|| d.location.clone())?,
                Decl::Extend(_) => self.extensions.push(d),
                Decl::Function(item) => self.functions.push(item),
                _ => {
                    ensure!(
                        !self.declarations.contains_key(&d.name),
                        "{}: duplicate declaration {}",
                        d.location,
                        d.name
                    );
                    self.declarations.insert(d.name.clone(), d);
                }
            }
        }
        self.active.remove(&path);
        self.seen.insert(path);
        Ok(())
    }
    pub(super) fn members(&self, d: &Declaration) -> Result<(Vec<Annotation>, Vec<Item>)> {
        let mut out = Expansion::default();
        self.expand(d, &BTreeMap::new(), &mut out)?;
        Ok((out.tags, out.items))
    }
    fn expand(
        &self,
        d: &Declaration,
        bindings: &BTreeMap<String, Ty>,
        out: &mut Expansion,
    ) -> Result<()> {
        ensure!(
            out.stack.len() < 64 && out.stack.insert(d.name.clone()),
            "{}: cyclic or deeply nested spread {}",
            d.location,
            d.name
        );
        out.tags.extend(d.annotations.iter().cloned());
        let (Decl::Type(items) | Decl::Template(items)) = &d.decl else {
            unreachable!()
        };
        for item in items {
            out.steps += 1;
            ensure!(out.steps < 10000, "{}: expansion limit", item.location);
            let mut item = item.clone();
            match &mut item.member {
                Member::Spread(ty) => {
                    let target = self.declarations.get(&ty.name).with_context(|| {
                        format!("{}: unknown template {}", item.location, ty.name)
                    })?;
                    ensure!(
                        matches!(target.decl, Decl::Template(_))
                            && ty.args.len() == target.params.len(),
                        "{}: expected template {} with {} arguments",
                        item.location,
                        target.name,
                        target.params.len()
                    );
                    let args = ty
                        .args
                        .iter()
                        .map(|t| t.substitute(bindings))
                        .collect::<Result<Vec<_>>>()?;
                    let env = target.params.iter().cloned().zip(args).collect();
                    self.expand(target, &env, out)
                        .with_context(|| item.location.clone())?;
                    continue;
                }
                Member::Embed(ty) => *ty = ty.substitute(bindings)?,
                Member::Field(t) => substitute_opt(t, bindings)?,
                Member::Call { params, output, .. } => {
                    for p in params.iter_mut().flatten() {
                        p.ty = p.ty.substitute(bindings)?;
                    }
                    substitute_opt(output, bindings)?;
                }
            }
            ensure!(
                out.names.insert(item.name.clone()),
                "{}: conflicting member {}",
                item.location,
                item.name
            );
            out.items.push(item);
        }
        out.stack.remove(&d.name);
        Ok(())
    }
}
#[derive(Default)]
struct Expansion {
    stack: BTreeSet<String>,
    names: BTreeSet<String>,
    tags: Vec<Annotation>,
    items: Vec<Item>,
    steps: usize,
}

fn substitute_opt(ty: &mut Option<Ty>, bindings: &BTreeMap<String, Ty>) -> Result<()> {
    if let Some(t) = ty {
        *t = t.substitute(bindings)?;
    }
    Ok(())
}
impl Ty {
    fn substitute(&self, bindings: &BTreeMap<String, Ty>) -> Result<Self> {
        // Acyclic template chains can still double their type arguments at each step.
        self.substitute_inner(bindings, 0, &mut 4096)
    }
    fn substitute_inner(
        &self,
        bindings: &BTreeMap<String, Ty>,
        depth: usize,
        budget: &mut usize,
    ) -> Result<Self> {
        ensure!(
            depth < 64 && *budget > 0,
            "expanded type exceeds contract limit"
        );
        *budget -= 1;
        if let Some(arg) = bindings.get(&self.name) {
            ensure!(
                self.args.is_empty(),
                "cannot apply type parameter {}",
                self.name
            );
            let mut arg = arg.substitute_inner(&BTreeMap::new(), depth, budget)?;
            arg.optional |= self.optional;
            return Ok(arg);
        }
        Ok(Self {
            name: self.name.clone(),
            optional: self.optional,
            args: self
                .args
                .iter()
                .map(|t| t.substitute_inner(bindings, depth + 1, budget))
                .collect::<Result<_>>()?,
        })
    }
}
