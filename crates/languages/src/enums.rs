use super::*;
use mlang_core::EnumValues;
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::LazyLock,
};

type Key = (String, String);
#[derive(Default)]
struct Union {
    values: EnumValues,
    aliases: Vec<String>,
}
#[derive(Default)]
pub(super) struct Index {
    go: BTreeMap<Key, EnumValues>,
    go_packages: BTreeMap<String, String>,
    ts: BTreeMap<Key, Union>,
}
fn literal(s: &str) -> Option<String> {
    if s.starts_with('"') {
        return serde_json::from_str(s).ok();
    }
    for quote in ['\'', '`'] {
        if let Some(v) = s.strip_prefix(quote).and_then(|s| s.strip_suffix(quote))
            && !v.contains(quote)
            && !v.contains("${")
        {
            return Some(v.replace("\\'", "'"));
        }
    }
    s.parse::<i64>().ok().map(|v| v.to_string())
}
pub(super) fn append(values: &mut EnumValues, s: &str) {
    if let Some(v) = literal(s) {
        values.values.insert(v);
    } else {
        values.unresolved = true;
    }
}
fn directory(path: &str) -> String {
    Path::new(path)
        .parent()
        .unwrap_or(Path::new(""))
        .to_string_lossy()
        .into_owned()
}
impl Index {
    pub fn record(&mut self, language: Language, path: &str, root: Node<'_>, r: &mut Reader<'_>) {
        let package = if language == Language::Go {
            let name = children(root)
                .into_iter()
                .find(|n| n.kind() == "package_clause")
                .map(|n| r.text(n))
                .unwrap_or("");
            let key = format!("{}:{name}", directory(path));
            self.go_packages.insert(path.into(), key.clone());
            key
        } else {
            String::new()
        };
        for item in children(root) {
            match language {
                Language::Go if item.kind() == "const_declaration" => {
                    let mut previous = None;
                    for spec in children(item)
                        .into_iter()
                        .filter(|c| c.kind() == "const_spec")
                    {
                        if field(spec, "value").is_some() {
                            previous = field(spec, "type").map(|t| r.text(t).to_owned());
                        }
                        // A Go const spec without an initializer repeats the preceding
                        // expression list and its explicit type (including iota groups).
                        let values = field(spec, "value").map(children).unwrap_or_default();
                        for (i, id) in spec
                            .children_by_field_name("name", &mut spec.walk())
                            .filter(|n| n.kind() == "identifier")
                            .enumerate()
                        {
                            let mut constant = r.symbol(
                                Kind::Constant,
                                id,
                                r.text(id).starts_with(char::is_uppercase),
                            );
                            constant.field_type = previous.clone().or_else(|| {
                                values
                                    .get(i)
                                    .filter(|v| {
                                        matches!(
                                            v.kind(),
                                            "interpreted_string_literal" | "raw_string_literal"
                                        )
                                    })
                                    .map(|_| "string".into())
                            });
                            r.symbols.push(constant);
                        }
                        if let Some(list) = field(spec, "value") {
                            for v in children(list) {
                                let conversion = field(v, "function").or_else(|| field(v, "type"));
                                let Some(name) = previous
                                    .clone()
                                    .or_else(|| conversion.map(|n| r.text(n).to_owned()))
                                else {
                                    continue;
                                };
                                let values =
                                    self.go.entry((package.clone(), name.clone())).or_default();
                                let arg = field(v, "arguments")
                                    .filter(|n| n.named_child_count() == 1)
                                    .and_then(|n| n.named_child(0))
                                    .or_else(|| field(v, "operand"));
                                if conversion.is_some_and(|n| r.text(n) == name)
                                    && let Some(arg) = arg
                                {
                                    append(values, r.text(arg));
                                } else {
                                    append(values, r.text(v));
                                }
                            }
                        }
                    }
                }
                Language::Python => python(r, item),
                Language::Typescript => {
                    let decl = field(item, "declaration").unwrap_or(item);
                    let Some(name) = field(decl, "name") else {
                        continue;
                    };
                    let mut union = Union::default();
                    match decl.kind() {
                        "type_alias_declaration" => {
                            let Some(value) = field(decl, "value") else {
                                continue;
                            };
                            if value.kind() == "object_type" {
                                continue;
                            }
                            let mut nodes = vec![value];
                            while let Some(t) = nodes.pop() {
                                match t.kind() {
                                    "union_type" | "parenthesized_type" => {
                                        nodes.extend(children(t))
                                    }
                                    "literal_type" => append(&mut union.values, r.text(t)),
                                    // An open string arm admits future values without naming
                                    // any. The literal arms still have to cover required_values.
                                    "intersection_type"
                                        if r.text(t).split_whitespace().collect::<String>()
                                            == "string&{}" => {}
                                    _ => {
                                        if let Some(reference) = r.ts_type_reference(t) {
                                            union.aliases.push(reference);
                                        } else {
                                            union.values.unresolved = true;
                                        }
                                    }
                                }
                            }
                        }
                        "enum_declaration" => {
                            if let Some(body) = field(decl, "body") {
                                for member in children(body) {
                                    if let Some(v) = field(member, "value") {
                                        append(&mut union.values, r.text(v));
                                    } else {
                                        union.values.unresolved = true;
                                    }
                                }
                            }
                        }
                        _ => continue,
                    }
                    self.ts.insert((path.into(), r.text(name).into()), union);
                }
                _ => {}
            }
        }
    }
    pub fn resolve_go(&self, files: &mut [Source]) {
        for file in files.iter_mut().filter(|f| f.language == Language::Go) {
            for s in &mut file.symbols {
                if s.kind == Kind::Type {
                    s.enum_values = self
                        .go
                        .get(&(self.go_packages[&file.path].clone(), s.name.clone()))
                        .cloned();
                }
            }
        }
    }
    pub fn resolve_ts(
        &self,
        binding: impl Fn(&str, &str) -> Option<Key>,
    ) -> BTreeMap<Key, EnumValues> {
        let mut out = BTreeMap::new();
        for start in self.ts.keys() {
            let mut seen = BTreeSet::new();
            let mut active = BTreeSet::new();
            let mut queue = vec![(start.clone(), false)];
            let mut result = EnumValues::default();
            while let Some((key, leaving)) = queue.pop() {
                if leaving {
                    active.remove(&key);
                    continue;
                }
                if active.contains(&key) {
                    result.unresolved = true;
                    continue;
                }
                if !seen.insert(key.clone()) {
                    continue;
                }
                let Some(union) = self.ts.get(&key) else {
                    result.unresolved = true;
                    continue;
                };
                active.insert(key.clone());
                queue.push((key.clone(), true));
                result.values.extend(union.values.values.iter().cloned());
                result.unresolved |= union.values.unresolved;
                for name in &union.aliases {
                    if let Some(next) = binding(&key.0, name) {
                        queue.push((next, false));
                    } else {
                        result.unresolved = true;
                    }
                }
            }
            result.unresolved |= result.values.is_empty();
            out.insert(start.clone(), result);
        }
        out
    }
}
fn python(r: &mut Reader<'_>, node: Node<'_>) {
    let n = if node.kind() == "decorated_definition" {
        field(node, "definition").unwrap_or(node)
    } else if node.kind() == "expression_statement" {
        node.named_child(0).unwrap_or(node)
    } else {
        node
    };
    let mut values = EnumValues::default();
    if matches!(n.kind(), "assignment" | "type_alias_statement")
        && let (Some(name), Some(value)) = (field(n, "left"), field(n, "right"))
    {
        let mut sub = value;
        while sub.kind() == "type" && sub.named_child_count() == 1 {
            sub = sub.named_child(0).unwrap();
        }
        if !r
            .text(sub)
            .split('[')
            .next()
            .is_some_and(|v| matches!(v.rsplit('.').next(), Some("Literal")))
        {
            return;
        }
        let mut args: Vec<_> = sub
            .children_by_field_name("subscript", &mut sub.walk())
            .collect();
        if args.is_empty()
            && let Some(list) = children(sub)
                .into_iter()
                .find(|c| c.kind() == "type_parameter")
        {
            args = children(list);
        }
        for arg in args {
            append(&mut values, r.text(arg));
        }
        values.unresolved |= values.values.is_empty();
        let mut symbol = r.symbol(Kind::Enum, name, !r.text(name).starts_with('_'));
        symbol.enum_values = Some(values);
        r.symbols.push(symbol);
    }
}

