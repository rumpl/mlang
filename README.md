# mlang

Check generated Go, Python, Rust and TypeScript SDKs against a shared TOML policy. Tree-sitter parses the code; rules run on declarations, not source lines.

```sh
cargo run -- examples/pass
cargo run -- examples/fail --json  # exits 1
cargo install --path crates/cli --locked
mlang --config mlang.toml path/to/sdk
```

The default config is `mlang.toml` in the working directory. Pass a directory or a single file. Run **once per SDK**: two SDKs in the same language under one root can satisfy each other's required declarations.

## Write a rule

Append a `[[rule]]` to the policy. This contract works for `Client.Lookup(key string) string`, `Client.lookup(self, key: str) -> str` and `Client.lookup(key: string): string`.

```toml
[[rule]]
id = "client-lookup"
message = "Expose lookup with one string parameter named key and a string return type."
kind = "method"
owner = '^Client$'
public = true
select = '(?i)^lookup$'
require = true
parameters = ['^key$']
parameter_types = ['^(str|string)$']
returns = '^(str|string)$'
```

Each rule needs a unique `id`, a `kind` and a `message` (optional for member groups, canonical names and semantic signatures). Use TOML literal strings for Rust regexes. Regexes match substrings unless anchored with `^` and `$`.

| Selector | Scope |
| --- | --- |
| `kind` | `type`, `enum`, `field`, `method`, `function`, `implementation` or `import` |
| `language` | `go`, `python`, `rust` or `typescript`; omit for all |
| `path` | Glob relative to the scan root, e.g. `**/transport.py` |
| `public` | Boolean visibility filter, except on imports |
| `owner` | Regex on the type declaring a method, field or Rust trait implementation |
| `trait` | Rust trait selector on an implementation or its methods |
| `select` | Regex on the declaration name or imported module path |

Each selected declaration must pass **all** assertions. Include at least one:

| Assertion | Check |
| --- | --- |
| `require = true` | At least one declaration matches the selectors per scanned language in scope, even if the path glob matches no files. Absent languages aren't checked. |
| `name` / `forbid` | Name or import path must match / must not match the regex. |
| `signature` | Named parameter group or an ordered list of groups and inline parameters. |
| `required_values` | Serialized strings required on an enum. Additional values are allowed. |
| `implements` | Every listed trait must have an explicit Rust impl for the selected type. |
| `associated_types` | Required bindings on each selected Rust implementation. |
| `receiver` | Rust method receiver: `self`, `mut self`, `&self`, `&mut self` or `none`. |
| `parameters` | Exact arity and ordered parameter-name regexes. `[]` means no parameters. |
| `parameter_types` | Exact arity and ordered type regexes. Missing annotations fail. |
| `returns` | Regex on the explicit return annotation or Go result. |
| `type` | Field annotation regex. Missing annotations fail. |
| `static`, `optional` | Boolean on a method or field. `optional` checks the member's `?`, not its arguments. |
| `getter`, `readonly` | Boolean on a field. Getter-only properties count as readonly. |
| `async`, `variadic` | Boolean on a method or function. `variadic` checks for any rest parameter. |
| `parameter_optional`, `parameter_variadic`, `parameter_readonly` | Ordered boolean arrays, one entry per parameter. Defaults count as optional. `readonly` checks the modifier, not a type alias. |
| `generic_parameters` | Count or ordered name regexes on a type, function or method. |
| `required_methods`, `required_fields` | Lists of member names on a type, converted by `[casing]` if configured. |
| `canonical_name` | Exact name after casing conversion. Without `select`, selects just that name; use `require = true` to catch absence. |
| `forbid_type_path` | Reject TypeScript fields, functions, methods and type or enum aliases that reference types from a matching source path. |

Use `select` to narrow the candidates, not to enforce naming. For instance, `select = '^Client$'` with `require = true` requires a Client; `name = '^Client$'` on all types rejects every other type.

