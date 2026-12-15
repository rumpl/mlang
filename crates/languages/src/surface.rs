use super::*;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path},
};

type Binding = (String, String);
type Names = BTreeMap<String, Binding>;

struct Base<T> {
    target: T,
    arguments: Vec<String>,
}

fn type_arguments(node: Node<'_>, r: &Reader<'_>) -> Vec<String> {
    field(node, "type_arguments")
        .into_iter()
        .flat_map(children)
        .map(|n| r.text(n).to_owned())
        .collect()
}

// Substitute complete type variables rather than rewriting substrings, property
// names or string literals. A method's own generic parameters shadow the class.
pub(super) fn specialize(member: &mut Symbol, bindings: &BTreeMap<String, String>) {
    for ty in member
        .returns
        .iter_mut()
        .chain(&mut member.field_type)
        .chain(
            member
                .parameters
                .iter_mut()
                .filter_map(|p| p.annotation.as_mut()),
        )
    {
        if !member.modifiers.generic_parameters.contains(ty)
            && let Some(actual) = bindings.get(ty)
        {
            ty.clone_from(actual);
        }
    }
}
#[derive(Default)]
struct Module {
    exports: Names,
    imports: Names,
    namespaces: BTreeMap<String, String>,
    aliases: BTreeMap<String, (usize, usize)>,
    stars: Vec<String>,
    bases: BTreeMap<String, Vec<Base<String>>>,
    locals: BTreeSet<String>,
    references: BTreeMap<(usize, usize), BTreeSet<String>>,
}

#[derive(Default)]
pub struct Project {
    pub(super) rust: BTreeMap<String, rust_surface::File>,
    pub(super) enums: enums::Index,
    pub(super) python: python_surface::Index,
    files: Vec<Source>,
    modules: BTreeMap<String, Module>,
}

