use mlang_core::Language;
use mlang_languages::parse;
use mlang_rules::load;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new(source: &str, policy: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "mlang-idl-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join("model")).unwrap();
        fs::write(path.join("model/api.mlang"), source).unwrap();
        fs::write(
            path.join("model/base.toml"),
            format!("contracts=['api.mlang']\n{policy}"),
        )
        .unwrap();
        fs::write(path.join("policy.toml"), "extends=['model/base.toml']").unwrap();
        Self(path)
    }
    fn path(&self) -> PathBuf {
        self.0.join("policy.toml")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn single_contract_four_profiles() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/idl");
    let policy = load(&root.join("mlang.toml")).unwrap();
    for (lang, ext, from, to) in [
        (
            Language::Go,
            "go",
            "ctx context.Context, id string",
            "id string, ctx context.Context",
        ),
        (Language::Typescript, "ts", "options?:", "options:"),
        (Language::Rust, "rs", "&str", "String"),
        (Language::Python, "py", "id: str", "id: int"),
    ] {
        let source = fs::read_to_string(root.join(format!("api.{ext}"))).unwrap();
        let files = [parse("api".into(), lang, &source).unwrap()];
        policy.validate_languages(&files).unwrap();
        let hits = policy.linter.lint(&files);
        assert!(hits.is_empty(), "{hits:?}");
        assert!(
            policy
                .inventory(&files)
                .iter()
                .any(|d| d.signature_rules.iter().any(|id| id == "idl.Catalog.get"))
        );
        let bad = [parse("api".into(), lang, &source.replace(from, to)).unwrap()];
        let hits = policy.linter.lint(&bad);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].message.contains("common.mlang:"));
    }
}

#[test]
fn derived_calls_and_trailing_cancellation() {
    let fixture = Fixture::new(
        "extern type Text\ntype Store { @paged(filters) async fn list(id: Text) -> Text }",
        r#"
[casing]
typescript='camelCase'
[profiles.typescript]
extensions=['extra.mlang']
suffix='Async'
types.Text='string'
after=[{name='cancel',type='Token',optional=true}]
fallback=[{type='RequestOptions',optional=true}]
[parameters.filters]
typescript=[{type='Filters',optional=true}]
[parameters.page]
typescript=['$filters',{type='string',optional=true}]
[annotations.paged]
cancellable=true
options='${arg}'
returns='Stream<{T}>'
derive={name='{name}_page', options='$page', returns='Page<{T}>'}
"#,
    );
    fs::write(
        fixture.0.join("model/extra.mlang"),
        "extend Store { fn cached() -> Text }",
    )
    .unwrap();
    let p = load(&fixture.path()).unwrap();
    let code = "export interface Store { cached(): string; listAsync(id:string, f?:Filters, cancel?:Token):Stream<string>; listPageAsync(id:string, f?:Filters, cursor?:string, cancel?:Token):Page<string> }";
    let lint = |src: &str| {
        p.linter
            .lint(&[parse("index.ts".into(), Language::Typescript, src).unwrap()])
    };
    let hits = lint(code);
    assert!(hits.is_empty(), "{hits:?}");
    for bad in [
        code.replace("listPageAsync", "listMore"),
        code.replace(
            "cursor?:string, cancel?:Token",
            "cancel?:Token, cursor?:string",
        ),
        code.replace("cached()", "cached(t:Token)"),
    ] {
        assert_eq!(lint(&bad).len(), 1);
    }
    let other = [parse("x.rs".into(), Language::Rust, "pub struct Store;").unwrap()];
    assert!(p.validate_languages(&other).is_err());
}

#[test]
fn nested_spreads_aliases_and_values() {
    let fixture = Fixture::new(
        "extern type Text\nenum State { Ready = \"ready\" }\n@ref template Record<T> { value: T }\ntemplate Entry<T> { ...Record<T> }\ntype Book { ...Entry<Text> }\ntype Client { book: Book }",
        r#"
[casing]
go='PascalCase'
[profiles.go]
types.Text='string'
[annotations.ref]
representation='*{T}'
"#,
    );
    let p = load(&fixture.path()).unwrap();
    let src = "package test\ntype State string\nconst Ready State = \"ready\"\ntype Book struct{ Value string }\ntype Client struct{ Book *Book }\n";
    let lint = |s: &str| {
        p.linter
            .lint(&[parse("test.go".into(), Language::Go, s).unwrap()])
    };
    assert!(lint(src).is_empty());
    assert_eq!(
        lint(
            &src.replace("ready", "Ready")
                .replace("*Book", "Book")
                .replace("Value string", "Value int")
        )
        .len(),
        3
    );
}

#[test]
fn typescript_conventions_distinguish_values_from_operations() {
    let fixture = Fixture::new(
        r#"
extern type Text
extern type Duration
enum Kind { one two }
type Error { message: Text code: Kind }
type Record {
    message: Text
    cooldown: Duration
    @accessor fn count() -> Duration
    @accessor fn label() -> Text
    fn info() -> Text
    @cancellable async fn status() -> Text
    @cancellable async fn add(...keys: Text)
}
"#,
        r#"
[types.text]
typescript='string'
[types.duration]
typescript='number'
[representations.list]
parameters=['T']
typescript='readonly {T}[]'
[profiles.typescript]
annotations.cancellable={cancellable=true}
annotations.accessor={property=true}
names={Error='ApiError', 'Error.message'='serverMessage'}
field_suffixes.Duration='Ms'
open_enums=true
variadic_before_options='$list<{T}>'
fallback=[{type='Options',optional=true}]
async_result='Promise<{T}>'
"#,
    );
    let policy = load(&fixture.path()).unwrap();
    let source = r#"
export type Kind = 'one' | 'two' | (string & {});
export class Base { readonly code?: Kind | (string & {}); }
export class ApiError extends Base { readonly serverMessage: string; }
export class Record {
    message: string; cooldownMs: number; readonly count: number;
    get label() { return 'hi'; }
    info(): string { return 'info'; }
    status(o?: Options): Promise<string> { throw 0; }
    add(keys: readonly string[], o?: Options): void {}
}"#;
    let check = |s: &str| {
        policy
            .linter
            .lint(&[parse("index.ts".into(), Language::Typescript, s).unwrap()])
    };
    let hits = check(source);
    assert!(hits.is_empty(), "{hits:?}");
    for (from, to) in [
        ("serverMessage:", "message:"),
        ("cooldownMs:", "cooldown:"),
        ("readonly count:", "count:"),
        ("get label()", "get label(): number"),
        ("info(): string", "get info(): string"),
        ("readonly string[]", "readonly number[]"),
        ("'two'", "'three'"),
        ("Kind | (string & {})", "string"),
    ] {
        let hits = check(&source.replace(from, to));
        assert_eq!(hits.len(), 1, "{from} -> {to}: {hits:?}");
    }
}