See [mlang.toml](mlang.toml) for a Go `io.Reader` signature, a Python transport import allowlist and naming rules. These are explicit syntax contracts, not type checking or proof of standard-library behavior. Type spellings are source text; aliases, whitespace and named Go results can affect matches.

## Share names and types across SDKs

```toml
[casing]
go = "PascalCase"
typescript = "camelCase"
python = "snake_case"
rust = "snake_case"

[types.duration]
go = "time.Duration"
typescript = "number"
python = "datetime.timedelta"
rust = "std::time::Duration"

[[rule]]
id = "begin-create"
kind = "method"
owner = '^SandboxesClient$'
public = true
canonical_name = "begin_create"
parameter_types = ["$duration"]
require = true
```

This requires `BeginCreate`, `beginCreate` or `begin_create` with one duration parameter. `[casing]` applies only to canonical names and member groups; omitted languages keep literal names. Use a `select` regex with `canonical_name` to reject alternate spellings explicitly. Do not combine `name` and `canonical_name`.

`type`, `returns`, `parameter_types` and associated types accept `$concept` or `$representation<...>` in place of a regex. Patterns without a leading `$` still run as regexes against the original source spelling.

## Parameterized type representations

Run the [sandbox contracts](examples/representations/mlang.toml) against four SDK declaration fixtures. The [type vocabulary](examples/representations/types.toml) contains the language conventions. The [comparison policy](examples/representations/compare.toml) exempts the Go-only option function and TypeScript-only options model, which lint checks separately as capabilities.

```sh
cargo run -- -c examples/representations/mlang.toml examples/representations/pass
cargo run -- -c examples/representations/mlang.toml examples/representations/fail --json  # exit 1
cargo run -- inventory examples/representations/pass -c examples/representations/mlang.toml --json
cargo run -- compare examples/representations/pass/sdk.go examples/representations/pass/sdk.ts -c examples/representations/compare.toml --json
```

A representation names its parameters and supplies a template for each supported language. `{T}` substitutes the concrete argument. Bare arguments such as `Sandbox` are literal type names, `$text` refers to a named mapping, and `$page<...>` applies another representation.

```toml
[representations.handle]
parameters = ["T"]
go = "*{T}"
typescript = "{T}"
rust = "{T}"
python = "{T}"

[representations.result]
parameters = ["T"]
go = "({T}, error)"
typescript = "Promise<{T}>"
rust = "Result<{T}>"
python = "{T}"

[representations.page]
parameters = ["T"]
go = "Page[{T}]"
typescript = "Page<{T}>"
rust = "Page<{T}>"
python = "Page[{T}]"

[representations.map]
parameters = ["K", "V"]
go = "map[{K}]{V}"
typescript = "Record<{K}, {V}>"
rust = "BTreeMap<{K}, {V}>"
python = "dict[{K}, {V}]"

[types.sandbox]
expression = "$result<$handle<Sandbox>>"

[types.create_request]
expression = "$sandbox"
rust = "CreateSandboxRequest"

[[rule]]
id = "list-pages"
kind = "function"
select = '^(ListSandboxes|listSandboxes|list_sandboxes)$'
require = true
returns = "$result<$page<$handle<Sandbox>>>"
message = "Return a page of sandbox handles."
```

The rule expects `(Page[*Sandbox], error)`, `Promise<Page<Sandbox>>`, `Result<Page<Sandbox>>` or `Page[Sandbox]`. `$create_request` instead resolves to the Rust request builder and to `$sandbox` elsewhere. Use `Output = "$result<$handle<Sandbox>>"` in `[rule.associated_types]` to check what awaiting that builder produces.

Templates can compose representations, e.g. `rust = "$result<$page<{T}>>"`. Arguments bind in parameter order, not placeholder order. Use `type = "$map<$text, $text>"` in a signature or capability input after defining `[types.text]`. Adapter `returns` and signature overrides accept the same expressions. A standalone `$name` in a signature *list* is still a parameter group.

