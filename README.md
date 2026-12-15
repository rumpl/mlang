# mlang

Check generated Go, Python, Rust and TypeScript SDKs against a shared TOML policy. Tree-sitter parses the code; rules run on declarations, not source lines.

Install the CLI with Cargo, or build a container without installing Rust locally:

```sh
cargo install --locked --git https://github.com/rumpl/mlang.git mlang

# Alternatively, from a checkout of this repository:
docker build -t mlang .
docker run --rm -v "$PWD:/src:ro" mlang --config mlang.toml examples/pass
```

For a reproducible install, add `--rev <commit>` to the Cargo command or build from `https://github.com/rumpl/mlang.git#<full-commit>` instead of `.`. The optional `RUNTIME` build argument selects a Bookworm-compatible runtime image for use with other tools.

For local development:

```sh
cargo run -- examples/pass
cargo run -- examples/fail --json  # exits 1
cargo install --path crates/cli --locked
mlang --config mlang.toml path/to/sdk
```

The default config is `mlang.toml` in the working directory. Pass a directory or a single file. Run **once per SDK**: two SDKs in the same language under one root can satisfy each other's required declarations.

## Declare an API in `.mlang`

A contract is an optional front end to the same rules, inventory and comparison engine. Run the [four-language example](examples/idl/mlang.toml):

```sh
cargo run -- --config examples/idl/mlang.toml examples/idl
```

```text
extern type Key

type Book { title: Text }
template Lookup<T> { @cancellable async fn get(id: Key) -> Result<T> }
type Catalog { ...Lookup<Ref<Book>> }
```

Use `contracts = ["api.mlang"]` at the top of a TOML policy. `extends`, `contracts` and profile `extensions` resolve relative to their declaring policy. `import "common.mlang"` resolves relative to the importing contract. The CLI rejects scans of languages without a configured profile. Use `load(path)` instead of `compile(text)` for file-backed policies. Library callers should invoke `Policy::validate_languages` on the scan before linting.

### Grammar

- `type Name<T> { field: T fn lookup(key: Text) -> T }` requires public declarations; arguments are ordered. `fn` may also appear at file scope. `fn f()` requires zero parameters and a synchronous void return (no result in Go, `void` in TypeScript, implicit or explicit `()` in Rust, implicit or explicit `None` in Python). Async calls use the profile's `void` convention. `-> _` leaves the result open. `fn f(*)` checks presence without constraining arguments, async modifiers or an omitted result. `field: _` requires an instance field without constraining its annotation.
- `template Name<T> { ... }` declares a structural fragment. `...Name<Book>` expands members and type annotations, not an inheritance requirement. Imports are deduplicated; cycles, conflicting members, unknown references and wrong generic arities fail compilation when expanded. `extend Name { ... }` adds members to a declared type, for example from a profile extension.
- `enum State { Ready = "ready" Pending = "in_progress" }` requires the serialized strings. A bare variant is its own exact wire value. Additional variants are allowed.
- `type Size { @constant small: Size }` requires a named preset, not a serialized value. With the built-in profiles, Go requires a typed `SizeSmall` constant (including repeated `iota` declarations) and TypeScript requires `static readonly small: Size`, also inferred from `new Size(...)`. Python accepts `SMALL` as an enum member or an annotated class field.
- `extern type Key` uses `$key` from the semantic vocabulary by default. A custom `extern type Pair<A,B>` maps to `$pair<...>`. `profiles.LANGUAGE.types` overrides these names with source spellings or semantic references. `field: T?` uses `optional` for a type wrapper or `optional_fields` to verify the field marker. `fn f(p: T?)` checks parameter optionality; `...args: T` checks variadic arguments. Use `//` comments and optional commas or semicolons between members. Identifiers are ASCII; quoted literals are single-line strings without escape processing.

- In a shared contract, `type Id = Text` gives a semantic name to a type without requiring a public `Id` declaration. Use `type PortNumber = Int { rust: "u16" }` for an exception or `type Labels = Map<Text, Text>` for a composed type. When there is no common representation, declare the native spellings directly: `extern type Transport { go: "*http.Client" typescript: "typeof fetch" }`.

- `const version: Text` checks a package-level constant's name and type, not its value. Use `names."const.version" = "SDK_VERSION"` to override only the constant's name. In Go extensions, `type Console { embed Reader }` requires the resolved type to be embedded, not a named field.

### Error classifications

`errors Codes { ...ErrorCode }` derives classifications from the serialized strings of an enum (`not_found` → `NotFound`). Use `errors Local { OutputLost }` for names without wire codes. Go checks exported `ErrNotFound` and `ErrOutputLost` variables of type `error`, including inferred `errors.New` and `fmt.Errorf` declarations. TypeScript and Python default to exported classes named `NotFoundError` and `OutputLostError`. Set `error_getters.Codes = "ApiError"` under `[profiles.typescript]` to require readonly boolean getters such as `ApiError.isNotFound` instead. Override individual names with `names."Local.OutputLost" = "StreamError"`. Checks cover declarations, not runtime error matching.

