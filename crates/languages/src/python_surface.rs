//! Resolve statically visible Python classes after all modules have been parsed.
use super::*;
use mlang_core::EnumValues;
use std::collections::{BTreeMap, BTreeSet};

type Key = (String, String);
#[derive(Default)]
pub(super) struct Index {
    classes: BTreeMap<Key, Class>,
    imports: BTreeMap<String, BTreeMap<String, String>>,
}
#[derive(Default)]
struct Class {
    bases: Vec<(String, Vec<String>)>,
    formals: Vec<String>,
    values: EnumValues,
    members: Vec<Symbol>,
    annotations: BTreeSet<String>,
}

fn module(path: &str) -> String {
    let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
    stem.strip_suffix("/__init__")
        .unwrap_or(stem)
        .replace('/', ".")
}
fn imported(path: &str, target: &str) -> String {
    let tail = target.trim_start_matches('.');
    if tail == target {
        return target.into();
    }
    let mut parts: Vec<_> = path.split('/').collect();
    parts.truncate(parts.len().saturating_sub(target.len() - tail.len()));
    if !tail.is_empty() {
        parts.push(tail)
    }
    parts.join(".")
}
fn unwrap_decorator(node: Node<'_>) -> Node<'_> {
    field(node, "definition").unwrap_or(node)
}

impl Index {
    pub(super) fn record(&mut self, path: &str, root: Node<'_>, r: &mut Reader<'_>) {
        let m = module(path);
        for n in children(root).into_iter().map(unwrap_decorator) {
            if matches!(n.kind(), "import_from_statement" | "import_statement") {
                let prefix = field(n, "module_name")
                    .map(|v| imported(path, r.text(v)))
                    .unwrap_or_default();
                let imports = self.imports.entry(m.clone()).or_default();
                for item in n.children_by_field_name("name", &mut n.walk()) {
                    let name = r.text(field(item, "name").unwrap_or(item));
                    let alias = field(item, "alias").map(|a| r.text(a)).unwrap_or(name);
                    let full = if prefix.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{prefix}.{name}")
                    };
                    imports.insert(alias.into(), full);
                }
                continue;
            }
            if n.kind() != "class_definition" {
                continue;
            }
            let name = r.text(field(n, "name").unwrap()).to_owned();
            let mut class = Class::default();
            for base in field(n, "superclasses").into_iter().flat_map(children) {
                if base.kind() == "keyword_argument" {
                    continue;
                }
                let target = field(base, "value").unwrap_or(base);
                let base_name = r.text(target).to_owned();
                let args: Vec<_> = base
                    .children_by_field_name("subscript", &mut base.walk())
                    .map(|arg| r.text(arg).to_owned())
                    .collect();
                if base_name.rsplit('.').next() == Some("Generic") {
                    class.formals = args;
                } else {
                    class.bases.push((base_name, args))
                }
            }
            if let Some(body) = field(n, "body") {
                for stmt in children(body) {
                    if stmt.kind() != "expression_statement" {
                        continue;
                    }
                    let Some(a) = stmt.named_child(0).filter(|a| a.kind() == "assignment") else {
                        continue;
                    };
                    if let Some(value) = field(a, "right") {
                        enums::append(&mut class.values, r.text(value));
                    } else if let Some(id) = field(a, "left") {
                        class.annotations.insert(r.text(id).into());
                    }
                }
                instance_fields(body, &name, r);
            }
            if let Some(s) = r
                .symbols
                .iter_mut()
                .find(|s| s.kind == Kind::Type && s.name == name)
            {
                if class.formals.is_empty() {
                    class.formals.clone_from(&s.modifiers.generic_parameters)
                } else {
                    s.modifiers.generic_parameters.clone_from(&class.formals)
                }
            }
            self.classes.insert((m.clone(), name), class);
        }
        // The implementation accepts the union of the overloads, not an additional public signature.
        let overloads: BTreeSet<_> = r
            .symbols
            .iter()
            .filter(|s| s.overload)
            .map(|s| (s.owner.clone(), s.name.clone()))
            .collect();
        if !overloads.is_empty() {
            let visible = |s: &Symbol| {
                s.overload
                    || !matches!(s.kind, Kind::Function | Kind::Method)
                    || !overloads.contains(&(s.owner.clone(), s.name.clone()))
            };
            r.symbols.retain(visible);
        }
        for member in &r.symbols {
            if let Some(owner) = &member.owner
                && let Some(class) = self.classes.get_mut(&(m.clone(), owner.clone()))
            {
                class.members.push(member.clone());
            }
        }
    }

    fn qualify(&self, module: &str, base: &str) -> String {
        let (first, rest) = base.split_once('.').unwrap_or((base, ""));
        if let Some(import) = self.imports.get(module).and_then(|m| m.get(first)) {
            if rest.is_empty() {
                import.clone()
            } else {
                format!("{import}.{rest}")
            }
        } else if rest.is_empty() {
            format!("{module}.{base}")
        } else {
            base.into()
        }
    }
    fn parent(&self, full: &str) -> Option<Key> {
        let (module, name) = full.rsplit_once('.')?;
        let key = (module.into(), name.into());
        if self.classes.contains_key(&key) {
            return Some(key);
        }
        // The scan root can be the package directory rather than its parent.
        let (_, relative) = module.split_once('.')?;
        let key = (relative.into(), name.into());
        self.classes.contains_key(&key).then_some(key)
    }
    // C3: a base can precede the remaining bases only if no other parent
    // requires it later. Bound recursion on cyclic or invalid source.
    fn linearize(
        &self,
        key: &Key,
        cache: &mut BTreeMap<Key, Vec<Key>>,
        active: &mut BTreeSet<Key>,
    ) -> Vec<Key> {
        use std::collections::VecDeque;
        if let Some(order) = cache.get(key) {
            return order.clone();
        }
        if active.len() >= 128 || !active.insert(key.clone()) {
            return vec![];
        }
        let parents: VecDeque<_> = self.classes[key]
            .bases
            .iter()
            .filter_map(|(n, _)| self.parent(&self.qualify(&key.0, n)))
            .collect();
        let mut chains: Vec<VecDeque<Key>> = parents
            .iter()
            .map(|k| self.linearize(k, cache, active).into())
            .collect();
        chains.push(parents);
        let mut order = vec![key.clone()];
        while let Some(head) = chains
            .iter()
            .filter_map(|c| c.front())
            .find(|h| !chains.iter().any(|c| c.iter().skip(1).any(|k| k == *h)))
            .cloned()
        {
            for chain in &mut chains {
                if chain.front() == Some(&head) {
                    chain.pop_front();
                }
            }
            if !order.contains(&head) {
                order.push(head);
            }
        }
        active.remove(key);
        cache.insert(key.clone(), order.clone());
        order
    }
    pub(super) fn resolve(&self, files: &mut [Source]) {
        let mut cache = BTreeMap::new();
        for file in files.iter_mut().filter(|f| f.language == Language::Python) {
            let m = module(&file.path);
            let mut inherited = vec![];
            for s in file.symbols.iter_mut().filter(|s| s.kind == Kind::Type) {
                let key = (m.clone(), s.name.clone());
                let Some(class) = self.classes.get(&key) else {
                    continue;
                };
                let order = self.linearize(&key, &mut cache, &mut BTreeSet::new());
                let mut envs = BTreeMap::<Key, BTreeMap<String, String>>::new();
                let mut shadowed = BTreeSet::new();
                let mut annotations = BTreeMap::new();
                for current in order {
                    let base = &self.classes[&current];
                    let bindings = envs.remove(&current).unwrap_or_default();
                    if current != key {
                        for member in &base.members {
                            if (!member.public && member.name != "__init__")
                                || shadowed.contains(&member.name)
                            {
                                continue;
                            }
                            let mut member = member.clone();
                            surface::specialize(&mut member, &bindings);
                            member.owner = Some(s.name.clone());
                            member.line = s.line;
                            member.column = s.column;
                            // A mixin annotation alone cannot shadow a later descriptor.
                            if base.annotations.contains(&member.name) {
                                annotations.entry(member.name.clone()).or_insert(member);
                            } else {
                                inherited.push(member);
                            }
                        }
                    }
                    shadowed.extend(
                        base.members
                            .iter()
                            .filter(|s| current == key || !base.annotations.contains(&s.name))
                            .map(|s| s.name.clone()),
                    );
                    for (target, args) in &base.bases {
                        let full = self.qualify(&current.0, target);
                        if let Some(parent) = self.parent(&full) {
                            let env = self.classes[&parent]
                                .formals
                                .iter()
                                .cloned()
                                .zip(args.iter().map(|a| bindings.get(a).unwrap_or(a).clone()))
                                .collect();
                            envs.entry(parent).or_insert(env);
                        } else if matches!(
                            full.rsplit('.').next(),
                            Some("Enum" | "StrEnum" | "IntEnum")
                        ) {
                            s.enum_values = Some(class.values.clone());
                        }
                    }
                }
                inherited.extend(
                    annotations
                        .into_values()
                        .filter(|f| !shadowed.contains(&f.name)),
                );
            }
            file.symbols.extend(inherited);
            // Enum members are instances of their enclosing enum, not of the
            // primitive type of their assigned value. Resolve after inheritance.
            let enums: BTreeSet<_> = file
                .symbols
                .iter()
                .filter(|s| s.kind == Kind::Type && s.enum_values.is_some())
                .map(|s| s.name.clone())
                .collect();
            for field in &mut file.symbols {
                if field.kind == Kind::Field
                    && field.field_type.is_none()
                    && !field.modifiers.getter
                    && let Some(owner) = &field.owner
                    && enums.contains(owner)
                {
                    field.field_type = Some(owner.clone());
                }
            }
        }
    }
}