**Matching.** Semantic comparisons ignore spacing around punctuation and collapse whitespace between words. `(Page[*Sandbox],error)` and `(Page[*Sandbox], error)` match. Pointer depth, references, optionality, wrappers, type paths, argument order and case remain significant. This is spelling normalization, not compiler type equivalence: imports, aliases in SDK source, union permutations, named Go results and equivalent language idioms aren't rewritten. Templates are literal except for `$` references and `{parameter}` placeholders; use regex rules for more flexible syntax.

**Validation and inheritance.** `extends` merges mappings by name and language. A language override takes precedence over `expression`, including when inherited. Derived representations can override templates but not change the parameter list. Types and representations share one namespace. Unknown references and placeholders, incorrect arity, malformed expressions, duplicate parameters and recursive expansions are errors. Provide mappings for every language that uses an expression. Scoped rules and adapters check mappings at compile time; the CLI checks unscoped rules against scanned languages before linting, inventory or comparison. Library users can call `Policy::validate_languages` on the scanned files.

## Semantic signatures

The [example policy](examples/signatures/shared.toml) combines [type mappings](examples/signatures/types.toml) with [calling conventions](examples/signatures/parameters.toml). Run it with `mlang -c examples/signatures/shared.toml path/to/sdk`.

```toml
[parameters.context]
go = [{ name = "ctx", type = "context.Context" }]
typescript = []
rust = []
python = []

[parameters.request_options]
go = []
typescript = [{ name = "options", type = "RequestOptions", optional = true }]
rust = []
python = []

[types.resource_id]
go = "string"
typescript = "string"
rust = "&str"
python = "str"

[[rule]]
id = "sdk.lookup-id"
kind = "method"
owner = '^SandboxesClient$'
select = '^(Get|get)$'
public = true
require = true
signature = ["$context", { name = "id", type = "$resource_id" }, "$request_options"]
```

The same rule requires `(ctx, id)` in Go, `(id, options?)` in TypeScript and `(id)` in Rust and Python. Use `canonical_name = "get"` instead of `select` with the casing policy above. Add `returns = "$sandbox"` to check the result separately.

- `signature = "$lookup_by_id"` uses one `[parameters.lookup_by_id]` list. `signature = ["$context", "$create_options"]` concatenates groups in order. Groups can themselves reference groups. `signature = []` requires no parameters.
- In a list, `$name` references a group. Inside `{ type = "$name" }`, it references a semantic type. Names and types are exact, not regexes. Specify at least one; omitting the other leaves it unconstrained.
- `optional` and `variadic` default to `false`. `readonly` is checked only when supplied. For Go `opts ...CreateOption`, write `{ name = "opts", type = "CreateOption", variadic = true }`.
- Use `[]` for a language that contributes no arguments. A missing mapping fails a selected declaration, or compilation for an explicitly language-scoped rule. Unknown references and cycles in expanded groups are configuration errors. Extended policies replace individual language lists.
- Do not combine `signature` with `parameters`, `parameter_types`, `parameter_optional`, `parameter_variadic`, `parameter_readonly` or `variadic`. Existing regex rules retain their original behavior.

Inventory keeps the expanded declaration and lists matching parameter contracts under `signature_rules`. When both sides match the same rule, `compare` uses that contract instead of the concrete parameter list. Return types, modifiers (including `async`) and overload counts still compare separately. Without a shared match, comparison falls back to the actual parameters. Run lint on each SDK too: two identical mistakes can compare equal.

## Check capabilities instead of identical APIs

Run the same [policy](examples/capabilities/mlang.toml) against the [passing](examples/capabilities/pass) and [failing](examples/capabilities/fail) SDKs:

```sh
cargo run -- -c examples/capabilities/mlang.toml examples/capabilities/pass
cargo run -- -c examples/capabilities/mlang.toml examples/capabilities/fail --json
cargo run -- inventory examples/capabilities/pass -c examples/capabilities/mlang.toml --json
```

The first command exits 0. The second exits 1 with four input failures and four missing serialized values. Run each SDK separately in CI. As with ordinary rules, languages absent from a scan aren't checked. `compare` still checks declaration parity; use lint for equivalent capabilities with intentionally different APIs.

Define reusable `[adapters.NAME]` tables. A `[[capability]]` binds a set of inputs to those adapters. Here is the display-name subset of the example:

```toml
[casing]
go = "PascalCase"
typescript = "camelCase"
rust = "snake_case"
python = "snake_case"

[types.text]
go = "string"
typescript = "string"
rust = "String"
python = "str"

[adapters.options]
kind = "go_option"
prefix = "With"
returns = "CreateOption"

[adapters.fields]
kind = "typescript_field"

[adapters.builders]
kind = "rust_setter"
receiver = "self"
returns = "Self"

[adapters.keywords]
kind = "python_keyword"

[[capability]]
id = "sandbox.create"
inputs.display_name = { type = "$text", optional = true }
bindings.options = {}
bindings.fields.owners = ["CreateSandboxOptions"]
bindings.builders.owners = ["CreateSandboxRequest", "BeginCreateSandboxRequest"]
bindings.keywords = { owners = ["SandboxesClient"], operation = "create" }
```

Each input must be available **on every listed owner**, even if optional for SDK callers. Diagnostics identify the input and the specific failing declaration. All adapters use public declarations. Names use the policy's casing and then the adapter prefix. Owner and operation names are literal. Types and returns are literal spellings or `$semantic_type` references.

| Adapter kind | Required shape |
| --- | --- |
| `go_option` | Free function such as `WithDisplayName(string) CreateOption`. Configure `returns` to check the option type. |
| `typescript_field` | Instance field on each options type. `optional` checks the `?` marker. |
| `rust_setter` | Instance method on each builder. Defaults to a fluent return of `Self`, `&mut Self` or the owner. Set `receiver` and `returns` for stricter checks. |
| `python_keyword` | Named keyword-capable parameter on `operation`, a free function if `owners` is omitted. Other arguments may appear in any order. Defaults count as optional; positional-only parameters and `**kwargs` do not substitute for a named keyword. |

`optional` defaults to false. For Go options and Rust setters, omitting the call is the convention; the argument to the call itself is required. These checks don't infer whether the runtime requires calling a setter. To change a single input, use `bindings.ADAPTER.overrides.INPUT` inside the capability. `name` replaces the entire spelling, `owners` replaces the owner list, and `signature` replaces the single argument with an existing parameter group or inline list. Python signature entries must be named. Fields do not accept signatures.

```toml
# Inside [[capability]], after declaring the labels input:
bindings.options.overrides.labels = { name = "WithLabel", signature = [{name = "key", type = "$text"}, {name = "value", type = "$text"}] }
bindings.builders.overrides.labels = { name = "with_labels", owners = ["CreateSandboxRequest"] }
```

Use `extends` to share adapters and vocabulary. Later policies replace adapters by name. Capability IDs must be unique across rules and capabilities.

## Check serialized enum values

```toml
[[rule]]
id = "sandbox.status"
kind = "enum"
select = '^SandboxStatus$'
public = true
require = true
required_values = ["starting", "running", "stopped"]
```

Values are exact and case-sensitive. Extra values pass. Use `require = true` to catch an absent declaration. An unresolved expression or alias reports **unresolved serialized enum values** rather than claiming a value is missing. Existing enum types remain available to `kind = "type"` rules.