static SERDE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\b(rename_all|rename)\s*(?:\(\s*serialize\s*)?=\s*"([^"]*)""#).unwrap()
});
fn serde_skip(r: &Reader<'_>, node: Node<'_>) -> bool {
    static SKIP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[(,]\s*(skip|skip_serializing)\s*[,)]").unwrap());
    let mut prev = node.prev_named_sibling();
    while let Some(a) = prev {
        if !a.is_extra() && a.kind() != "attribute_item" {
            break;
        }
        if a.kind() == "attribute_item" && r.text(a).contains("serde") && SKIP.is_match(r.text(a)) {
            return true;
        }
        prev = a.prev_named_sibling();
    }
    false
}
fn serde_name(r: &Reader<'_>, node: Node<'_>, key: &str) -> Option<String> {
    let mut prev = node.prev_named_sibling();
    while let Some(attr) = prev {
        if !attr.is_extra() && attr.kind() != "attribute_item" {
            break;
        }
        if attr.kind() == "attribute_item" && r.text(attr).contains("serde") {
            for cap in SERDE.captures_iter(r.text(attr)) {
                if &cap[1] == key {
                    return Some(cap[2].into());
                }
            }
        }
        prev = attr.prev_named_sibling();
    }
    None
}
pub(super) fn rust_values(r: &Reader<'_>, item: Node<'_>) -> EnumValues {
    let mut result = EnumValues::default();
    let casing = serde_name(r, item, "rename_all");
    if let Some(body) = field(item, "body") {
        for variant in children(body)
            .into_iter()
            .filter(|c| c.kind() == "enum_variant")
        {
            let Some(name) = field(variant, "name") else {
                continue;
            };
            if serde_skip(r, variant) {
                continue;
            }
            let raw = r.text(name).trim_start_matches("r#");
            let serialized = if let Some(name) = serde_name(r, variant, "rename") {
                name
            } else {
                match casing.as_deref() {
                    None | Some("PascalCase") => raw.to_owned(),
                    Some("lowercase") => raw.to_ascii_lowercase(),
                    Some("UPPERCASE") => raw.to_ascii_uppercase(),
                    Some("camelCase") => {
                        let mut s = raw.to_owned();
                        if let Some(first) = s.get_mut(0..1) {
                            first.make_ascii_lowercase();
                        }
                        s
                    }
                    Some(
                        mode @ ("snake_case"
                        | "SCREAMING_SNAKE_CASE"
                        | "kebab-case"
                        | "SCREAMING-KEBAB-CASE"),
                    ) => {
                        let mut s = String::new();
                        for c in raw.chars() {
                            if c.is_uppercase() && !s.is_empty() {
                                s.push(if mode.contains('-') { '-' } else { '_' });
                            }
                            s.push(c.to_ascii_lowercase());
                        }
                        if mode.starts_with("SCREAMING") {
                            s.make_ascii_uppercase();
                        }
                        s
                    }
                    _ => {
                        result.unresolved = true;
                        continue;
                    }
                }
            };
            result.values.insert(serialized);
        }
    }
    result
}
