use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

type Module = Vec<String>;
#[derive(Default)]
pub(super) struct File {
    scope: Module,
    aliases: BTreeMap<usize, (String, Vec<String>)>,
    blanket: BTreeMap<usize, Vec<String>>,
    modules: Vec<(Module, bool, bool)>,
    items: BTreeMap<usize, (Module, Option<String>)>,
    uses: Vec<(Module, String, Option<String>, bool)>,
}
impl File {
    pub fn alias(&mut self, index: usize, base: String, args: Vec<String>) {
        self.aliases.insert(index, (base, args));
    }
    pub fn blanket(&mut self, range: std::ops::Range<usize>, params: Vec<String>) {
        for i in range {
            self.blanket.insert(i, params.clone());
        }
    }
    pub fn enter(&mut self, name: String, public: bool, inline: bool) {
        self.scope.push(name);
        self.modules.push((self.scope.clone(), public, inline));
    }
    pub fn leave(&mut self) {
        self.scope.pop();
    }
    pub fn record(&mut self, range: std::ops::Range<usize>, target: Option<String>) {
        for i in range {
            self.items.insert(i, (self.scope.clone(), target.clone()));
        }
    }
    pub fn use_path(&mut self, path: &str, alias: Option<String>, public: bool) {
        self.uses
            .push((self.scope.clone(), path.replace(' ', ""), alias, public));
    }
}
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Module(Module),
    Item(String, usize),
}
#[derive(Clone)]
struct Binding {
    target: Target,
    public: bool,
}
type Names = BTreeMap<String, Binding>;
#[derive(Default)]
struct Graph {
    scopes: BTreeMap<Module, Names>,
    files: BTreeMap<String, Module>,
}
fn join(base: &[String], local: &[String]) -> Module {
    base.iter().chain(local).cloned().collect()
}
impl Graph {
    fn modules(&mut self, path: &str, base: Module, dir: &Path, files: &BTreeMap<String, File>) {
        let Some(file) = files.get(path) else {
            return;
        };
        if self.files.contains_key(path) {
            return;
        }
        self.files.insert(path.into(), base.clone());
        for (local, public, inline) in &file.modules {
            let mut parent = join(&base, local);
            let child = parent.clone();
            let name = parent.pop().unwrap();
            self.scopes.entry(parent).or_default().insert(
                name,
                Binding {
                    target: Target::Module(child.clone()),
                    public: *public,
                },
            );
            if !inline {
                let folder = local.iter().fold(dir.to_owned(), |p, s| p.join(s));
                for candidate in [folder.with_extension("rs"), folder.join("mod.rs")] {
                    self.modules(&candidate.to_string_lossy(), child.clone(), &folder, files);
                }
            }
        }
    }
    fn lookup(&self, scope: &Module, path: &str) -> Option<Binding> {
        let mut module = scope.clone();
        let mut parts = path.trim_start_matches("::").split("::").peekable();
        if parts.peek() == Some(&"crate") {
            module.clear();
            parts.next();
        } else if parts.peek() == Some(&"self") {
            parts.next();
        } else {
            while parts.peek() == Some(&"super") {
                module.pop()?;
                parts.next();
            }
        }
        while let Some(name) = parts.next() {
            let entry = self.scopes.get(&module)?.get(name)?;
            if parts.peek().is_none() {
                return Some(entry.clone());
            }
            let Target::Module(next) = &entry.target else {
                return None;
            };
            module = next.clone();
        }
        Some(Binding {
            target: Target::Module(module),
            public: true,
        })
    }
    fn bindings(&mut self, sources: &[Source], files: &BTreeMap<String, File>) {
        let mut uses = vec![];
        for src in sources.iter().filter(|s| s.language == Language::Rust) {
            let Some(base) = self.files.get(&src.path) else {
                continue;
            };
            let file = &files[&src.path];
            for (i, (local, _)) in &file.items {
                let s = &src.symbols[*i];
                if matches!(s.kind, Kind::Type | Kind::Function) {
                    self.scopes.entry(join(base, local)).or_default().insert(
                        s.name.clone(),
                        Binding {
                            target: Target::Item(src.path.clone(), *i),
                            public: s.public,
                        },
                    );
                }
            }
            for (local, path, alias, public) in &file.uses {
                uses.push((join(base, local), path, alias, *public));
            }
        }
        loop {
            let mut changed = false;
            for (scope, path, alias, public) in &uses {
                let mut additions = Names::new();
                if let Some(prefix) = path.strip_suffix("::*") {
                    if let Some(Binding {
                        target: Target::Module(m),
                        ..
                    }) = self.lookup(scope, prefix)
                        && let Some(names) = self.scopes.get(&m)
                    {
                        for (key, b) in names.iter().filter(|(_, b)| b.public) {
                            additions.insert(
                                key.clone(),
                                Binding {
                                    target: b.target.clone(),
                                    public: *public,
                                },
                            );
                        }
                    }
                } else if let Some(binding) = self.lookup(scope, path)
                    && (!*public || binding.public)
                {
                    let key = (*alias)
                        .clone()
                        .unwrap_or_else(|| path.rsplit("::").next().unwrap().into());
                    if key != "_" {
                        additions.insert(
                            key,
                            Binding {
                                target: binding.target,
                                public: *public,
                            },
                        );
                    }
                }
                let names = self.scopes.entry(scope.clone()).or_default();
                for (key, value) in additions {
                    if let std::collections::btree_map::Entry::Vacant(e) = names.entry(key) {
                        e.insert(value);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }
    fn project(&self, sources: &mut [Source], files: &BTreeMap<String, File>) {
        let mut exported: BTreeMap<Target, BTreeSet<String>> = BTreeMap::new();
        let mut pending = vec![vec![]];
        let mut seen = BTreeSet::new();
        while let Some(m) = pending.pop() {
            if !seen.insert(m.clone()) {
                continue;
            }
            for (name, b) in self
                .scopes
                .get(&m)
                .into_iter()
                .flatten()
                .filter(|(_, b)| b.public)
            {
                match &b.target {
                    Target::Module(inner) => pending.push(inner.clone()),
                    Target::Item(..) => {
                        exported
                            .entry(b.target.clone())
                            .or_default()
                            .insert(name.clone());
                    }
                }
            }
        }
        // Resolve public aliases in their declaring module before projecting methods.
        let mut aliases: BTreeMap<Target, Vec<(&String, &Vec<String>)>> = BTreeMap::new();
        for (path, base) in &self.files {
            let file = &files[path];
            for (&i, (path_name, args)) in &file.aliases {
                if let Some(names) = exported.get(&Target::Item(path.clone(), i))
                    && let Some(binding) = self.lookup(&join(base, &file.items[&i].0), path_name)
                {
                    aliases
                        .entry(binding.target)
                        .or_default()
                        .extend(names.iter().map(|name| (name, args)));
                }
            }
        }
        for src in sources.iter_mut().filter(|s| s.language == Language::Rust) {
            let Some(base) = self.files.get(&src.path) else {
                continue;
            };
            let info = &files[&src.path];
            for (i, mut s) in std::mem::take(&mut src.symbols).into_iter().enumerate() {
                if !s.public {
                    src.symbols.push(s);
                    continue;
                }
                let (local, explicit) = &info.items[&i];
                let target = if let Some(owner) = s.owner.as_deref() {
                    let path = explicit
                        .as_deref()
                        .unwrap_or(owner)
                        .split('<')
                        .next()
                        .unwrap()
                        .trim();
                    self.lookup(&join(base, local), path).map(|b| b.target)
                } else {
                    Some(Target::Item(src.path.clone(), i))
                };
                if let Some(params) = info.blanket.get(&i)
                    && let Some(instances) = target.as_ref().and_then(|t| aliases.get(t))
                {
                    for (owner, args) in instances {
                        if params.len() != args.len() {
                            continue;
                        }
                        let mut method = s.clone();
                        method.owner = Some((*owner).clone());
                        for ty in method.returns.iter_mut().chain(
                            method
                                .parameters
                                .iter_mut()
                                .filter_map(|p| p.annotation.as_mut()),
                        ) {
                            if let Some(pos) = params.iter().position(|p| p == ty) {
                                *ty = args[pos].clone();
                            }
                        }
                        src.symbols.push(method);
                    }
                }
                if let Some(aliases) = target.and_then(|t| exported.get(&t)) {
                    for alias in aliases {
                        let mut item = s.clone();
                        if item.owner.is_some() {
                            item.owner = Some(alias.clone());
                        } else {
                            item.name = alias.clone();
                        }
                        src.symbols.push(item);
                    }
                } else {
                    s.public = false;
                    src.symbols.push(s);
                }
            }
        }
    }
}

pub(super) fn resolve(sources: &mut [Source], files: &BTreeMap<String, File>) {
    let mut reachable = BTreeSet::new();
    for path in files
        .keys()
        .filter(|p| Path::new(p).file_name().is_some_and(|n| n == "lib.rs"))
    {
        let dir = Path::new(path).parent().unwrap();
        if reachable.contains(path) {
            continue;
        }
        let mut graph = Graph::default();
        graph.modules(path, vec![], dir, files);
        graph.bindings(sources, files);
        graph.project(sources, files);
        reachable.extend(graph.files.into_keys());
    }
    if reachable.is_empty() {
        return;
    }
    for src in sources
        .iter_mut()
        .filter(|s| s.language == Language::Rust && !reachable.contains(&s.path))
    {
        for s in &mut src.symbols {
            s.public = false;
        }
    }
}
