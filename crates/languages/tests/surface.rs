use mlang_core::Language;
use mlang_languages::Project;

#[test]
fn interface_inheritance_overrides_and_internal_exports() {
    let mut p = Project::default();
    for (path, code) in [
        ("index.ts", "export { Client } from './api';"),
        (
            "api.ts",
            "interface Base { id: string; run(): string } interface Client extends Base {run(): number} export {Client}; export class Hidden {} ",
        ),
    ] {
        p.add(path.into(), Language::Typescript, code).unwrap();
    }
    let files = p.finish(None, &["index.ts".into()]).unwrap();
    let api: Vec<_> = files[1].symbols.iter().filter(|s| s.public).collect();
    assert_eq!(api.len(), 3, "{api:?}");
    assert!(
        api.iter()
            .any(|s| s.name == "run" && s.returns.as_deref() == Some("number"))
    );
    assert!(
        api.iter()
            .any(|s| s.name == "id" && s.owner.as_deref() == Some("Client"))
    );
}