#[test]
fn inherited_types_follow_base_arguments_and_overrides() {
    let fixture = Fixture::new(
        "type Info {} type Volume { fn info() -> Info }",
        "[profiles.typescript]",
    );
    let policy = load(&fixture.path()).unwrap();
    let check = |body: &str| {
        let mut project = mlang_languages::Project::default();
        project
            .add(
                "base.ts".into(),
                Language::Typescript,
                "export abstract class Base<T extends object, C> { info(): T { throw 0; } }",
            )
            .unwrap();
        project.add("index.ts".into(),Language::Typescript,&format!("import {{Base}} from './base.js'; export interface Info {{}} class Middle<U> extends Base<U, Other> {{}} export class Volume extends Middle<Info> {{ {body} }}")).unwrap();
        policy
            .linter
            .lint(&project.finish(None, &["index.ts".into()]).unwrap())
    };
    assert!(check("").is_empty());
    let failures = check("info(): Wrong {throw 0;}");
    assert_eq!(failures.len(), 1);
    assert!(failures[0].message.contains("found `Wrong`"));
}

#[test]
fn native_methods_skip_fallback_but_keep_their_signature() {
    let fixture = Fixture::new(
        "type Client { @factory fn local() -> Client @native async fn open() -> Client }",
        r#"
[profiles.typescript]
annotations.factory = { static = true }
annotations.native = { no_fallback = true }
fallback = [{type="Options", optional=true}]
async_result = "Promise<{T}>"
"#,
    );
    let p = load(&fixture.path()).unwrap();
    let code = "export class Client { static local(): Client { throw 0 } async open(): Promise<Client> { throw 0 } }";
    let lint = |s: &str| {
        p.linter
            .lint(&[parse("api.ts".into(), Language::Typescript, s).unwrap()])
    };
    assert!(lint(code).is_empty());
    for bad in [
        code.replace("static ", ""),
        code.replace("open()", "open(o?:Options)"),
        code.replace("Promise<Client>", "Promise<void>"),
    ] {
        assert_eq!(lint(&bad).len(), 1);
    }
}

#[test]
fn awaitable_factories_share_one_checked_implementation() {
    let contract = "type Item {} type Store { @submit async fn open() -> Item @submit async fn reopen() -> Item }";
    let profile = r#"
[representations.request]
parameters=['Output','Builder']
rust='{Builder}'
[representations.result]
parameters=['T']
rust='Result<{T}>'
[profiles.rust]
awaitable='request'
annotations.submit={returns='$request<$result<{T}>, OpenRequest>'}
"#;
    let fixture = Fixture::new(contract, profile);
    let policy = load(&fixture.path()).unwrap();
    let src = "pub struct Item; pub struct Store; pub struct OpenRequest; impl Store {pub fn open(&self) -> OpenRequest {todo!()} pub fn reopen(&self) -> OpenRequest {todo!()}} impl IntoFuture for OpenRequest {type Output = Result<Item>; }";
    let lint = |s: &str| {
        policy
            .linter
            .lint(&[parse("api.rs".into(), Language::Rust, s).unwrap()])
    };
    let hits = lint(src);
    assert!(hits.is_empty(), "{hits:?}");
    for bad in [
        src.replace("fn open(", "async fn open("),
        src.replace("reopen(&self)", "reopen(self)"),
        src.replace("Result<Item>", "Result<Other>"),
        src.replace("IntoFuture", "Other"),
    ] {
        assert_eq!(lint(&bad).len(), 1, "{bad}");
    }
    let conflict = Fixture::new(
        &contract.replace("reopen() -> Item", "reopen() -> Store"),
        profile,
    );
    let err = load(&conflict.path()).err().expect("conflicting output");
    assert!(format!("{err:#}").contains("conflicting IntoFuture"));
}

#[test]
fn profile_constraints_cover_inheritance_and_only_allowed_symbol_keys() {
    let fixture = Fixture::new(
        "extern type Native type Client { fn read() -> Native }",
        r#"
[profiles.typescript]
native_types=['Native']
public_names='[a-z][A-Za-z0-9]*'
symbol_keys=['nodejs.util.inspect.custom']
all_optional=['CreateOptions']
[profiles.typescript.fields.cancellation]
owners='^CreateOptions$'
validate_on='Options$'
name='signal'
type='AbortSignal'
optional=true
"#,
    );
    let p = load(&fixture.path()).unwrap();
    let src = r#"export interface BaseOptions {signal?: AbortSignal} export interface CreateOptions extends BaseOptions { label?: string } export class Client {read(): Native {throw 0} [Symbol.for('nodejs.util.inspect.custom')]() {} }"#;
    let lint = |s: &str| {
        p.linter
            .lint(&[parse("index.ts".into(), Language::Typescript, s).unwrap()])
    };
    let hits = lint(src);
    assert!(hits.is_empty(), "{hits:?}");
    for (from, to) in [
        ("label?:", "label:"),
        ("extends BaseOptions", ""),
        ("AbortSignal", "string"),
        ("nodejs.util.inspect.custom", "other"),
        ("label?", "bad_name?"),
    ] {
        assert!(!lint(&src.replace(from, to)).is_empty(), "{from}");
    }
}

#[test]
fn async_options_are_inferred_from_actual_groups_not_names() {
    let f = Fixture::new(
        "type Store { @cancellable async fn read() @custom @cancellable async fn export() @native async fn skip() @required count: _ }",
        r#"
[profiles.typescript]
extensions=['native.mlang']
annotations.cancellable={cancellable=true}
fallback=[{type='Context', optional=true}]
option_fields.signal={type='AbortSignal',optional=true}
annotations.native={no_fallback=true}
annotations.custom={options='$page'}
[parameters.page]
typescript=[{type='Settings', optional=true},{type='string',optional=true}]
"#,
    );
    fs::write(
        f.0.join("model/native.mlang"),
        "extern type Widget\nextend Store { fn make() -> Widget }",
    )
    .unwrap();
    let p = load(&f.path()).unwrap();
    let src = "export interface Context {signal?: AbortSignal} export interface Settings extends Context {} export interface CreateUnrelatedOptions {} export interface Store { count: number; read(c?:Context):void; export(s?:Settings,cursor?:string):void; skip():void; make():Widget }";
    let lint = |s: &str| {
        p.linter
            .lint(&[parse("api.ts".into(), Language::Typescript, s).unwrap()])
    };
    let hits = lint(src);
    assert!(hits.is_empty(), "{hits:?}");
    for (a, b) in [
        ("extends Context", ""),
        ("count:", "count?:"),
        ("signal?:", "signal:"),
        ("AbortSignal", "string"),
        ("make():Widget", "make():Other"),
    ] {
        assert!(!lint(&src.replace(a, b)).is_empty(), "{a}");
    }
}

#[test]
fn builtin_typescript_merges_overrides_without_losing_protocols() {
    let f = Fixture::new(
        "type Error { message: Text } extern type Text type Store { @accessor fn label() -> Text @cancellable async fn read() -> Text @native async fn asyncDispose() }",
        r#"
extends=['builtin:typescript']
[types.text]
typescript='string'
[profiles.typescript.names]
Error='ApiError'
'Error.message'='serverMessage'
"#,
    );
    let p = load(&f.path()).unwrap();
    let code = "export interface RequestOptions {signal?: AbortSignal} export interface ApiError {serverMessage:string} export interface Store {readonly label:string; read(options?:RequestOptions): Promise<string>; [Symbol.asyncDispose]():Promise<void>}";
    let lint = |src: &str| {
        p.linter
            .lint(&[parse("index.ts".into(), Language::Typescript, src).unwrap()])
    };
    let hits = lint(code);
    assert!(hits.is_empty(), "{hits:?}");
    for (old, new) in [
        ("serverMessage", "message"),
        ("AbortSignal", "number"),
        ("Promise<string>", "string"),
        ("readonly ", ""),
        ("[Symbol.asyncDispose]", "asyncDispose"),
    ] {
        assert!(!lint(&code.replace(old, new)).is_empty(), "{old}");
    }
    fs::write(
        f.path(),
        "extends=['model/base.toml']\n[profiles.typescript]\nfallback=[]",
    )
    .unwrap();
    let p = load(&f.path()).unwrap();
    assert!(
        p.linter
            .lint(&[parse(
                "index.ts".into(),
                Language::Typescript,
                &code.replace("options?:RequestOptions", "")
            )
            .unwrap()])
            .is_empty()
    );
    fs::write(f.path(), "extends=['builtin:typo']").unwrap();
    assert!(load(&f.path()).is_err());
}