- Go: typed named constants in the same package and directory, including separate files and literal conversions. Computed values such as `iota` aren't evaluated.
- TypeScript: literal unions, local or imported aliases, and enums with explicit literal initializers. Keep alias targets in the scan.
- Rust: variant names with Serde `rename_all` and per-variant `rename` overrides. Custom serialization code isn't evaluated.
- Python: `Enum`, `StrEnum`, `IntEnum` and `Literal` assignments. `auto()` and computed expressions aren't evaluated.

## Rust package visibility

When `lib.rs` is scanned, `mlang` follows inline modules and conventional `name.rs` and `name/mod.rs` files. Only reachable `pub` declarations enter public checks and inventory. Named, grouped and glob `pub use` exports can expose items from private modules; `as` changes the public name. Inherent methods and explicit trait impls follow their target's public names, even from private implementation modules. A same-named type in another private module doesn't contribute members. Without a scanned `lib.rs`, Rust retains standalone declaration visibility.

Keep the crate root and module files in the scan. `mlang` doesn't expand macros, evaluate `cfg` or `cfg_attr`, load `#[path]` modules, resolve dependency crates or model ambiguous glob imports. Mutually exclusive source branches may therefore be visible together. Scan one crate at a time and run `cargo check` for each supported feature set.

## Check an awaitable Rust request

An inherent `into_future` method does not count as an `IntoFuture` implementation. The [working example](examples/awaitable/mlang.toml) checks the type, the impl's output and the consuming receiver separately:

```toml
[types.sandbox_result]
rust = "Result<Sandbox>"

[[rule]]
id = "request.awaitable"
kind = "type"
select = '^CreateSandboxRequest$'
public = true
require = true
implements = ["IntoFuture"]

[[rule]]
id = "request.output"
kind = "implementation"
owner = '^CreateSandboxRequest$'
trait = '^IntoFuture$'
require = true
[rule.associated_types]
Output = "$sandbox_result"
IntoFuture = '^Ready<Self::Output>$'

[[rule]]
id = "request.consume"
kind = "method"
owner = '^CreateSandboxRequest$'
trait = 'IntoFuture'
select = '^into_future$'
receiver = "self"
signature = []
require = true
```

```sh
cargo run -- -c examples/awaitable/mlang.toml examples/awaitable
cargo run -- inventory examples/awaitable -c examples/awaitable/mlang.toml --json
rustc --edition=2024 --crate-type=lib --emit=metadata -o target/awaitable.rmeta examples/awaitable/lib.rs
```

These rules default to Rust. `require` checks presence; every selected impl must define each named associated type directly. Values are regexes on the right-hand side or exact `$semantic_type` mappings. A binding from another trait, target or impl cannot satisfy the assertion. Receivers never count toward signature arity. Borrow lifetimes are ignored; explicitly typed receivers such as `self: Box<Self>` retain their source spelling and do not match plain `self`.

`implements` searches all scanned Rust files even when `path` restricts the type declaration. A path on an implementation rule restricts the impl file itself. Bare trait identifiers and paths match exactly; regexes can match the full spelling, the path without generic arguments or the last identifier. For example, `IntoFuture` also matches `std::future::IntoFuture`; qualify the trait to disambiguate same-named traits. Owner matching uses the final nominal identifier, so `crate::Request<T>` matches `^Request$`. `&Request` is not a direct impl for `Request`.

This is a syntax check, not Rust trait resolution. `use ... as Await` requires matching `Await` when the impl uses that trait alias. Blanket impls aren't inferred for concrete types. Bounds and generic substitution aren't evaluated. Public owners are identified by their exported name, not a full crate path. Keep `cargo check` in CI to verify actual awaitability.

JSON inventory emits `implementation` entries with `trait`, `impl_target` and `associated_types`, plus `receiver` and trait provenance on methods. Rust-to-Rust signature comparison checks those values, including changes in path spelling. Receiver and method trait metadata do not add differences against non-Rust methods. Rust-only implementation keys can be listed in `[compare.allow_missing]` for other languages.

## Inventory and compare

