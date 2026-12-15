use super::*;

impl Reader<'_> {
    pub(super) fn python(&mut self, n: Node<'_>, owner: Option<&str>) {
        let kind = match n.kind() {
            "decorated_definition" => {
                if let Some(d) = field(n, "definition") {
                    self.python(d, owner);
                }
                return;
            }
            "import_statement" => {
                for item in n.children_by_field_name("name", &mut n.walk()) {
                    self.import(field(item, "name").unwrap_or(item));
                }
                return;
            }
            "import_from_statement" => {
                if let Some(module) = field(n, "module_name") {
                    self.import(module);
                }
                return;
            }
            "expression_statement" if owner.is_none() => {
                // __version__ is public Python package metadata despite its leading underscores.
                if let Some(a) = n.named_child(0).filter(|a| a.kind() == "assignment")
                    && let Some(id) = field(a, "left").filter(|i| self.text(*i) == "__version__")
                {
                    let mut version = self.symbol(Kind::Constant, id, true);
                    version.field_type =
                        field(a, "type")
                            .map(|t| self.text(t).to_owned())
                            .or_else(|| {
                                field(a, "right")
                                    .filter(|v| v.kind() == "string")
                                    .map(|_| "str".into())
                            });
                    self.symbols.push(version);
                }
                return;
            }
            "expression_statement" if owner.is_some() => {
                if let Some(a) = n.named_child(0).filter(|a| a.kind() == "assignment")
                    && let Some(id) = field(a, "left").filter(|i| i.kind() == "identifier")
                {
                    let mut f = self.symbol(Kind::Field, id, !self.text(id).starts_with('_'));
                    f.owner = owner.map(str::to_owned);
                    f.field_type = field(a, "type").map(|t| self.text(t).into());
                    self.symbols.push(f);
                }
                return;
            }
            "class_definition" => Kind::Type,
            "function_definition" if owner.is_some() => Kind::Method,
            "function_definition" => Kind::Function,
            _ => return,
        };
        let Some(name) = field(n, "name") else {
            return;
        };
        let mut s = self.declaration(n, kind, name, !self.text(name).starts_with('_'));
        if kind == Kind::Type {
            s.is_class = true;
            if let Some(body) = field(n, "body") {
                for child in children(body) {
                    self.python(child, Some(&s.name));
                }
            }
        } else {
            s.owner = owner.map(str::to_owned);
            let decorators = n
                .parent()
                .filter(|p| p.kind() == "decorated_definition")
                .map(children)
                .unwrap_or_default();
            let decorated = |text: &str| decorators.iter().any(|d| self.text(*d) == text);
            s.overload = [
                "@overload",
                "@typing.overload",
                "@typing_extensions.overload",
            ]
            .iter()
            .any(|tag| decorated(tag));
            s.modifiers.is_static = decorated("@staticmethod");
            self.signature(n, &mut s);
            if owner.is_some() && decorated("@property") {
                s.kind = Kind::Field;
                s.field_type = s.returns.take();
                s.modifiers.getter = true;
                s.parameters.clear();
                s.modifiers.readonly = true;
            } else if owner.is_some() && decorated(&format!("@{}.setter", s.name)) {
                if let Some(f) = self
                    .symbols
                    .iter_mut()
                    .rev()
                    .find(|f| f.owner == s.owner && f.name == s.name && f.modifiers.getter)
                {
                    f.modifiers.readonly = false;
                }
                return;
            }
            if owner.is_some()
                && !s.modifiers.is_static
                && matches!(
                    s.parameters.first().map(|p| p.name.as_str()),
                    Some("self" | "cls")
                )
            {
                s.parameters.remove(0);
            }
        }
        self.symbols.push(s);
    }
}