#[test]
fn parameter_names_come_from_the_contract_unless_wildcarded() {
    let f = Fixture::new(
        "extern type Text type Client { fn lookup(secretID: Text, _: Text, _: Text) }",
        r#"
[casing]
go='PascalCase'
typescript='camelCase'
rust='snake_case'
[profiles.go]
types.Text='string'
[profiles.typescript]
types.Text='string'
[profiles.rust]
types.Text='String'
"#,
    );
    let policy = load(&f.path()).unwrap();
    for (lang, name, code) in [
        (
            Language::Go,
            "secretID",
            "package api\ntype Client interface {\n Lookup(secretID string, a string, b string)\n}\n",
        ),
        (
            Language::Typescript,
            "secretId",
            "export interface Client { lookup(secretId:string, a:string, b:string):void }",
        ),
        (
            Language::Rust,
            "secret_id",
            "pub struct Client; impl Client { pub fn lookup(&self, secret_id:String, a:String, b:String) {} }",
        ),
    ] {
        let lint = |s: &str| policy.linter.lint(&[parse("api".into(), lang, s).unwrap()]);
        let hits = lint(code);
        assert!(hits.is_empty(), "{hits:?}");
        let hits = lint(&code.replace(name, "name"));
        assert_eq!(hits.len(), 1);
        assert!(hits[0].message.contains(&format!("expected name `{name}`")));
    }
}

#[test]
fn synchronous_unit_and_nullable_arguments_are_distinct_from_async_results() {
    let f = Fixture::new(
        "extern type Nullable<T> type Store {} fn reset(store: Nullable<Store>?)",
        r#"
[profiles.go]
[profiles.typescript]
[profiles.rust]
[casing]
go='PascalCase'
[representations.nullable]
parameters=['T']
go='*{T}'
typescript='{T} | null'
rust='Option<{T}>'
"#,
    );
    let p = load(&f.path()).unwrap();
    for (lang, src, wrong) in [
        (
            Language::Go,
            "package test\ntype Store struct{}\nfunc Reset(store *Store) {}\n",
            "package test\ntype Store struct{}\nfunc Reset(store *Store) error {return nil}\n",
        ),
        (
            Language::Rust,
            "pub struct Store; pub fn reset(store: Option<Store>) {}",
            "pub struct Store; pub fn reset(store: Option<Store>) -> Result<()> {todo!()}",
        ),
        (
            Language::Typescript,
            "export interface Store {} export function reset(store?: Store | null): void {}",
            "export interface Store {} export function reset(store?: Store | null): Promise<void> {throw 0}",
        ),
    ] {
        let lint = |s: &str| p.linter.lint(&[parse("sdk".into(), lang, s).unwrap()]);
        let hits = lint(src);
        assert!(hits.is_empty(), "{hits:?}");
        assert_eq!(lint(wrong).len(), 1);
        if lang == Language::Typescript {
            assert_eq!(lint(&src.replace(" | null", "")).len(), 1);
            assert_eq!(lint(&src.replace("?:", ":")).len(), 1);
        }
    }
}

#[test]
fn options_are_shared_across_functions_objects_and_each_builder() {
    let profile = r#"
[annotations.cancellable]
cancellable=true
[casing]
go='PascalCase'
typescript='camelCase'
rust='snake_case'
[types.text]
go='string'
typescript='string'
rust='String'
[profiles.go]
before=[{type='context.Context'}]
options.Config={strategy='functional',prefix='With',returns='Option'}
[profiles.typescript]
fallback=[{type='RequestOptions',optional=true}]
option_fields.signal={type='AbortSignal', optional=true}
[profiles.rust]
options.Config={strategy='builder',owners=['Start','BeginStart']}
"#;
    let contract = "extern type Text @options type Config { displayName: Text? } type Client { @cancellable async fn start(options: Config?) }";
    let fixture = Fixture::new(contract, profile);
    let p = load(&fixture.path()).unwrap();
    let changed = Fixture::new(
        &contract.replace("displayName: Text?", "displayName: Text? gpu: Text?"),
        profile,
    );
    let stricter = load(&changed.path()).unwrap();
    for (lang, src, wrong, count) in [
        (
            Language::Go,
            "package test\ntype Client interface { Start(ctx context.Context, options ...Option) }\nfunc WithDisplayName(s string) Option {panic(0)}\n",
            "WithDisplayName",
            1,
        ),
        (
            Language::Typescript,
            "export interface Base {signal?: AbortSignal} export interface Config extends Base {displayName?: string} export interface Client {start(options?: Config):void}",
            "displayName",
            1,
        ),
        (
            Language::Rust,
            "pub struct Client; impl Client {pub fn start(&self){}} pub struct Start; pub struct BeginStart; impl Start {pub fn display_name(self, name:String)->Self {self}} impl BeginStart {pub fn display_name(self, name:String)->Self {self}}",
            "display_name",
            2,
        ),
    ] {
        let files = [parse("api".into(), lang, src).unwrap()];
        let hits = p.linter.lint(&files);
        assert!(hits.is_empty(), "{hits:?}");
        let missing = stricter.linter.lint(&files);
        assert_eq!(missing.len(), count, "{missing:?}");
        assert!(missing.iter().all(|d| d.message.contains("gpu")));
        let bad = [parse("api".into(), lang, &src.replacen(wrong, "other", 1)).unwrap()];
        assert_eq!(p.linter.lint(&bad).len(), 1);
    }
}

#[test]
fn object_field_optionality_is_independent_of_argument_optionality() {
    let fixture = Fixture::new(
        "extern type Text @options type Config { name: Text label: Text? } type Client {async fn start(options: Config?)}",
        "[profiles.typescript]\ntypes.Text='string'",
    );
    let p = load(&fixture.path()).unwrap();
    let src = "export interface Config {name:string; label?:string} export interface Client {start(options?:Config):void}";
    let lint = |s: &str| {
        p.linter
            .lint(&[parse("index.ts".into(), Language::Typescript, s).unwrap()])
    };
    assert!(lint(src).is_empty());
    for (from, to) in [
        ("name:", "name?:"),
        ("label?:", "label:"),
        ("options?:", "options:"),
    ] {
        assert_eq!(lint(&src.replace(from, to)).len(), 1);
    }
}