```sh
mlang inventory sdk/typescript --json > typescript-api.json
mlang compare sdk/go sdk/typescript --config alignment.toml --json
```

Both commands use the scan policy without running lint rules. They accept a rule-free config, use `mlang.toml` if present or run without one. Inventory lists public declarations sorted by normalized key, language, relative path and position.

**Inventory JSON change:** `returns`, `field_type`, `parameters[].annotation` and `associated_types` now retain their concrete source spellings. Read `semantic_returns`, `semantic_field_type`, `semantic_parameter_types` (positional, with nulls for unmapped parameters) and `semantic_associated_types` for semantic matches. These fields are omitted when empty. For example:

```json
{
  "returns": "Promise<Page<Sandbox>>",
  "semantic_returns": "$result<$page<$handle<Sandbox>>>"
}
```

A matching rule or capability identifies the intended expression, including a named alias when the rule uses one. Conflicting matches leave the spelling concrete. Without a contract, only a unique explicit named type mapping is inferred; templates aren't inverted. `compare` uses these semantic identities where available and otherwise retains concrete types.

Compare one SDK per side. Keys combine kind with snake_case owner and name, e.g. `method:sandboxes_client.begin_create`. Comparison ignores locations, normalizes parameter names, and checks modifiers, types and overloads. Unmapped types remain language-specific. Differences are `missing_left`, `missing_right` or `signature`; JSON includes declarations on both sides. Exit 0 means aligned, 1 means differences, 2 means an error.

```toml
[compare]
signatures = true # false compares keys only
ignore = ["method:client.debug"]

[compare.allow_missing]
go = ["method:client.dispose"]
typescript = ["function:new_client"]
```

Use `allow_missing` for a one-sided exception; `ignore` skips the key entirely. Neither changes inventory or lint results.

## TypeScript package surface

Scan the package directory. `mlang` reads `package.json` exports or source/types/module/main targets, tries `dist` and `lib` outputs under `src`, then looks for `src/index.ts` or `index.ts`. Without an entry point, standalone files use module exports. Override discovery for custom builds:

```toml
[scan]
typescript_entrypoints = ["src/public.ts", "src/admin.ts"]

[[rule]]
id = "no-wire-results"
language = "typescript"
kind = "method"
public = true
forbid_type_path = "**/generated/**"
message = "Map wire models to public SDK types."
```

Keep generated sources **in the scan** to resolve their types. `forbid_type_path` checks explicit annotations, generic arguments and type aliases, following alias chains. For direct public re-exports from generated files, use a `kind = "type"` rule with `path = "**/generated/**"`, `public = true` and `forbid = '.*'`.

```ts
// src/index.ts
import type * as Wire from "./generated/types.gen.js";
export type SandboxStatus = Wire.SandboxStatus;
```

Both `import type * as Wire` and `import * as Wire` resolve `Wire.SandboxStatus` against the exports of `src/generated/types.gen.ts`. The generated module must export the member to its importer, but the package need not re-export that module. With `src/index.ts` as the entry point, inventory lists the public alias, its serialized `enum_values` and the generated file in `referenced_paths`. Missing or unexported members remain unresolved, even if a local declaration has the same name.

The local module graph follows relative named and namespace imports, aliases, re-exports, star barrels and named class/interface bases. Inherited members appear on their public owner at the derived type's location. Local overrides win. The resolver is not the TypeScript compiler: external packages, path aliases, wildcard package entry maps, namespace re-exports (`export * as`), inferred types and generic substitution aren't resolved. Use explicit entry points for complex packages.

## Compose policies and filter files

