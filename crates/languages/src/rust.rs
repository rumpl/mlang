use super::*;

impl Reader<'_> {
    fn rust_public(&self, item: Node<'_>) -> bool {
        item.named_child(0)
            .is_some_and(|v| v.kind() == "visibility_modifier" && self.text(v) == "pub")
    }

    pub(super) fn rust(&mut self, item: Node<'_>) {
        let name = field(item, "name");
        let public = self.rust_public(item);
        let start = self.symbols.len();
        match item.kind() {
            "struct_item" | "enum_item" | "union_item" | "type_item" | "trait_item" => {
                if let Some(name) = name {
                    if item.kind() == "type_item"
                        && let Some(target) = field(item, "type")
                        && target.kind() == "generic_type"
                        && let (Some(base), Some(args)) =
                            (field(target, "type"), field(target, "type_arguments"))
                    {
                        let arguments = children(args)
                            .into_iter()
                            .map(|arg| self.text(arg).to_owned())
                            .collect();
                        self.rust_info
                            .alias(start, self.text(base).to_owned(), arguments);
                    }
                    self.symbols
                        .push(self.declaration(item, Kind::Type, name, public));
                    if let Some(body) =
                        field(item, "body").filter(|b| b.kind() == "field_declaration_list")
                    {
                        for member in children(body) {
                            if let Some(id) = field(member, "name") {
                                let mut f = self.symbol(Kind::Field, id, self.rust_public(member));
                                // Raw identifiers escape Rust keywords, not the public field name.
                                if let Some(raw) = f.name.strip_prefix("r#") {
                                    f.name = raw.to_owned();
                                }
                                f.owner = Some(self.text(name).into());
                                f.field_type = field(member, "type").map(|t| self.text(t).into());
                                self.symbols.push(f);
                            }
                        }
                    }
                    if item.kind() == "trait_item" {
                        self.rust_methods(item, name, Some(public));
                    }
                }
            }
            "impl_item" => self.rust_impl(item),
            "function_item" => self.rust_function(item, None, public, None),
            "mod_item" => {
                if let Some(id) = name {
                    let body = field(item, "body");
                    self.rust_info
                        .enter(self.text(id).to_owned(), public, body.is_some());
                    if let Some(body) = body {
                        for child in children(body) {
                            self.rust(child);
                        }
                    }
                    self.rust_info.leave();
                }
                return;
            }
            "use_declaration" => {
                if let Some(arg) = field(item, "argument") {
                    self.rust_use(arg, "", public, None);
                }
            }
            "extern_crate_declaration" => {
                if let Some(name) = name {
                    self.import(name);
                }
            }
            _ => {}
        }
        let target = if item.kind() == "impl_item" {
            field(item, "type").map(|t| self.text(t).to_owned())
        } else {
            None
        };
        if item.kind() == "impl_item"
            && field(item, "trait").is_none()
            && let Some(params) = field(item, "type_parameters")
            && let Some(ty) = field(item, "type")
            && let Some(args) = field(ty, "type_arguments")
        {
            // Only blanket inherent methods, not specializations such as impl Handle<Other>.
            let names: Vec<_> = children(params)
                .into_iter()
                .filter_map(|p| field(p, "name"))
                .map(|n| self.text(n).to_owned())
                .collect();
            if !names.is_empty()
                && children(args)
                    .iter()
                    .map(|n| self.text(*n))
                    .eq(names.iter().map(String::as_str))
            {
                self.rust_info.blanket(start..self.symbols.len(), names);
            }
        }
        self.rust_info.record(start..self.symbols.len(), target);
        if item.kind() == "enum_item" && start < self.symbols.len() {
            self.symbols[start].enum_values = Some(enums::rust_values(self, item));
        }
    }

    fn rust_impl(&mut self, item: Node<'_>) {
        let Some(target) = field(item, "type") else {
            return;
        };
        let mut owner = target;
        while let Some(inner) = match owner.kind() {
            "generic_type" | "reference_type" => field(owner, "type"),
            "scoped_type_identifier" => field(owner, "name"),
            _ => None,
        } {
            owner = inner;
        }
        let interface = field(item, "trait");
        if let Some(trait_node) = interface
            && !token(item, "!")
        {
            let path = field(trait_node, "type").unwrap_or(trait_node);
            let name = field(path, "name").unwrap_or(path);
            let mut implementation = self.declaration(item, Kind::Implementation, name, true);
            implementation.trait_path = Some(self.text(trait_node).into());
            implementation.impl_target = Some(self.text(target).into());
            // An impl for &Request does not implement the trait for Request.
            let target_name = if target.kind() == "reference_type" {
                target
            } else {
                owner
            };
            implementation.owner = Some(self.text(target_name).into());
            if let Some(body) = field(item, "body") {
                for alias in children(body)
                    .into_iter()
                    .filter(|a| a.kind() == "type_item")
                {
                    if let (Some(id), Some(value)) = (field(alias, "name"), field(alias, "type")) {
                        implementation
                            .associated_types
                            .insert(self.text(id).into(), self.text(value).into());
                    }
                }
            }
            self.symbols.push(implementation);
        }
        self.rust_methods(item, owner, interface.map(|_| true));
    }

    fn rust_methods(&mut self, item: Node<'_>, owner: Node<'_>, inherited: Option<bool>) {
        let Some(body) = field(item, "body") else {
            return;
        };
        for method in children(body) {
            if matches!(method.kind(), "function_item" | "function_signature_item") {
                self.rust_function(
                    method,
                    Some(owner),
                    inherited.unwrap_or_else(|| self.rust_public(method)),
                    field(item, "trait"),
                );
            }
        }
    }

    fn rust_function(
        &mut self,
        item: Node<'_>,
        owner: Option<Node<'_>>,
        public: bool,
        interface: Option<Node<'_>>,
    ) {
        let Some(name) = field(item, "name") else {
            return;
        };
        let kind = if owner.is_some() {
            Kind::Method
        } else {
            Kind::Function
        };
        let mut symbol = self.declaration(item, kind, name, public);
        symbol.trait_path = interface.map(|t| self.text(t).into());
        symbol.receiver = owner.map(|_| "none".into());
        symbol.owner = owner.map(|n| self.text(n).into());
        if let Some(params) = field(item, "parameters") {
            for param in children(params) {
                if param.kind() == "attribute_item" {
                    continue;
                }
                if param.kind() == "self_parameter" {
                    symbol.receiver = Some(
                        match (token(param, "&"), token(param, "mutable_specifier")) {
                            (true, true) => "&mut self",
                            (true, false) => "&self",
                            (false, true) => "mut self",
                            (false, false) => "self",
                        }
                        .into(),
                    );
                    continue;
                }
                let pattern = field(param, "pattern").map(|p| self.text(p)).unwrap_or("");
                if pattern == "self" {
                    symbol.receiver = Some(self.text(param).into());
                    continue;
                }
                symbol.parameters.push(Parameter {
                    name: pattern.into(),
                    annotation: field(param, "type").map(|t| self.text(t).into()),
                    variadic: param.kind() == "variadic_parameter",
                    ..Default::default()
                });
            }
        }
        symbol.modifiers.is_static = symbol.receiver.as_deref() == Some("none");
        symbol.returns = field(item, "return_type").map(|t| self.text(t).into());
        self.symbols.push(symbol);
    }

    fn rust_use(&mut self, node: Node<'_>, prefix: &str, public: bool, alias: Option<String>) {
        match node.kind() {
            "use_list" => {
                for child in children(node) {
                    self.rust_use(child, prefix, public, None);
                }
            }
            "scoped_use_list" => {
                let path = field(node, "path").map(|p| self.text(p)).unwrap_or("");
                if let Some(list) = field(node, "list") {
                    self.rust_use(list, &format!("{prefix}{path}::"), public, None);
                }
            }
            "use_as_clause" => {
                if let Some(path) = field(node, "path") {
                    self.rust_use(
                        path,
                        prefix,
                        public,
                        field(node, "alias").map(|n| self.text(n).into()),
                    );
                }
            }
            _ => {
                let mut import = self.symbol(Kind::Import, node, false);
                if node.kind() == "self" && !prefix.is_empty() {
                    import.name = prefix.trim_end_matches("::").into();
                } else {
                    import.name.insert_str(0, prefix);
                }
                self.rust_info.use_path(&import.name, alias, public);
                self.symbols.push(import);
            }
        }
    }
}