#[test]
fn explicit_page_arguments_preserve_cancellation_and_cursor_order() {
    let f = Fixture::new(
        "extern type Text type Filters {} type Store { @page async fn page(options: Filters?, pageCursor: Text?) }",
        r#"
[profiles.typescript]
types.Text='string'
fallback=[{type='RequestOptions',optional=true}]
option_fields.signal={type='AbortSignal',optional=true}
annotations.page.options_parameter='options'
annotations.page.cancellable=true
"#,
    );
    let policy = load(&f.path()).unwrap();
    let src = "export interface Filters {signal?: AbortSignal} export interface Store { page(options?:Filters,pageCursor?:string):void }";
    let lint = |s: &str| {
        policy
            .linter
            .lint(&[parse("api.ts".into(), Language::Typescript, s).unwrap()])
    };
    assert!(lint(src).is_empty());
    for (a, b) in [
        ("signal?: AbortSignal", ""),
        ("pageCursor?:", "pageCursor:"),
        (",pageCursor?:string", ""),
        (
            "options?:Filters,pageCursor?:string",
            "pageCursor?:string,options?:Filters",
        ),
    ] {
        assert!(!lint(&src.replace(a, b)).is_empty(), "{a}");
    }
}

#[test]
fn uncancellable_calls_and_positional_options_lower_independently() {
    let f = Fixture::new(
        "extern type Text @options type Filter { position: Text? keys: Text? } type Store { @cancellable async fn read(options: Filter?) -> Result<Void> fn close() -> Result<Void> }",
        r#"
[casing]
go='PascalCase'
[profiles.go]
types.Text='string'
before=[{type='context.Context'}]
void='error'
annotations.cancellable.cancellable=true
options.Filter={strategy='positional',variadic='keys',fields.position.name='from'}
"#,
    );
    let policy = load(&f.path()).unwrap();
    let src = "package test\ntype Store interface {\nRead(ctx context.Context, from string, keys ...string) error\nClose() error\n}\n";
    let lint = |s: &str| {
        policy
            .linter
            .lint(&[parse("sdk.go".into(), Language::Go, s).unwrap()])
    };
    assert!(lint(src).is_empty());
    for (a, b) in [
        ("...string", "string"),
        ("Close()", "Close(ctx context.Context)"),
        ("from string, ", ""),
    ] {
        assert_eq!(lint(&src.replace(a, b)).len(), 1);
    }
    let files = [parse("sdk.go".into(), Language::Go, src).unwrap()];
    assert!(
        policy
            .inventory(&files)
            .iter()
            .all(|decl| !decl.required_by.is_empty())
    );
}

#[test]
fn option_objects_share_field_names_units_and_type_representations() {
    let fixture = Fixture::new(
        r#"
extern type Duration
extern type Platform
extern type List<T>
@options type Settings { timeout: Duration? platforms: List<Platform>? platform: Platform? }
type Snapshot { timeout: Duration platforms: List<Platform> }
"#,
        r#"
extends=['builtin:typescript']
[types.duration]
typescript='number'
[profiles.typescript.names]
'Settings.platform'='target'
"#,
    );
    let policy = load(&fixture.path()).unwrap();
    let src = "export interface Settings {timeoutMs?: number; platforms?: readonly Platform[]; target?: Platform} export interface Snapshot {timeoutMs: number; platforms: readonly Platform[]}";
    let lint = |s: &str| {
        policy
            .linter
            .lint(&[parse("index.ts".into(), Language::Typescript, s).unwrap()])
    };
    let hits = lint(src);
    assert!(hits.is_empty(), "{hits:?}");
    for (a, b) in [
        ("timeoutMs?", "timeoutSeconds?"),
        ("readonly Platform[]", "Platform[]"),
        ("target?: Platform", "target?: string"),
        ("target?", "platform?"),
    ] {
        let hits = lint(&src.replacen(a, b, 1));
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].rule.starts_with("idl.options.settings."));
    }
}

#[test]
fn argv_uses_native_command_arguments() {
    let fixture = Fixture::new(
        "fn run(name: Text, args: Argv)",
        "extends=['builtin:go','builtin:typescript','builtin:rust','builtin:python']",
    );
    let policy = load(&fixture.path()).unwrap();
    for (lang, code, from, to) in [
        (
            Language::Go,
            "package api\nfunc Run(name string, args ...string) {}\n",
            "...string",
            "[]string",
        ),
        (
            Language::Typescript,
            "export function run(name: string, args: readonly string[] = []): void {}",
            " = []",
            "",
        ),
        (
            Language::Typescript,
            "export function run(name: string, args?: readonly string[]): void {}",
            "readonly ",
            "",
        ),
        (
            Language::Python,
            "def run(name: str, *args: str) -> None: ...\n",
            "*args",
            "args",
        ),
        (
            Language::Rust,
            "pub fn run(name: String, args: &[&str]) {}",
            "&[&str]",
            "&[String]",
        ),
    ] {
        let lint = |src: &str| {
            policy
                .linter
                .lint(&[parse("api".into(), lang, src).unwrap()])
        };
        let hits = lint(code);
        assert!(hits.is_empty(), "{lang:?}: {hits:?}");
        assert_eq!(lint(&code.replace(from, to)).len(), 1, "{lang:?}");
    }
}

#[test]
fn argv_is_a_plain_final_parameter() {
    for bad in [
        "args: Argv?",
        "...args: Argv",
        "args: Argv<Text>",
        "args: Argv, extra: Text",
    ] {
        let f = Fixture::new(&format!("fn run({bad})"), "extends=['builtin:go']");
        assert!(load(&f.path()).is_err(), "{bad}");
    }
}

#[test]
fn typescript_rest_uses_the_declared_element_type() {
    let f = Fixture::new(
        "extern type Text type Store { fn add(...args: Text) -> Text }",
        "extends=['builtin:typescript']\n[types.text]\ntypescript='string'",
    );
    let p = load(&f.path()).unwrap();
    for (args, valid) in [
        ("...args: string[]", true),
        ("args: string[]", false),
        ("...args: number[]", false),
        ("...args: string[][]", false),
    ] {
        let code = format!("export interface Store {{ add({args}):string }}");
        let hits = p
            .linter
            .lint(&[parse("index.ts".into(), Language::Typescript, &code).unwrap()]);
        assert_eq!(hits.is_empty(), valid, "{args}: {hits:?}");
    }
}

#[test]
fn result_async_and_cancellation_are_independent() {
    let f = Fixture::new(
        r#"
        type Connection {
            async fn close() -> Result<Void>
            fn validate() -> Result<Void>
            async fn drain()
            @cancellable fn listen()
        }
    "#,
        r#"
extends=['builtin:typescript']
[annotations]
cancellable={cancellable=true}
[casing]
go='PascalCase'
[profiles.go]
before=[{type='context.Context'}]
void='error'
[profiles.rust]
async_keyword=true
void='Result<()>'
"#,
    );
    let policy = load(&f.path()).unwrap();
    for (lang, src, changes) in [
        (
            Language::Go,
            "package test\ntype Connection interface {\n Close() error\n Validate() error\n Drain()\n Listen(ctx context.Context)\n}\n",
            [
                ("Close() error", "Close()"),
                ("Drain()", "Drain() error"),
                ("Listen(ctx context.Context)", "Listen()"),
                ("Close() error", "Close(ctx context.Context) error"),
            ],
        ),
        (
            Language::Typescript,
            "export interface RequestOptions {signal?: AbortSignal} export interface Connection { close(): Promise<void>; validate(): void; drain(): Promise<void>; listen(options?: RequestOptions):void }",
            [
                ("close(): Promise<void>", "close(): void"),
                ("validate(): void", "validate(): Promise<void>"),
                ("close()", "close(options?: RequestOptions)"),
                ("listen(options?: RequestOptions)", "listen()"),
            ],
        ),
        (
            Language::Rust,
            "pub struct Connection; impl Connection {pub async fn close(&self)->Result<()> {todo!()} pub fn validate(&self)->Result<()> {todo!()} pub async fn drain(&self) {} pub fn listen(&self) {} }",
            [
                ("async fn close", "fn close"),
                ("fn validate", "async fn validate"),
                ("async fn drain", "fn drain"),
                ("close(&self)->Result<()>", "close(&self)"),
            ],
        ),
    ] {
        let lint = |s: &str| policy.linter.lint(&[parse("api".into(), lang, s).unwrap()]);
        let hits = lint(src);
        assert!(hits.is_empty(), "{hits:?}");
        for (from, to) in changes {
            let hits = lint(&src.replace(from, to));
            assert_eq!(hits.len(), 1, "{lang:?} {to}: {hits:?}");
        }
    }
}