### Profiles and annotations

`extends = ["builtin:go", "builtin:typescript", "builtin:rust", "builtin:python"]` loads the selected language defaults before project settings. The [standard types](crates/rules/src/idl/prelude.mlang) need no imports or `extern` declarations. They work in signatures, fields, aliases and extensions. A local declaration takes precedence. Custom profiles must supply the mappings they use.

- Scalars: `Text`, `Bool`, `Int`, `Int64`, `Uint64`, `Bytes`, `Unit`, `Duration`, `Timestamp`.
- Containers: `List<T>`, `Map<K, V>`, `Optional<T>`, `Nullable<T>`, `Ref<T>`, `Stream<T>`.
- I/O: `Reader`, `Writer`, `WriteCloser`. Go distinguishes `io.Writer` from `io.WriteCloser`; both map to `Writable` in TypeScript.

See the [Go](crates/rules/src/go.toml), [Python](crates/rules/src/python.toml), [TypeScript](crates/rules/src/typescript.toml) and [Rust](crates/rules/src/rust.toml) profiles for exact spellings.

`extends = ["builtin:typescript"]` opts into the [bundled TypeScript SDK profile](crates/rules/src/typescript.toml). It provides camelCase names, promises, cancellation via optional request options, readonly lists, millisecond suffixes, and standard Symbol hooks. Override only the differences under `[profiles.typescript]`. Explicit settings take precedence, including `false` and empty arrays. Named entries such as `names`, `annotations` and `option_fields` merge by key. Profiles without a built-in base retain their replacement semantics.

Declare the **signature** independently of runtime behavior:

```text
fn close() -> Result<Void>
async fn wait() -> Result<Exit>
@cancellable async fn get(id: Key) -> Result<Item>
```

- `Result<T>` on a return applies `result` (or `void` for `Result<Void>`). Omit those mappings for languages that throw exceptions. `Void` means no successful value.
- `async fn` applies `async_result` or `async_void` **after** the result mapping. It controls the async suffix and, with `async_keyword = true`, requires an async declaration except for checked awaitable factories. Set `async_keyword = false` to require a synchronous declaration instead. Omitting the setting leaves the modifier unchecked for `async fn`. It does not imply cancellation or failure.
- `@cancellable` applies the language profile's cancellation inputs, including on synchronous methods returning lazy streams. Go requires `ctx context.Context` first. TypeScript checks `signal?: AbortSignal` on the options object.

These checks make no claims about blocking, completion timing or runtime cancellation. To migrate old `async fn` declarations that used all three conventions, add `@cancellable` and wrap the successful return in `Result<…>`. Profiles using a promise wrapper should move it from `result` to `async_result` and `void` to `async_void`.

The signature order is **before → declared arguments → configured options or fallback → after**. For example:

```toml
[annotations.cancellable]
cancellable = true

[profiles.go]
before = [{name="ctx", type="context.Context"}]
result = "$result<{T}>"
void = "error"

[profiles.typescript]
fallback = [{name="options", type="RequestOptions", optional=true}]
result = "$result<{T}>"
void = "Promise<void>"
optional_fields = true

[profiles.rust]
async_keyword = true
result = "$result<{T}>"
void = "Result<()>"
optional = "Option<{T}>"
```

Use `after = [{name="cancel", type="Token", optional=true}]` for a token that must come last, even when a call has configured options. An empty profile adds no parameters. `suffix` applies to async names after casing. `names` maps exact logical names to exceptions before case conversion, `accessors` lists types whose fields are synchronous zero-argument methods, and `required_fields` lists owners on which to check field optionality instead of enabling `optional_fields` globally. IDL parameter names are checked by default using the language's casing (Go keeps the declared spelling). Use `_: Type` to check the argument without prescribing its name. Each profile can load additional `extensions` files. A later profile with the same language replaces the earlier profile.

For a TypeScript profile, `annotations.accessor = { property = true }` maps annotated synchronous, zero-argument instance reads to readonly fields or getters. Explicit annotations are checked; getters without a return annotation are not type-inferred. Use `field_suffixes.Duration = "Ms"` to suffix fields by logical type and `names = { Error = "ApiError", "Error.message" = "serverMessage" }` for scoped exceptions. `variadic_before_options = "$list<{T}>"` converts non-final variadics only after trailing arguments have been expanded. `open_enums = true` allows enum fields to include `| (string & {})` without relaxing the required literal values.