impl Module {
    fn references(&mut self, root: Node<'_>, r: &Reader<'_>) {
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if matches!(n.kind(), "statement_block" | "type_annotation") {
                continue;
            }
            stack.extend(children(n));
            let Some(id) = field(n, "name").or_else(|| field(n, "pattern")) else {
                continue;
            };
            let decl = field(n, "value")
                .filter(|v| matches!(v.kind(), "arrow_function" | "function_expression"))
                .unwrap_or(n);
            let pos = id.start_position();
            let mut types: Vec<_> = field(decl, "type")
                .into_iter()
                .chain(field(decl, "return_type"))
                .collect();
            if decl.kind() == "type_alias_declaration" {
                self.aliases
                    .insert(r.text(id).into(), (pos.row + 1, pos.column + 1));
                types.extend(field(decl, "value"));
            }
            if let Some(params) = field(decl, "parameters") {
                types.extend(
                    children(params)
                        .into_iter()
                        .filter_map(|p| field(p, "type")),
                );
            }
            while let Some(t) = types.pop() {
                if let Some(reference) = r.ts_type_reference(t) {
                    self.references
                        .entry((pos.row + 1, pos.column + 1))
                        .or_default()
                        .insert(reference);
                    // A qualified name's final identifier is not a second local reference.
                    continue;
                }
                types.extend(children(t));
            }
        }
    }
    fn read(&mut self, n: Node<'_>, r: &Reader<'_>) {
        let text = |node| r.text(node).trim_matches(['\'', '"']).to_owned();
        match n.kind() {
            "export_statement" | "import_statement" => {
                let source = field(n, "source").map(text).unwrap_or_default();
                if let Some(decl) = field(n, "declaration") {
                    if token(n, "default")
                        && let Some(id) = field(decl, "name")
                    {
                        self.exports.remove(&text(id));
                        self.exports
                            .insert("default".into(), (String::new(), text(id)));
                    }
                    self.read(decl, r);
                    return;
                }
                if token(n, "*") {
                    self.stars.push(source.clone());
                }
                if let Some(id) = field(n, "value").filter(|v| v.kind() == "identifier") {
                    self.exports
                        .insert("default".into(), (String::new(), text(id)));
                }
                let mut stack = children(n);
                while let Some(item) = stack.pop() {
                    match item.kind() {
                        "export_clause" | "import_clause" | "named_imports" => {
                            stack.extend(children(item))
                        }
                        "namespace_import" => {
                            if let Some(alias) = children(item)
                                .into_iter()
                                .find(|n| n.kind() == "identifier")
                            {
                                self.namespaces.insert(text(alias), source.clone());
                            }
                        }
                        "identifier" if n.kind() == "import_statement" => {
                            self.imports
                                .insert(text(item), (source.clone(), "default".into()));
                        }
                        "import_specifier" | "export_specifier" => {
                            let Some(id) = field(item, "name") else {
                                continue;
                            };
                            let alias = field(item, "alias").unwrap_or(id);
                            let bindings = if item.kind() == "import_specifier" {
                                &mut self.imports
                            } else {
                                &mut self.exports
                            };
                            bindings.insert(text(alias), (source.clone(), text(id)));
                        }
                        _ => {}
                    }
                }
            }
            "ambient_declaration" => {
                for child in children(n) {
                    self.read(child, r);
                }
            }
            "interface_declaration" | "class_declaration" | "abstract_class_declaration" => {
                let Some(name) = field(n, "name") else {
                    return;
                };
                let mut bases = Vec::new();
                for c in children(n) {
                    match c.kind() {
                        "extends_type_clause" => {
                            for t in c.children_by_field_name("type", &mut c.walk()) {
                                let base = if t.kind() == "generic_type" {
                                    field(t, "name").unwrap_or(t)
                                } else {
                                    t
                                };
                                bases.push(Base {
                                    target: r.ts_type_reference(base).unwrap_or_else(|| text(base)),
                                    arguments: type_arguments(t, r),
                                });
                            }
                        }
                        "class_heritage" => {
                            for clause in children(c) {
                                if let Some(t) = field(clause, "value") {
                                    bases.push(Base {
                                        target: text(t),
                                        arguments: type_arguments(clause, r),
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.bases.insert(text(name), bases);
            }
            _ => {}
        }
    }
}

fn relative(path: &str, source: &str) -> String {
    if !source.starts_with('.') {
        return String::new();
    }
    let mut parts = Vec::new();
    let joined = Path::new(path)
        .parent()
        .unwrap_or(Path::new(""))
        .join(source);
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(v) => parts.push(v.to_string_lossy()),
            _ => {}
        }
    }
    parts.join("/")
}

impl Project {
    pub fn add(&mut self, path: String, language: Language, code: &str) -> Result<()> {
        let file = parse_module(path, language, code, self)?;
        self.files.push(file);
        Ok(())
    }
    pub(super) fn record(&mut self, path: &str, root: Node<'_>, r: &Reader<'_>) {
        let mut module = Module::default();
        module.references(root, r);
        for s in &r.symbols {
            if matches!(s.kind, Kind::Type | Kind::Function | Kind::Constant) {
                module.locals.insert(s.name.clone());
                if s.public {
                    module
                        .exports
                        .insert(s.name.clone(), (String::new(), s.name.clone()));
                }
            }
        }
        for n in children(root) {
            module.read(n, r);
        }
        self.modules.insert(path.into(), module);
    }

    fn find(&self, path: &str) -> Option<String> {
        let path = path.trim_start_matches("./");
        let stem = path
            .strip_suffix(".js")
            .or_else(|| path.strip_suffix(".mjs"))
            .unwrap_or(path);
        [
            path.to_string(),
            format!("{stem}.ts"),
            format!("{stem}.d.ts"),
            format!("{stem}/index.ts"),
            format!("{stem}/index.d.ts"),
        ]
        .into_iter()
        .find(|p| self.modules.contains_key(p))
    }
    fn entries(&self, root: Option<&Path>, explicit: &[String]) -> Result<Vec<String>> {
        if !explicit.is_empty() {
            return explicit
                .iter()
                .map(|p| {
                    self.find(p)
                        .with_context(|| format!("TypeScript entry point not scanned: {p}"))
                })
                .collect();
        }
        let Some(root) = root else {
            return Ok(self.modules.keys().cloned().collect());
        };
        let manifest = root.join("package.json");
        if manifest.is_file() {
            let package: Value = serde_json::from_str(&fs::read_to_string(&manifest)?)
                .with_context(|| format!("invalid {}", manifest.display()))?;
            let mut paths = Vec::new();
            if let Some(exports) = package.get("exports") {
                collect_paths(exports, &mut paths);
            } else {
                for k in ["source", "types", "typings", "module", "main"] {
                    collect_paths(&package[k], &mut paths);
                }
            }
            let mut entries = BTreeSet::new();
            for path in &paths {
                let p = path.trim_start_matches("./");
                let source = p
                    .strip_prefix("dist/")
                    .or_else(|| p.strip_prefix("lib/"))
                    .map(|s| format!("src/{}", s.replace(".d.ts", ".ts")));
                if let Some(found) = source.and_then(|s| self.find(&s)).or_else(|| self.find(p)) {
                    entries.insert(found);
                }
            }
            if !entries.is_empty() {
                return Ok(entries.into_iter().collect());
            }
            if !paths.is_empty()
                && self.find("src/index.ts").is_none()
                && self.find("index.ts").is_none()
            {
                bail!("cannot resolve package entry points; set scan.typescript_entrypoints");
            }
        }
        Ok(self
            .find("src/index.ts")
            .or_else(|| self.find("index.ts"))
            .map_or_else(|| self.modules.keys().cloned().collect(), |p| vec![p]))
    }

    fn binding(&self, path: &str, name: &str, table: &BTreeMap<String, Names>) -> Option<Binding> {
        let m = &self.modules[path];
        if let Some((namespace, member)) = name.split_once('.') {
            let source = m.namespaces.get(namespace)?;
            let target = self.find(&relative(path, source))?;
            return table.get(&target)?.get(member).cloned();
        }
        if m.locals.contains(name) {
            return Some((path.into(), name.into()));
        }
        let (source, key) = m.imports.get(name)?;
        let target = self.find(&relative(path, source))?;
        table.get(&target)?.get(key).cloned()
    }

    fn referenced_paths(
        &self,
        path: &str,
        names: &BTreeSet<String>,
        table: &BTreeMap<String, Names>,
    ) -> Vec<String> {
        let mut pending: Vec<_> = names
            .iter()
            .filter_map(|name| self.binding(path, name, table))
            .collect();
        let mut visited = BTreeSet::new();
        let mut paths = BTreeSet::new();
        while let Some(binding) = pending.pop() {
            if !visited.insert(binding.clone()) {
                continue;
            }
            let (source, name) = binding;
            let module = &self.modules[&source];
            if let Some(references) = module
                .aliases
                .get(&name)
                .and_then(|pos| module.references.get(pos))
            {
                pending.extend(
                    references
                        .iter()
                        .filter_map(|next| self.binding(&source, next, table)),
                );
            }
            paths.insert(source);
        }
        paths.into_iter().collect()
    }

    fn exports(&self) -> BTreeMap<String, Names> {
        let mut table: BTreeMap<String, Names> = BTreeMap::new();
        // Resolve chained barrels to a fixed point, including cyclic star exports.
        loop {
            let mut changed = false;
            for (path, m) in &self.modules {
                let mut next = Names::new();
                for source in &m.stars {
                    if let Some(target) = self.find(&relative(path, source))
                        && let Some(names) = table.get(&target)
                    {
                        for (name, binding) in names {
                            if name != "default" && !m.exports.contains_key(name) {
                                next.insert(name.clone(), binding.clone());
                            }
                        }
                    }
                }
                for (alias, (source, name)) in &m.exports {
                    let found = if source.is_empty() {
                        self.binding(path, name, &table)
                    } else {
                        self.find(&relative(path, source))
                            .and_then(|p| table.get(&p)?.get(name).cloned())
                    };
                    if let Some(b) = found {
                        next.insert(alias.clone(), b);
                    }
                }
                let out = table.entry(path.clone()).or_default();
                for (name, binding) in next {
                    if let std::collections::btree_map::Entry::Vacant(e) = out.entry(name) {
                        e.insert(binding);
                        changed = true;
                    }
                }
            }
            if !changed {
                return table;
            }
        }
    }

    pub fn finish(mut self, root: Option<&Path>, explicit: &[String]) -> Result<Vec<Source>> {
        rust_surface::resolve(&mut self.files, &self.rust);
        self.enums.resolve_go(&mut self.files);
        self.python.resolve(&mut self.files);
        if self.modules.is_empty() {
            return Ok(self.files);
        }
        let entries = self.entries(root, explicit)?;
        let table = self.exports();
        let resolved = self
            .enums
            .resolve_ts(|path, name| self.binding(path, name, &table));
        for file in &mut self.files {
            if file.language == Language::Typescript {
                for s in &mut file.symbols {
                    if s.kind == Kind::Type {
                        s.enum_values = resolved.get(&(file.path.clone(), s.name.clone())).cloned();
                    }
                }
            }
        }
        let mut exposed: BTreeMap<Binding, BTreeSet<String>> = BTreeMap::new();
        for entry in entries {
            for (alias, binding) in &table[&entry] {
                let name = if alias == "default" {
                    &binding.1
                } else {
                    alias
                };
                exposed
                    .entry(binding.clone())
                    .or_default()
                    .insert(name.clone());
            }
        }
        let mut references = BTreeMap::new();
        for (path, module) in &self.modules {
            for (pos, names) in &module.references {
                references.insert(
                    (path.clone(), *pos),
                    self.referenced_paths(path, names, &table),
                );
            }
        }
        for file in &mut self.files {
            if file.language == Language::Typescript {
                for s in &mut file.symbols {
                    if let Some(paths) = references.get(&(file.path.clone(), (s.line, s.column))) {
                        s.referenced_paths.clone_from(paths);
                    }
                }
            }
        }
        let mut members: BTreeMap<Binding, Vec<Symbol>> = BTreeMap::new();
        let mut formals = BTreeMap::new();
        for file in &self.files {
            if file.language != Language::Typescript {
                continue;
            }
            for s in &file.symbols {
                if s.kind == Kind::Type {
                    formals.insert(
                        (file.path.clone(), s.name.clone()),
                        s.modifiers.generic_parameters.clone(),
                    );
                }
                if let Some(owner) = &s.owner {
                    members
                        .entry((file.path.clone(), owner.clone()))
                        .or_default()
                        .push(s.clone());
                }
            }
        }
        let mut parents: BTreeMap<Binding, Vec<Base<Binding>>> = BTreeMap::new();
        for (path, m) in &self.modules {
            for (name, bases) in &m.bases {
                parents.insert(
                    (path.clone(), name.clone()),
                    bases
                        .iter()
                        .filter_map(|base| {
                            Some(Base {
                                target: self.binding(path, &base.target, &table)?,
                                arguments: base.arguments.clone(),
                            })
                        })
                        .collect(),
                );
            }
        }
        for file in &mut self.files {
            if file.language != Language::Typescript {
                continue;
            }
            for mut s in std::mem::take(&mut file.symbols) {
                if s.kind == Kind::Import {
                    file.symbols.push(s);
                    continue;
                }
                let key = (
                    file.path.clone(),
                    s.owner.as_ref().unwrap_or(&s.name).clone(),
                );
                let Some(aliases) = exposed.get(&key) else {
                    s.public = false;
                    file.symbols.push(s);
                    continue;
                };
                for alias in aliases {
                    let mut item = s.clone();
                    if item.owner.is_some() {
                        item.owner = Some(alias.clone());
                    } else {
                        item.name = alias.clone();
                        item.public = true;
                    }
                    if item.kind == Kind::Type {
                        let mut visited = BTreeSet::new();
                        let mut queue =
                            std::collections::VecDeque::from([(key.clone(), BTreeMap::new())]);
                        let mut shadowed = BTreeSet::new();
                        while let Some((base, bindings)) = queue.pop_front() {
                            if !visited.insert(base.clone()) {
                                continue;
                            }
                            let direct = members.get(&base).into_iter().flatten();
                            for member in direct.clone() {
                                if base != key
                                    && member.public
                                    && !shadowed.contains(&(
                                        member.name.clone(),
                                        member.modifiers.is_static,
                                    ))
                                {
                                    let mut inherited = member.clone();
                                    specialize(&mut inherited, &bindings);
                                    inherited.owner = Some(alias.clone());
                                    inherited.line = item.line;
                                    inherited.column = item.column;
                                    file.symbols.push(inherited);
                                }
                            }
                            shadowed
                                .extend(direct.map(|m| (m.name.clone(), m.modifiers.is_static)));
                            for parent in parents.get(&base).into_iter().flatten() {
                                let actual = parent
                                    .arguments
                                    .iter()
                                    .map(|arg| bindings.get(arg).unwrap_or(arg).clone());
                                let env = formals
                                    .get(&parent.target)
                                    .into_iter()
                                    .flatten()
                                    .cloned()
                                    .zip(actual)
                                    .collect();
                                queue.push_back((parent.target.clone(), env));
                            }
                        }
                    }
                    file.symbols.push(item);
                }
            }
        }
        Ok(self.files)
    }
}

fn collect_paths(value: &Value, paths: &mut Vec<String>) {
    match value {
        Value::String(s) if !s.ends_with(".json") => paths.push(s.clone()),
        Value::Array(values) => {
            for v in values {
                collect_paths(v, paths);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                collect_paths(v, paths);
            }
        }
        _ => {}
    }
}