#[test]
fn promise_and_result_wrappers_compose_without_cancellation() {
    let f = Fixture::new(
        "type Item {} type Store { fn close() -> Result<Void> async fn read() -> Result<Item> }",
        "extends=['builtin:typescript']",
    );
    let p = load(&f.path()).unwrap();
    let src =
        "export interface Item {} export interface Store { close(): void; read(): Promise<Item> }";
    let lint = |s: &str| {
        p.linter
            .lint(&[parse("api.ts".into(), Language::Typescript, s).unwrap()])
    };
    assert!(lint(src).is_empty());
    for (a, b) in [
        ("close(): void", "close(): Promise<void>"),
        ("read()", "read(options?: RequestOptions)"),
        ("Promise<Item>", "Promise<Promise<Item>>"),
    ] {
        assert_eq!(lint(&src.replace(a, b)).len(), 1);
    }
}

#[test]
fn inferred_options_before_cursor_do_not_duplicate_cancellation() {
    let fixture = Fixture::new(
        "extern type Text type QueryOptions {} type Store { @cancellable async fn listPage(opts: QueryOptions?, cursor: Text?) -> Result<Text> }",
        "extends=['builtin:typescript']\n[types.text]\ntypescript='string'",
    );
    let policy = load(&fixture.path()).unwrap();
    let src = "export interface QueryOptions { signal?: AbortSignal } export interface Store { listPage(opts?: QueryOptions, cursor?: string): Promise<string> }";
    let lint = |s: &str| {
        policy
            .linter
            .lint(&[parse("index.ts".into(), Language::Typescript, s).unwrap()])
    };
    let hits = lint(src);
    assert!(hits.is_empty(), "{hits:?}");
    for (from, to) in [
        ("signal?: AbortSignal", ""),
        ("opts?: QueryOptions", "options?: QueryOptions"),
        ("cursor?: string", "cursor?: string, extra?: RequestOptions"),
        ("cursor?: string", "cursor: string"),
    ] {
        assert!(!lint(&src.replace(from, to)).is_empty());
    }
}

#[test]
fn inferred_and_explicit_rust_requests_check_factories_and_outputs() {
    let fixture = Fixture::new(
        "extern type Text @options type Config { label: Text? } type Store { async fn open(options: Config?) -> Result<Store> async fn start(options: Config?) -> Result<Void> }",
        r#"
[representations.request]
parameters=['Output','Builder']
rust='{Builder}'
[profiles.rust]
result='Result<{T}>'
void='Result<()>'
types.Text='String'
awaitable='request'
async_keyword=true
builders.'Store.start'='TransitionRequest'
options.Config={strategy='builder',owners=['OpenRequest','TransitionRequest']}
"#,
    );
    let p = load(&fixture.path()).unwrap();
    let code="pub struct Store; pub struct OpenRequest; pub struct TransitionRequest;
    impl Store {pub fn open(&self)->OpenRequest {todo!()} pub fn start(&self)->TransitionRequest {todo!()}}
    impl OpenRequest {pub fn label(self, value:String)->Self {self}}
    impl TransitionRequest {pub fn label(self, value:String)->Self {self}}
    impl IntoFuture for OpenRequest { type Output = Result<Store>; }
    impl IntoFuture for TransitionRequest { type Output = Result<()>; }";
    let lint = |s: &str| {
        p.linter
            .lint(&[parse("lib.rs".into(), Language::Rust, s).unwrap()])
    };
    let hits = lint(code);
    assert!(hits.is_empty(), "{hits:?}");
    for (old, new) in [
        ("fn open", "async fn open"),
        ("fn start", "async fn start"),
        ("Result<Store>", "Result<Other>"),
        ("Result<()>", "Result<Store>"),
    ] {
        assert!(!lint(&code.replace(old, new)).is_empty());
    }
}

#[test]
fn go_named_results_match_semantic_types_without_rewriting_inventory() {
    let fixture = Fixture::new(
        "type Item {} @cancellable async fn read() -> Result<Item>",
        "[casing]\ngo='PascalCase'\n[profiles.go]\nresult='$result<{T}>'\n[representations.result]\nparameters=['T']\ngo='({T}, error)'",
    );
    let policy = load(&fixture.path()).unwrap();
    let code = "package test\ntype Item struct{}\nfunc Read() (item Item, err error) {panic(0)}\n";
    let files = [parse("sdk.go".into(), Language::Go, code).unwrap()];
    assert!(policy.linter.lint(&files).is_empty());
    let read = policy
        .inventory(&files)
        .into_iter()
        .find(|d| d.symbol.name == "Read")
        .unwrap();
    assert_eq!(
        read.symbol.returns.as_deref(),
        Some("(item Item, err error)")
    );
    assert_eq!(read.semantic_returns.as_deref(), Some("$result<Item>"));
    let wrong = parse(
        "sdk.go".into(),
        Language::Go,
        &code.replace("item Item", "item *Item"),
    )
    .unwrap();
    assert_eq!(policy.linter.lint(&[wrong]).len(), 1);
}

#[test]
fn references_apply_only_at_the_declared_use_site() {
    let f = Fixture::new(
        "extern type Ref<T> type Item { fn copy() -> Ref<Item> } type Page<T> {} type Client { fn list() -> Page<Ref<Item>> fn save(value: Item, other: Ref<Item>) }",
        "extends=['builtin:go']",
    );
    let p = load(&f.path()).unwrap();
    let src = "package test\ntype Item struct{}\nfunc (i *Item) Copy() *Item { return i }\ntype Page[T any] struct{}\ntype Client interface { List() Page[*Item]; Save(value Item, other *Item) }\n";
    let lint = |s: &str| {
        p.linter
            .lint(&[parse("api.go".into(), Language::Go, s).unwrap()])
    };
    let hits = lint(src);
    assert!(hits.is_empty(), "{hits:?}");
    for bad in [
        src.replace("value Item", "value *Item"),
        src.replace("other *Item", "other Item"),
        src.replace("Page[*Item]", "Page[Item]"),
        src.replace("Copy() *Item", "Copy() Item"),
    ] {
        assert_eq!(lint(&bad).len(), 1);
    }
}