```toml
extends = ["shared.toml"]

[scan]
include = ["src/**/*.ts"]
exclude = ["src/generated/**", "**/*.test.ts", "dist/**"]

[[rule]]
id = "sandbox-display-name"
kind = "field"
owner = '^SandboxInfo$'
public = true
select = '^displayName$'
require = true
type = '^string$'
readonly = true
message = "Expose readonly displayName: string."

[[rule]]
id = "cloud-factory"
kind = "method"
owner = '^SandboxClient$'
select = '^cloud$'
public = true
require = true
static = true
parameter_types = ['^CloudClientOptions$']
parameter_optional = [false]
returns = '^SandboxClient$'
message = "Make cloud a static factory with required options."

[[rule]]
id = "sandbox-lifecycle"
kind = "type"
select = '^Sandbox$'
public = true
require = true
required_methods = ["refresh", "start", "stop", "delete", "beginStart", "beginStop"]
required_fields = ["environment", "displayName"]
```

`extends` paths are relative to the policy that declares them. Bases load once, recursively. Cycles and duplicate rule IDs are errors. Include lists are combined by union; an empty combined list includes everything. Any exclusion wins. Scan globs use `/` relative to the SDK root, with `**` for recursive matching. Files are filtered before reading or parsing. An empty scan exits 2. Library callers use `mlang_rules::load(path)` and `Policy::includes` for composed policies.

Each missing member produces a diagnostic at the type declaration. Public types require public members. Groups match owners by name within the same file for Python and TypeScript, directory for Go, and scan for Rust. A rule's `path` also restricts member lookup. Use narrow scopes if Rust modules reuse type names.

Fields include named Go and Rust struct fields, Python class assignments and `@property` getters, and TypeScript class fields, constructor properties, getters, interface properties and direct object type aliases. Getters are fields, not methods. `static` recognizes TypeScript `static`, Python `@staticmethod` and Rust associated functions without `self`. Modifiers absent from the parsed syntax default to false.

## Agent and CI workflow

Keep the policy outside the generated tree. Run `mlang --json --config policy.toml sdk` after generation. Feed the JSON array back to the agent on exit 1 and rerun after edits. Enforce the same command in CI using a trusted policy.

- `0`: passed (`[]` in JSON mode).
- `1`: violations. Each has `path`, `language`, `line`, `column`, `rule` and `message`. Positions are one-based byte columns. Missing declarations use the scope glob or `.` at `1:1`.
- `2`: invocation, configuration, filesystem or parse error, or no supported sources. Read stderr; don't treat this as a clean scan.

## Coverage

- Go (`.go`): types, functions, receiver and interface methods, imports. Uppercase initial means public. Unnamed parameters have an empty name.
- Python (`.py`, `.pyi`): classes, functions, methods and direct imports. Leading `_` means nonpublic. A leading `self` or `cls` is excluded from methods. `from x import y` records `x`.
- Rust (`.rs`): structs, enums, unions, aliases, traits, free functions, associated functions and methods, grouped `use` paths and `extern crate`. Method owners omit module paths and generics. Parameters exclude `self`. Only unrestricted `pub` declarations can enter the package surface.
- TypeScript (`.ts`): named classes, interfaces, enums, type aliases, functions, function-valued variables, class/interface methods, static imports and module re-exports. Package visibility excludes private and protected members. Constructors aren't methods here.

Go and Python extraction focuses on top-level declarations and direct members. Dynamic imports, local imports in functions and generated runtime members aren't resolved. Unsupported extensions are ignored. Directory scans skip `.git`, `node_modules`, `vendor`, `target`, `.venv` and `__pycache__`.

## Extend the workspace

- `crates/core`: shared `Source`, `Symbol`, `Parameter`, `Diagnostic`, `Rule` and `Linter`.
- `crates/languages`: grammar dispatch and adapters. Add a language to `Language`, register its extension and grammar, then map its tree to symbols.
- `crates/rules`: TOML compiler. For checks beyond the schema, implement `mlang_core::Rule::check` over the full source slice and call `linter.add(MyRule)` after `mlang_rules::compile`. Native rules require rebuilding the host; TOML rules don't.
- `crates/cli`: file discovery, reporting and exit codes. Cross-language tests live in `crates/cli/tests`.

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```