// Follow direct self.helper() calls from __init__, not arbitrary methods or nested scopes.
fn instance_fields(body: Node<'_>, owner: &str, r: &mut Reader<'_>) {
    let methods: BTreeMap<_, _> = children(body)
        .into_iter()
        .map(unwrap_decorator)
        .filter(|n| n.kind() == "function_definition")
        .filter_map(|n| Some((r.text(field(n, "name")?).to_owned(), n)))
        .collect();
    let mut pending = vec!["__init__".to_owned()];
    let mut seen = BTreeSet::new();
    let mut fields = BTreeMap::new();
    while let Some(name) = pending.pop() {
        let Some(method) = methods.get(&name) else {
            continue;
        };
        if !seen.insert(name) {
            continue;
        }
        let mut nodes: Vec<_> = field(*method, "body").into_iter().collect();
        while let Some(node) = nodes.pop() {
            if matches!(
                node.kind(),
                "class_definition" | "function_definition" | "lambda"
            ) {
                continue;
            }
            nodes.extend(children(node));
            let target = match node.kind() {
                "assignment" => field(node, "left"),
                "call" => field(node, "function"),
                _ => None,
            };
            let Some(target) = target.filter(|t| t.kind() == "attribute") else {
                continue;
            };
            if !field(target, "object").is_some_and(|o| r.text(o) == "self") {
                continue;
            }
            let Some(id) = field(target, "attribute") else {
                continue;
            };
            if node.kind() == "call" {
                pending.push(r.text(id).to_owned());
                continue;
            }
            if r.text(id).starts_with('_') {
                continue;
            }
            let mut f = r.symbol(Kind::Field, id, true);
            f.owner = Some(owner.into());
            f.field_type = field(node, "type")
                .map(|v| r.text(v).to_owned())
                .or_else(|| {
                    let value = field(node, "right")?;
                    if value.kind() == "identifier" {
                        return r
                            .symbols
                            .iter()
                            .find(|s| {
                                s.owner == f.owner && s.line == method.start_position().row + 1
                            })?
                            .parameters
                            .iter()
                            .find(|p| p.name == r.text(value))?
                            .annotation
                            .clone();
                    }
                    let callee = field(value, "function")?;
                    let text = r.text(callee);
                    text.rsplit('.')
                        .next()?
                        .starts_with(char::is_uppercase)
                        .then(|| text.to_owned())
                });
            if r.symbols
                .iter()
                .any(|s| s.owner == f.owner && s.name == f.name)
            {
                continue;
            }
            fields.entry(f.name.clone()).or_insert(f);
        }
    }
    r.symbols.extend(fields.into_values());
}