#[test]
fn explicit_setter_uses_its_declared_return_not_the_group_default() {
    let fixture = Fixture::new(
        "extern type Text @options type CreateOptions { key: Text? }",
        "extends=['builtin:go']\n[profiles.go]\nextensions=['go.mlang']\noptions.CreateOptions.fields.key.declaration='withKey'",
    );
    let extension = fixture.0.join("model/go.mlang");
    fs::write(
        &extension,
        "type CallOption {} fn withKey(key: Text) -> CallOption",
    )
    .unwrap();
    let policy = load(&fixture.path()).unwrap();
    let src =
        "package api\ntype CallOption struct{}\nfunc WithKey(key string) CallOption {panic(0)}\n";
    let lint = |code: &str| {
        policy
            .linter
            .lint(&[parse("api.go".into(), Language::Go, code).unwrap()])
    };
    assert!(lint(src).is_empty());
    assert_eq!(
        lint(&src.replace(") CallOption", ") CreateOption")).len(),
        1
    );
    assert_eq!(lint(&src.replace("key string", "key int")).len(), 1);
    fs::write(extension, "type CallOption {}").unwrap();
    assert!(load(&fixture.path()).is_err());
}

#[test]
fn missing_owner_reports_only_the_type_until_it_exists() {
    let fixture = Fixture::new(
        "type Store { label: _ fn run() }",
        "[profiles.python.names]\nStore='Repo'",
    );
    let p = load(&fixture.path()).unwrap();
    let lint = |src: &str| {
        p.linter
            .lint(&[parse("app.py".into(), Language::Python, src).unwrap()])
    };
    let missing = lint("class Other: pass\n");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].rule, "idl.store.python");
    assert_eq!(lint("class Repo: pass\n").len(), 2);
}

#[test]
fn missing_options_report_one_type_not_every_field() {
    let fixture = Fixture::new(
        "extern type Text @options type Config { first: Text? second: Text? } @cancellable async fn open(options: Config?)",
        "extends=['builtin:typescript']",
    );
    let p = load(&fixture.path()).unwrap();
    let src = "export async function open(options?: Config): Promise<void> {}";
    let hits = p
        .linter
        .lint(&[parse("index.ts".into(), Language::Typescript, src).unwrap()]);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].rule, "idl.config.typescript");
}

#[test]
fn python_overload_group_requires_one_complete_match() {
    let fixture = Fixture::new(
        "extern type Text type Store { fn get(id: Text) -> Text }",
        "[profiles.python.types]\nText='str'",
    );
    let p = load(&fixture.path()).unwrap();
    let lint = |src: &str| {
        p.linter
            .lint(&[parse("app.py".into(), Language::Python, src).unwrap()])
    };
    let src = "class Store:\n    @overload\n    def get(self, id: int) -> str: ...\n    @typing.overload\n    def get(self, id: str) -> str: ...\n    def get(self, id): ...\n";
    let hits = lint(src);
    assert!(hits.is_empty(), "{hits:?}");
    let hits = lint(&src.replace("id: str) -> str", "id: str) -> int"));
    assert_eq!(hits.len(), 1);
    assert!(hits[0].message.contains("no matching overload"));
}

#[test]
fn python_record_options_expand_in_place_without_changing_other_profiles() {
    let f = Fixture::new(
        r#"
extern type Text
extern type Int
type ListOptions { displayName: Text? limit: Int? }
type Store {
    @cancellable fn list(options: ListOptions?)
    @cancellable fn listPage(options: ListOptions?, pageCursor: Text?)
}
"#,
        r#"
extends=['builtin:go','builtin:typescript']
[casing]
python='snake_case'
[profiles.python]
options_strategy='keywords'
[types.text]
python='str'
[types.int]
python='int'
"#,
    );
    let p = load(&f.path()).unwrap();
    let py = "class Store:\n    def list(self, *, limit: int=0, display_name: str=''): ...\n    def list_page(self, *, display_name: str='', limit: int=0, page_cursor: str=''): ...\n";
    let lint = |s: &str| {
        p.linter
            .lint(&[parse("api.py".into(), Language::Python, s).unwrap()])
    };
    let go = "package api\ntype ListOptions struct { DisplayName string; Limit int }\ntype Store interface { List(ctx context.Context, opts ListOptions); ListPage(ctx context.Context, opts ListOptions, pageCursor string) }\n";
    let ts = "export interface ListOptions { displayName?: string; limit?: number; signal?: AbortSignal } export interface Store { list(options?: ListOptions): void; listPage(options?: ListOptions, pageCursor?: string): void }";
    let hits = p.linter.lint(&[
        parse("api.py".into(), Language::Python, py).unwrap(),
        parse("api.go".into(), Language::Go, go).unwrap(),
        parse("api.ts".into(), Language::Typescript, ts).unwrap(),
    ]);
    assert!(hits.is_empty(), "{hits:?}");
    for bad in [
        py.replace("limit: int=0, display_name", "display_name"),
        py.replace("page_cursor: str", "cursor: str"),
        py.replace("def list_page", "def _list_page"),
        py.replace("*, limit:", "*, extra: int=1, limit:"),
    ] {
        assert_eq!(lint(&bad).len(), 1, "{bad}");
    }
}

#[test]
fn python_keyword_records_still_check_value_uses() {
    let f = Fixture::new(
        "extern type Text type QueryOptions { label: Text? } fn list(options: QueryOptions?) fn save(value: QueryOptions) -> QueryOptions",
        "[profiles.python]\noptions_strategy='keywords'\ntypes.Text='str'",
    );
    let policy = load(&f.path()).unwrap();
    let lint = |s: &str| {
        policy
            .linter
            .lint(&[parse("api.py".into(), Language::Python, s).unwrap()])
    };
    let src =
        "def list(*, label: str=''): ...\ndef save(value: QueryOptions) -> QueryOptions: ...\n";
    assert_eq!(lint(src).len(), 1);
    assert!(lint(&format!("class QueryOptions:\n    label: str\n{src}")).is_empty());
}

#[test]
fn builtin_python_checks_sync_and_async_surfaces() {
    let contract = r#"
const version: Text
type Size { @constant small: Size }
type Store {
    @accessor fn displayName() -> Text
    @cancellable async fn loadItems() -> Result<List<Ref<Size>>>
    fn events() -> Stream<Bytes>
    updatedAt: Timestamp?
}
"#;
    let src = r#"
__version__ = '1.0'
class Size(StrEnum):
    SMALL = 'small'
class Store:
    updated_at: datetime | None
    @property
    def display_name(self) -> str: ...
    def load_items(self) -> list[Size]: ...
    def events(self) -> Iterator[bytes]: ...
"#;
    for is_async in [false, true] {
        let mut settings = String::from("extends=['builtin:python']\n");
        let mut code = src.to_owned();
        if is_async {
            settings.push_str("[profiles.python]\nasync_keyword=true\n[representations.stream]\npython='AsyncIterator[{T}]'");
            code = code
                .replace("def load_items", "async def load_items")
                .replace("Iterator[", "AsyncIterator[");
        }
        let fixture = Fixture::new(contract, &settings);
        let p = load(&fixture.path()).unwrap();
        let lint = |s: &str| {
            p.linter
                .lint(&[parse("api.py".into(), Language::Python, s).unwrap()])
        };
        let hits = lint(&code);
        assert!(hits.is_empty(), "{hits:?}");
        for (from, to) in [
            ("SMALL =", "TINY ="),
            ("'1.0'", "42"),
            ("Iterator[bytes]", "Iterator[str]"),
            ("datetime | None", "datetime"),
            if is_async {
                ("async def load_items", "def load_items")
            } else {
                ("def load_items", "async def load_items")
            },
        ] {
            assert_eq!(lint(&code.replace(from, to)).len(), 1, "{from} -> {to}");
        }
    }
}

