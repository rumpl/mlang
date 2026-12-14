use mlang_core::{Language::Typescript, Source};
use mlang_languages::Project;
use mlang_rules::{compile, load_analysis};

const GENERATED: &str = "src/generated/types.gen.ts";
const ENUM_RULE: &str = r#"
[[rule]]
id='status'
kind='enum'
language='typescript'
public=true
select='^SandboxStatus$'
require=true
required_values=['ready','stopped']
"#;
fn package(index: &str, generated: &str) -> Vec<Source> {
    let mut project = Project::default();
    for (path, code) in [("src/index.ts", index), (GENERATED, generated)] {
        project.add(path.into(), Typescript, code).unwrap();
    }
    project.finish(None, &["src/index.ts".into()]).unwrap()
}

#[test]
fn namespace_aliases_keep_generated_types_internal() {
    let rules = compile(ENUM_RULE).unwrap();
    let policy = load_analysis(None).unwrap();
    for import in ["import type * as Wire", "import * as Models"] {
        let alias = import.split_whitespace().last().unwrap();
        let files = package(
            &format!(
                "{import} from './generated/types.gen.js'; export type SandboxStatus = {alias}.SandboxStatus;"
            ),
            "export type SandboxStatus = 'ready' | 'stopped'; export interface Internal {} ",
        );
        let errors = rules.lint(&files);
        assert!(errors.is_empty(), "{import}: {errors:?}");
        let inv = policy.inventory(&files);
        assert_eq!(inv.len(), 1);
        let entry = &inv[0];
        assert_eq!(entry.path, "src/index.ts");
        assert_eq!(entry.symbol.referenced_paths, [GENERATED]);
        let values = entry.symbol.enum_values.as_ref().unwrap();
        assert!(!values.unresolved);
        assert_eq!(
            values.values.iter().map(String::as_str).collect::<Vec<_>>(),
            ["ready", "stopped"]
        );
    }
}

#[test]
fn missing_or_unexported_member_does_not_fall_back_to_local_name() {
    let index = "import type * as Gen from './generated/types.gen.js'; type State='ready'|'stopped'; export type SandboxStatus=Gen.State;";
    for generated in [
        "export type Other = 'ready';",
        "type State='ready'|'stopped';",
    ] {
        let files = package(index, generated);
        let errors = compile(ENUM_RULE).unwrap().lint(&files);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("unresolved"), "{errors:?}");
        let inv = load_analysis(None).unwrap().inventory(&files);
        assert!(inv[0].symbol.referenced_paths.is_empty());
    }
}

#[test]
fn chained_aliases_follow_barrels_and_detect_serialized_mutations() {
    let build = |stopped: &str| {
        let mut p = Project::default();
        p.add("src/index.ts".into(),Typescript,"import type * as Schema from './generated/barrel.js'; type Local = Schema.Status; export type SandboxStatus = Local | 'pending';").unwrap();
        p.add(
            "src/generated/barrel.ts".into(),
            Typescript,
            "export type { ApiStatus as Status } from './types.gen.js';",
        )
        .unwrap();
        p.add(
            GENERATED.into(),
            Typescript,
            &format!(
                "enum Raw {{ Ready = 'ready', Stopped = '{stopped}' }} export type ApiStatus = Raw;"
            ),
        )
        .unwrap();
        p.finish(None, &["src/index.ts".into()]).unwrap()
    };
    let a = build("stopped");
    let b = build("terminated");
    let rules = compile(ENUM_RULE).unwrap();
    assert!(rules.lint(&a).is_empty());
    let errors = rules.lint(&b);
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0]
            .message
            .contains("missing serialized value `stopped`"),
        "{errors:?}"
    );
    let policy = load_analysis(None).unwrap();
    let diff = policy.differences(&a, &b);
    assert_eq!(diff.len(), 1);
    assert_eq!(diff[0].key, "type:sandbox_status");
    assert!(
        diff[0].left[0]
            .symbol
            .referenced_paths
            .iter()
            .any(|s| s == GENERATED)
    );
}

#[test]
fn forbid_type_path_uses_namespace_bindings_in_public_signatures_and_aliases() {
    let files = package(
        r#"
        import type * as Wire from './generated/types.gen.js';
        type Status = 'local';
        type Intermediate = Wire.Status;
        export type SandboxStatus = Intermediate;
        export interface Client {
            status: Wire.Status;
            get(): Promise<Wire.Status>;
            local: Status;
        }
        export declare function set(value: SandboxStatus): void;
    "#,
        "export type Status='ready'|'stopped';",
    );
    for kind in ["enum", "type", "field", "method", "function"] {
        let rule = format!(
            "[[rule]]\nid='no-wire'\nkind='{kind}'\nlanguage='typescript'\npublic=true\nforbid_type_path='**/generated/**'\nmessage='no wire models'"
        );
        let errors = compile(&rule).unwrap().lint(&files);
        assert_eq!(errors.len(), 1, "{kind}: {errors:?}");
        assert!(errors[0].message.contains(GENERATED));
    }
    let inv = load_analysis(None).unwrap().inventory(&files);
    let field = inv.iter().find(|d| d.symbol.name == "status").unwrap();
    assert_eq!(field.symbol.referenced_paths, [GENERATED]);
    assert_eq!(field.symbol.field_type.as_deref(), Some("Wire.Status"));
}
