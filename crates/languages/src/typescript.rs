use super::*;

impl Reader<'_> {
    pub(super) fn ts_type_reference(&self, node: Node<'_>) -> Option<String> {
        match node.kind() {
            "type_identifier" => Some(self.text(node).into()),
            "nested_type_identifier" => Some(format!(
                "{}.{}",
                self.text(field(node, "module")?),
                self.text(field(node, "name")?)
            )),
            _ => None,
        }
    }

    pub(super) fn typescript(&mut self, n: Node<'_>, exported: bool) {
        let kind = match n.kind() {
            "import_statement" | "export_statement" => {
                if let Some(module) = field(n, "source") {
                    self.import(module);
                }
                if let Some(decl) = field(n, "declaration") {
                    self.typescript(decl, true);
                }
                return;
            }
            "ambient_declaration" => {
                for c in children(n) {
                    self.typescript(c, exported);
                }
                return;
            }
            "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration" => Kind::Type,
            "function_declaration" | "function_signature" | "generator_function_declaration" => {
                Kind::Function
            }
            "lexical_declaration" | "variable_declaration" => {
                for item in children(n) {
                    if let (Some(name), Some(value)) = (field(item, "name"), field(item, "value"))
                        && matches!(value.kind(), "arrow_function" | "function_expression")
                    {
                        let mut s = self.declaration(value, Kind::Function, name, exported);
                        self.signature(value, &mut s);
                        if let Some(p) = field(value, "parameter") {
                            s.parameters.push(Parameter {
                                name: self.text(p).into(),
                                annotation: None,
                                ..Default::default()
                            });
                        }
                        self.symbols.push(s);
                    } else if token(n, "const")
                        && let Some(name) =
                            field(item, "name").filter(|name| name.kind() == "identifier")
                    {
                        let mut constant = self.symbol(Kind::Constant, name, exported);
                        constant.field_type = field(item, "type")
                            .map(|t| self.text(t).trim_start_matches(':').trim().into())
                            .or_else(|| {
                                field(item, "value")
                                    .filter(|v| v.kind() == "string")
                                    .map(|_| "string".into())
                            });
                        self.symbols.push(constant);
                    }
                }
                return;
            }
            _ => return,
        };
        let Some(name) = field(n, "name") else {
            return;
        };
        let mut s = self.declaration(n, kind, name, exported);
        s.is_class = matches!(n.kind(), "class_declaration" | "abstract_class_declaration");
        if kind == Kind::Function {
            self.signature(n, &mut s);
        } else if let Some(body) =
            field(n, "body").or_else(|| field(n, "value").filter(|v| v.kind() == "object_type"))
        {
            let members = children(body);
            for &m in &members {
                let Some(id) = field(m, "name") else {
                    continue;
                };
                let getter = token(m, "get");
                let kind = match m.kind() {
                    "property_signature" | "public_field_definition" => Kind::Field,
                    "method_definition" | "method_signature" | "abstract_method_signature"
                        if getter =>
                    {
                        Kind::Field
                    }
                    "method_definition" | "method_signature" | "abstract_method_signature"
                        if !token(m, "set") =>
                    {
                        Kind::Method
                    }
                    _ => continue,
                };
                if kind == Kind::Method && self.text(id) == "constructor" {
                    if let Some(args) = field(m, "parameters") {
                        for p in children(args) {
                            if (token(p, "readonly") || token(p, "accessibility_modifier"))
                                && let Some(name) = field(p, "pattern")
                            {
                                self.ts_member(p, name, Kind::Field, &s, false);
                            }
                        }
                    }
                    continue;
                }
                let getter_only = getter
                    && !members.iter().any(|c| {
                        token(*c, "set")
                            && field(*c, "name").is_some_and(|v| self.text(v) == self.text(id))
                    });
                self.ts_member(m, id, kind, &s, getter_only);
            }
        }
        self.symbols.push(s);
    }

    fn ts_member(
        &mut self,
        m: Node<'_>,
        id: Node<'_>,
        kind: Kind,
        owner: &Symbol,
        getter_only: bool,
    ) {
        let public = !self.text(id).starts_with('#')
            && !children(m)
                .iter()
                .any(|c| c.kind() == "accessibility_modifier" && self.text(*c) != "public");
        let mut member = self.declaration(m, kind, id, public);
        member.owner = Some(owner.name.clone());
        member.modifiers.is_static = token(m, "static");
        member.modifiers.optional = token(m, "?");
        member.modifiers.getter = token(m, "get");
        member.modifiers.readonly = token(m, "readonly") || getter_only;
        if kind == Kind::Method {
            self.signature(m, &mut member);
        } else {
            member.field_type = field(m, "type")
                .or_else(|| field(m, "return_type"))
                .map(|t| self.text(t).trim_start_matches(':').trim().into())
                .or_else(|| {
                    let value = field(m, "value")?;
                    if value.kind() != "new_expression" || field(value, "type_arguments").is_some()
                    {
                        return None;
                    }
                    field(value, "constructor").map(|class| self.text(class).to_owned())
                });
        }
        self.symbols.push(member);
    }
}