#[test]
fn python_options_are_named_parameters_not_a_record() {
    let f = Fixture::new(
        r#"
@options type Config { displayName: Text limit: Int? }
type Client { fn init(options: Config) fn create(id: Text, options: Config) }
fn open(options: Config)
"#,
        "extends=['builtin:python']",
    );
    let policy = load(&f.path()).unwrap();
    let src = "class Client:\n    def __init__(self, *, display_name: str, limit: int = 1): ...\n    def create(self, id: str, *, limit: int = 1, display_name: str): ...\ndef open(display_name: str, limit: int = 1): ...\n";
    let parse_file = |s: &str| parse("api.py".into(), Language::Python, s).unwrap();
    let files = [parse_file(src)];
    let hits = policy.linter.lint(&files);
    assert!(hits.is_empty(), "{hits:?}");
    let create = policy
        .inventory(&files)
        .into_iter()
        .find(|d| d.symbol.name == "create")
        .unwrap();
    assert_eq!(create.semantic_parameter_types[1].as_deref(), Some("$int"));
    let extra = src.replace("id: str, *", "id: str, extra: int, *");
    let hits = policy.linter.lint(&[parse_file(&extra)]);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].message.contains("expected 3 parameters, found 4"));
    for (from, to) in [
        (
            "limit: int = 1, display_name",
            "limit: str = '', display_name",
        ),
        ("limit: int = 1, display_name", "limit: int, display_name"),
        ("open(display_name: str,", "open(display_name: str, /,"),
        (
            "id: str, *, limit: int = 1, display_name: str",
            "id: str, **kwargs",
        ),
        ("id: str, *", "other: str, *"),
        ("__init__", "__other__"),
        ("open(display_name: str,", "open(display_name: str = '',"),
    ] {
        let hits = policy.linter.lint(&[parse_file(&src.replace(from, to))]);
        assert_eq!(hits.len(), 1, "{to}: {hits:?}");
    }
}

#[test]
fn error_groups_match_exported_sentinels_getters_and_classes() {
    let f = Fixture::new(
        r#"
        enum Code { Missing = "not_found" }
        errors Codes { ...Code }
        errors Reasons { InUse }
        errors Local { NoPTY OutputLost }
    "#,
        r#"
        extends=['builtin:go','builtin:typescript']
        [profiles.typescript]
        error_getters.Codes='BaseError'
        error_getters.Reasons='ApiError'
        names.'Local.OutputLost'='StreamError'
    "#,
    );
    let p = load(&f.path()).unwrap();
    let go = "package api\ntype Code string\nconst Missing Code = \"not_found\"\nvar ErrNoPTY = errors.New(\"no pty\")\nvar (\n ErrNotFound error\n ErrInUse = errors.New(\"busy\")\n ErrOutputLost error\n)\n";
    let ts = "export type Code = 'not_found'; export class BaseError extends Error { get isNotFound(): boolean {return true} } export class ApiError extends BaseError { get isInUse(): boolean {return false} } export class NoPtyError extends Error {} export class StreamError extends Error {}";
    let lint = |g: &str, t: &str| {
        p.linter.lint(&[
            parse("api.go".into(), Language::Go, g).unwrap(),
            parse("index.ts".into(), Language::Typescript, t).unwrap(),
        ])
    };
    let hits = lint(go, ts);
    assert!(hits.is_empty(), "{hits:?}");
    for bad in [
        go.replace("ErrNoPTY", "ErrNoPty"),
        go.replace("ErrNotFound error", "ErrNotFound string"),
        go.replace("ErrInUse", "errInUse"),
    ] {
        assert_eq!(lint(&bad, ts).len(), 1, "{bad}");
    }
    for bad in [
        ts.replace("get isNotFound", "isNotFound"),
        ts.replace("isInUse(): boolean", "isInUse(): string"),
        ts.replace("class StreamError", "interface StreamError"),
        ts.replace("export class NoPtyError", "class NoPtyError"),
    ] {
        assert_eq!(lint(go, &bad).len(), 1, "{bad}");
    }
}

#[test]
fn package_constants_and_go_embeddings_require_the_declared_shape() {
    let f = Fixture::new(
        "extern type Text const version: Text type Record { version: Text }",
        "extends=['builtin:go','builtin:typescript']\n[profiles.go]\nextensions=['go.mlang']\n[profiles.typescript.names]\n'const.version'='SDK_VERSION'",
    );
    fs::write(f.0.join("model/go.mlang"),"extern type Reader { go: \"io.Reader\" } type Console { embed Reader } type Exit { embed Record }").unwrap();
    let policy = load(&f.path()).unwrap();
    let go = "package sdk\nconst Version = \"1\"\ntype Record struct { Version string }\ntype Console interface { io.Reader }\ntype Exit struct { Record }\n";
    let ts = "export const SDK_VERSION = '2'; export interface Record { version: string }";
    let lint = |g: &str, t: &str| {
        policy.linter.lint(&[
            parse("api.go".into(), Language::Go, g).unwrap(),
            parse("index.ts".into(), Language::Typescript, t).unwrap(),
        ])
    };
    let hits = lint(go, ts);
    assert!(hits.is_empty(), "{hits:?}");
    for bad in [
        go.replace("const Version", "var Version"),
        go.replace("io.Reader", "io.Writer"),
        go.replace("{ Record }", "{ Record Record }"),
        go.replace("{ Record }", "{ *Record }"),
    ] {
        assert_eq!(lint(&bad, ts).len(), 1, "{bad}");
    }
    for bad in [
        ts.replace("const", "let"),
        ts.replace("'2'", "42"),
        ts.replace("SDK_VERSION", "VERSION"),
    ] {
        assert_eq!(lint(go, &bad).len(), 1, "{bad}");
    }
}

#[test]
fn constants_check_names_and_types_not_numeric_values() {
    let f = Fixture::new(
        "type Size { @constant small: Size @constant XL: Size }",
        "extends=['builtin:go','builtin:typescript']",
    );
    let p = load(&f.path()).unwrap();
    let go = "package api\ntype Size int\nconst (\n SizeSmall Size = iota + 1\n SizeXL\n)\n";
    let ts = "export class Size { static readonly small = new Size(); static readonly xl: Size = new Size(); }";
    let lint = |g: &str, t: &str| {
        p.linter.lint(&[
            parse("api.go".into(), Language::Go, g).unwrap(),
            parse("index.ts".into(), Language::Typescript, t).unwrap(),
        ])
    };
    let hits = lint(go, ts);
    assert!(hits.is_empty(), "{hits:?}");
    for bad in [
        go.replace("SizeXL", "SizeXl"),
        go.replace("SizeXL", "SizeXL int = 2"),
        go.replace(" SizeXL\n", "\n"),
    ] {
        assert_eq!(lint(&bad, ts).len(), 1, "{bad}");
    }
    for bad in [
        ts.replace("readonly small", "small"),
        ts.replace("static readonly xl", "readonly xl"),
        ts.replace("xl: Size", "xl: number"),
        ts.replacen("new Size()", "new Other()", 1),
    ] {
        assert_eq!(lint(go, &bad).len(), 1, "{bad}");
    }
}