Use `annotations.factory = { static = true }` for static constructors. `annotations.native = { no_fallback = true }` suppresses the fallback options parameter for calls with their own arguments; leading and trailing parameters still apply.

In a Rust profile, `awaitable = "request"` checks synchronous factories (`&self` for methods) and `IntoFuture::Output`. For an async call ending in builder options, the compiler looks for `MethodRequest` or `MethodOwnerRequest` among the configured owners. Set `builders."Owner.method" = "OtherRequest"` for exceptions. If neither matches, the normal async return remains in effect. The `$request<Output, Builder>` representation must render its second argument. Factories sharing a builder must agree on the output expression.

Non-generic `extern` types use their literal names if there is no vocabulary or profile mapping. A known semantic type with a missing language mapping still fails. Object options use the same field casing, scoped names, type suffixes and representations as ordinary fields. Explicit option overrides take precedence. In TypeScript, extension fields and shared `T?` fields check the optional marker. Mark shared fields `@required` to forbid `?` even when presence cannot be inferred from the source language. `public_names` is a full-match regex for public functions, methods and fields. In TypeScript, `symbol_keys` also permits Symbol methods and the listed `Symbol.for` keys. `all_optional` lists types where every public field must be optional.

For cancellation use `option_fields.signal = { type = "AbortSignal", optional = true }` under the profile. The checker follows each cancellable call's options group (including derived methods), or the fallback when no group is configured. Its first expanded parameter must be a named options object; later parameters such as cursors are ignored. Empty groups and `no_fallback` calls without dedicated options add no requirement. A shared options type is checked once, including inherited fields.

Use `[profiles.typescript.fields.cancellation]` with `owners = 'RequestOptions$'`, `name = 'signal'`, `type = 'AbortSignal'` and `optional = true` to require an optional instance field on each matching public type. `validate_on = 'Options$'` additionally checks its shape on other matching types that expose it.

Use `Ref<Book>` only where a handle is expected. For example, `List<Ref<Book>>` maps to `[]*Book` in Go, `readonly Book[]` in TypeScript and `Vec<Book>` in Rust. `Ref` does not imply a Rust borrow or change other uses of `Book`.

`@cancellable` enables cancellation inputs. `@accessor` keeps a value read as a method unless the profile maps it to a property. Other annotations are policy-defined. `@paged async fn list() -> Book` can require both a stream and a page operation without hardcoding either in the grammar:

```toml
[annotations.paged]
options = "$filters"
returns = "$stream<{T}>"
derive = {name="{name}_page", options="$page_options", returns="$result<$page<{T}>>"}
```

`options` names a semantic parameter group and replaces `fallback`. A derived method inherits arguments and options unless overridden; its name is converted using the profile's casing. `returns` replaces the default result wrapper; `_` leaves the result open. `{T}` is the result after type, failure and async representations. A call annotation can take one identifier: for `@paged(book)`, `options = "${arg}_filters"` selects `$book_filters`. `[profiles.LANGUAGE.annotations.NAME]` replaces a shared annotation for one profile. Supply the referenced groups and representations in the policy. Profiles do not add parsers for new SDK languages.

### Shared configuration inputs

Declare the settings once, separate from their calling convention:

```text
@options type PublishOptions {
    displayName: Text?
}
type Catalog { async fn publish(options: PublishOptions?) }
```

```toml
extends = ["builtin:go", "builtin:rust", "builtin:typescript"]

[profiles.rust.options.PublishOptions]
strategy = "builder"
owners = ["PublishRequest", "BeginPublishRequest"]
```

`builtin:go` translates the parameter name `options` to `opts` for both ordinary and functional options. It infers `...PublishOption` and `WithPublishDisplayName(string) PublishOption` from `PublishOptions`. Override `prefix`, `returns`, or `argument` under `[profiles.go.options.PublishOptions]` only when they differ. Go preserves explicit capitals and uses common initialisms (`clientId` → `ClientID`). A Go extension can declare native spellings locally, e.g. `extern type Transport { go: "*http.Client" }`.

Rust takes no options parameter and checks `display_name` returning `Self` on **every** listed builder. TypeScript defaults to an object with `displayName?: string`, checked through inheritance. The final argument's `?` is separate from each field's `?`. An explicit options argument replaces fallback options but still receives `option_fields` checks. Functional and builder strategies support optional settings; put required inputs in ordinary parameters.

`profiles.LANGUAGE.options.NAME.fields.INPUT` may override the concrete `name`, `type`, object `owner`, function `returns`, or setter `signature`. For an exceptional Go signature, `declaration = "withPlatform"` binds the capability to a checked function declaration in a `.mlang` extension. `types` in one options strategy overrides field type spellings locally. Declared options use the capability engine; legacy `[[capability]]` policies are still supported.

