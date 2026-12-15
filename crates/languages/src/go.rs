use super::*;
use tree_sitter::Tree;

// tree-sitter-go 0.25 parses new's first argument as a type. Retry broken
// calls as ordinary calls, keeping byte offsets into the original source.
pub(super) fn retry_expression_calls(
    parser: &mut Parser,
    code: &str,
    root: Node<'_>,
) -> Option<Tree> {
    let mut rewritten = None;
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if matches!(node.kind(), "identifier" | "type_identifier")
            && &code[node.byte_range()] == "new"
        {
            let bytes = rewritten.get_or_insert_with(|| code.as_bytes().to_vec());
            bytes[node.start_byte()] = b'x';
        }
        // Leave valid type allocations such as new([]byte) alone.
        if (node.has_error() || node.kind() != "call_expression") && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return parser
                    .parse(rewritten?, None)
                    .filter(|tree| !tree.root_node().has_error());
            }
        }
    }
}

impl Reader<'_> {
    pub(super) fn go(&mut self, n: Node<'_>, owner: Option<&str>) {
        let kind = match n.kind() {
            "import_declaration" | "import_spec_list" | "type_declaration" | "var_declaration"
            | "var_spec_list" => {
                for c in children(n) {
                    self.go(c, None);
                }
                return;
            }
            "import_spec" => {
                if let Some(p) = field(n, "path") {
                    self.import(p);
                }
                return;
            }
            "var_spec" => {
                let values = field(n, "value").map(children).unwrap_or_default();
                for (i, id) in n
                    .children_by_field_name("name", &mut n.walk())
                    .filter(|n| n.kind() == "identifier")
                    .enumerate()
                {
                    let mut s = self.symbol(
                        Kind::Variable,
                        id,
                        self.text(id).starts_with(char::is_uppercase),
                    );
                    s.field_type = field(n, "type").map(|t| self.text(t).into()).or_else(|| {
                        let ctor = field(*values.get(i)?, "function")?;
                        matches!(self.text(ctor), "errors.New" | "fmt.Errorf")
                            .then(|| "error".into())
                    });
                    self.symbols.push(s);
                }
                return;
            }
            "type_spec" | "type_alias" => Kind::Type,
            "function_declaration" => Kind::Function,
            "method_declaration" | "method_elem" => Kind::Method,
            _ => return,
        };
        let Some(name) = field(n, "name") else {
            return;
        };
        let mut s = self.declaration(
            n,
            kind,
            name,
            self.text(name).starts_with(char::is_uppercase),
        );
        s.owner = owner.map(str::to_owned);
        if let Some(receiver) = field(n, "receiver")
            .and_then(|r| r.named_child(0))
            .and_then(|r| field(r, "type"))
        {
            s.owner = Some(
                self.text(receiver)
                    .trim_start_matches('*')
                    .split('[')
                    .next()
                    .unwrap()
                    .into(),
            );
        }
        if let Some(params) = field(n, "parameters") {
            for p in children(params) {
                let annotation = field(p, "type").map(|t| {
                    if p.kind() == "variadic_parameter_declaration" {
                        format!("...{}", self.text(t))
                    } else {
                        self.text(t).into()
                    }
                });
                let count = s.parameters.len();
                for id in p.children_by_field_name("name", &mut p.walk()) {
                    s.parameters.push(Parameter {
                        name: self.text(id).into(),
                        annotation: annotation.clone(),
                        variadic: p.kind() == "variadic_parameter_declaration",
                        ..Default::default()
                    });
                }
                if count == s.parameters.len() {
                    s.parameters.push(Parameter {
                        name: String::new(),
                        annotation,
                        variadic: p.kind() == "variadic_parameter_declaration",
                        ..Default::default()
                    });
                }
            }
        }
        if let Some(result) = field(n, "result") {
            s.returns = Some(self.text(result).into());
            if result.kind() == "parameter_list" {
                let mut types = Vec::new();
                let mut named = false;
                for p in children(result) {
                    let Some(ty) = field(p, "type") else { continue };
                    let count = p.children_by_field_name("name", &mut p.walk()).count();
                    named |= count > 0;
                    types.extend(std::iter::repeat_n(self.text(ty), count.max(1)));
                }
                if named {
                    s.unnamed_returns = Some(if types.len() == 1 {
                        types[0].into()
                    } else {
                        format!("({})", types.join(", "))
                    });
                }
            }
        }
        if let Some(body) = field(n, "type")
            .filter(|t| t.kind() == "struct_type")
            .and_then(|t| t.named_child(0))
        {
            for member in children(body) {
                if field(member, "name").is_none()
                    && let Some(ty) = field(member, "type")
                {
                    let mut embedded = self.symbol(Kind::Embedding, ty, s.public);
                    embedded.owner = Some(s.name.clone());
                    if token(member, "*") {
                        embedded.name.insert(0, '*');
                    }
                    self.symbols.push(embedded);
                }
                for id in member.children_by_field_name("name", &mut member.walk()) {
                    let mut f = self.symbol(
                        Kind::Field,
                        id,
                        self.text(id).starts_with(char::is_uppercase),
                    );
                    f.owner = Some(s.name.clone());
                    f.field_type = field(member, "type").map(|t| self.text(t).into());
                    self.symbols.push(f);
                }
            }
        }
        if let Some(body) = field(n, "type").filter(|t| t.kind() == "interface_type") {
            for member in children(body) {
                match member.kind() {
                    "method_elem" => self.go(member, Some(&s.name)),
                    "type_elem" => {
                        let mut embedded = self.symbol(Kind::Embedding, member, s.public);
                        embedded.owner = Some(s.name.clone());
                        self.symbols.push(embedded);
                    }
                    _ => {}
                }
            }
        }
        self.symbols.push(s);
    }
}