#[test]
fn builtin_go_infers_functional_options_and_native_extension_types() {
    let fixture = Fixture::new(
        "extern type Text @options type LoginOptions { clientId: Text? } fn login(options: LoginOptions?)",
        "extends=['builtin:go']\n[profiles.go]\nextensions=['go.mlang']",
    );
    let extension = fixture.0.join("model/go.mlang");
    fs::write(
        &extension,
        r#"extern type Transport { go: "*http.Client" } fn setHTTPClient(client: Transport)"#,
    )
    .unwrap();
    let policy = load(&fixture.path()).unwrap();
    let code = "package api\nfunc Login(opts ...LoginOption) {}\nfunc WithLoginClientID(value string) LoginOption {panic(0)}\nfunc SetHTTPClient(client *http.Client) {}\n";
    let lint = |s: &str| {
        policy
            .linter
            .lint(&[parse("api.go".into(), Language::Go, s).unwrap()])
    };
    let hits = lint(code);
    assert!(hits.is_empty(), "{hits:?}");
    for (from, to) in [
        ("opts ...LoginOption", "options ...LoginOption"),
        ("WithLoginClientID", "WithLoginClientId"),
        ("...LoginOption", "...OtherOption"),
        (") LoginOption", ") OtherOption"),
        ("*http.Client", "http.Client"),
    ] {
        assert!(!lint(&code.replace(from, to)).is_empty(), "{from}");
    }
    fs::write(extension, r#"extern type Transport { rust: "Client" }"#).unwrap();
    assert!(load(&fixture.path()).is_err());
}

#[test]
fn builtin_go_prepends_context_only_to_cancellable_calls() {
    let fixture = Fixture::new(
        "extern type ListOptions @cancellable fn list(options: ListOptions) fn close()",
        "extends=['builtin:go']",
    );
    let policy = load(&fixture.path()).unwrap();
    let src = "package api\nfunc List(ctx context.Context, opts ListOptions) {}\nfunc Close() {}\n";
    let lint = |s: &str| {
        policy
            .linter
            .lint(&[parse("api.go".into(), Language::Go, s).unwrap()])
    };
    let hits = lint(src);
    assert!(hits.is_empty(), "{hits:?}");
    for (from, to) in [
        ("ctx context.Context, ", ""),
        ("ctx context.Context", "ctx string"),
        ("opts ListOptions", "options ListOptions"),
        ("Close()", "Close(ctx context.Context)"),
    ] {
        assert_eq!(lint(&src.replace(from, to)).len(), 1);
    }
}

#[test]
fn shared_bindings_use_builtin_types_and_language_overrides() {
    let f = Fixture::new(
        r#"
        extern type Int
        extern type List<T>
        type Port = Int { rust: "u16" }
        type Ports = List<Port>
        extern type Token { go: "string" typescript: "string" rust: "String" }
        fn find(token: Token) -> Ports
    "#,
        "extends=['builtin:go','builtin:typescript','builtin:rust']",
    );
    let policy = load(&f.path()).unwrap();
    for (lang, code, element) in [
        (
            Language::Go,
            "package api\nfunc Find(token string) []int { return nil }",
            "int",
        ),
        (
            Language::Typescript,
            "export function find(token: string): readonly number[] {return []}",
            "number",
        ),
        (
            Language::Rust,
            "pub fn find(token: String) -> Vec<u16> {todo!()}",
            "u16",
        ),
    ] {
        let lint = |s: &str| policy.linter.lint(&[parse("api".into(), lang, s).unwrap()]);
        let hits = lint(code);
        assert!(hits.is_empty(), "{hits:?}");
        assert_eq!(lint(&code.replace(element, "Other")).len(), 1);
    }
}

#[test]
fn standard_types_work_in_aliases_fields_and_calls_without_imports() {
    let fixture = Fixture::new(
        "type Labels = Map<Text, Text> type Pipe { labels: Labels fn input() -> WriteCloser fn output() -> Reader fn copy(dest: Writer) -> Result<Int64> }",
        "extends=['builtin:go','builtin:typescript']",
    );
    let policy = load(&fixture.path()).unwrap();
    let go = "package api\ntype Pipe struct { Labels map[string]string }\nfunc (p Pipe) Input() io.WriteCloser {panic(0)}\nfunc (p Pipe) Output() io.Reader {panic(0)}\nfunc (p Pipe) Copy(dest io.Writer) (int64, error) {panic(0)}\n";
    let ts = "export interface Pipe { labels: Record<string, string>; input(): Writable; output(): Readable; copy(dest: Writable): number }";
    let lint = |g: &str, t: &str| {
        policy.linter.lint(&[
            parse("api.go".into(), Language::Go, g).unwrap(),
            parse("index.ts".into(), Language::Typescript, t).unwrap(),
        ])
    };
    let hits = lint(go, ts);
    assert!(hits.is_empty(), "{hits:?}");
    assert_eq!(
        lint(&go.replace("io.WriteCloser", "io.Writer"), ts).len(),
        1
    );
    assert_eq!(lint(go, &ts.replace("Readable", "Writable")).len(), 1);
}

#[test]
fn standard_types_validate_arity_and_yield_to_local_declarations() {
    for bad in ["List", "Map<Text>", "Reader<Text>", "Typo"] {
        let f = Fixture::new(
            &format!("type Record {{ value: {bad} }}"),
            "extends=['builtin:go']",
        );
        assert!(load(&f.path()).is_err(), "{bad}");
    }
    let f = Fixture::new(
        "type Reader {} fn open() -> Reader",
        "extends=['builtin:go']",
    );
    let p = load(&f.path()).unwrap();
    let src = parse(
        "api.go".into(),
        Language::Go,
        "package api\ntype Reader struct{}\nfunc Open() Reader {panic(0)}\n",
    )
    .unwrap();
    assert!(p.linter.lint(&[src]).is_empty());
}

#[test]
fn invalid_bindings_fail_even_if_unused() {
    for contract in [
        "type Key = Missing",
        "type A = B type B = A",
        "extern type Key { go: \"string\" go: \"int\" }",
        "extern type Key { typo: \"int\" }",
        "extern type List<T> type Keys = List",
    ] {
        let f = Fixture::new(
            &format!("{contract} type Item {{}}"),
            "extends=['builtin:go']",
        );
        assert!(load(&f.path()).is_err(), "{contract}");
    }
}

#[test]
fn invalid_models_are_configuration_errors() {
    for (text, want) in [
        ("import \"api.mlang\"", "cycle"),
        ("type X {\n a: }", "api.mlang:2:"),
        ("type X { f: Missing }", "unknown type"),
        ("type X { fn bad() -> Result<X, X> }", "expected Result<T>"),
        ("type X { fn bad() -> Result<Void?> }", "expected Void"),
        ("template A { ...A } type X { ...A }", "cyclic"),
        ("template A<T> {} type X { ...A }", "arguments"),
        ("extend X {}", "cannot extend"),
        ("type X { a: _ a: _ }", "conflicting"),
        ("type X { @typo fn f() }", "unknown annotation"),
        ("type X { fn f(a: X, a: X) }", "duplicate argument"),
        ("type X { @twice fn f() fn same() }", "duplicate mapped"),
    ] {
        let f = Fixture::new(
            text,
            "[profiles.go]\n[annotations.twice]\nderive={name='same',returns='error'}",
        );
        let error = load(&f.path()).err().expect(text);
        assert!(format!("{error:#}").contains(want), "{text}: {error:#}");
    }
}