`builtin:python` uses snake_case, properties for `@accessor`, `__version__` for `const version` and keyword options. A final `@options` parameter expands into named, keyword-capable parameters. Fields may appear in any order after the ordinary arguments. `displayName: Text?` expects `display_name: str` with a default; `?` does not imply a nullable annotation. Positional-only parameters and `**kwargs` cannot satisfy a named option. The full signature is still checked, including extra parameters. To check constructor options, declare `extend Client { fn init(options: ClientOptions?) }` in the Python extension.

The default Python surface uses `def` and `Iterator[T]`. For an asyncio surface, use a separate scan with:

```toml
extends = ["builtin:python"]

[profiles.python]
async_keyword = true

[representations.stream]
python = "AsyncIterator[{T}]"
```

With Python's `keywords` strategy, `options: ListOptions?` also expands an ordinary, non-generic record ending in `Options` into keywords. A following `pageCursor` remains a separate `page_cursor` parameter. The record class is required only if the contract also uses it as a value. Other profiles still check the declared record.

Use `fn commandToken(name: Text, args: Argv)` for a command argument vector. `Argv` is a final parameter, without `?` or `...`. It maps to `args ...string` in Go, `args?: readonly string[]` in TypeScript, `*args: str` in Python and `args: &[&str]` in Rust. Use `...args: Text` for ordinary rest arguments.

### Calls with explicit options and cursors

`@cancellable async fn listPage(options: ListOptions?, pageCursor: Cursor?) -> Result<Page<Item>>` keeps argument order and optionality in the contract. A parameter named `options` or `opts` with a type ending in `Options` carries cancellation instead of adding fallback options. Use an annotation's `options_parameter` to select another name. A profile can set `argument_names.pageCursor = "cursor"`, `parameter_types.Cursor = "Option<&str>"` and `borrow_before.options = "Cursor"` to borrow filters only when followed by a cursor. `rest_array = "$list<{T}>"` converts a final variadic into an array, omittable in TypeScript. Go semantic return checks accept named results without changing the raw source spelling used in inventory and regex checks.

`strategy = "positional"` on Go or Rust options expands fields in declaration order. Use field `name` and `type` overrides for native signatures, and `variadic = "fieldName"` for a final rest argument. The SDK need not declare the logical options type.

Inventory JSON includes `required_by` for symbols selected by explicit presence requirements or capability bindings, and `required_values` for enums. These indicate coverage, not passing assertions. Run lint separately.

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
| `kind` | `type`, `enum`, `constant`, `variable`, `embedding`, `field`, `method`, `function`, `implementation` or `import` |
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
- Python: `Enum`, `StrEnum`, `IntEnum`, subclasses of these bases in scanned modules, and `Literal` assignments. `auto()` and computed expressions aren't evaluated.

## Rust package visibility

With a crate root, direct aliases such as `pub type Book = Handle<BookInfo>` expose public methods from `impl<T> Handle<T>`. Standalone parameter and return annotations equal to `T` become `BookInfo`. This does not resolve nested occurrences, alias chains, trait bounds or specialized impls. Raw field identifiers such as `r#type` are checked as `type`.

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

The local module graph follows relative named and namespace imports, aliases, re-exports, star barrels and named class/interface bases. Inherited members appear on their public owner at the derived type's location. Local overrides win. Standalone generic parameters in inherited fields, parameters and returns are substituted through `extends` chains. The resolver is not the TypeScript compiler: external packages, path aliases, wildcard package entry maps, namespace re-exports (`export * as`), inferred types and nested generic substitution aren't resolved. Use explicit entry points for complex packages.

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

Python resolves inherited members through local classes and direct imports within the scan. It collects `self` assignments in `__init__` and directly called instance helpers, using annotations, typed parameters and simple constructor calls for field types. A required signature can match any declared `@overload`; the implementation is not a separate public signature. When a required contract type is absent, its missing members aren't reported separately.

Dynamic imports, local imports in functions and generated runtime members aren't resolved. Unsupported extensions are ignored. Directory scans skip `.git`, `node_modules`, `vendor`, `target`, `.venv` and `__pycache__`.

## Extend the workspace

- `crates/core`: shared `Source`, `Symbol`, `Parameter`, `Diagnostic`, `Rule` and `Linter`.
- `crates/languages`: grammar dispatch and adapters. Add a language to `Language`, register its extension and grammar, then map its tree to symbols.
- `crates/rules`: TOML compiler. For checks beyond the schema, implement `mlang_core::Rule::check` over the full source slice and call `linter.add(MyRule)` after `mlang_rules::compile`. Native rules require rebuilding the host; TOML rules don't.
- `crates/cli`: file discovery, reporting and exit codes. Cross-language tests live in `crates/cli/tests`.

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```
