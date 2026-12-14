use std::{fs, process::Command};

#[test]
fn composed_scan_skips_invalid_files_and_rejects_cycles() {
    let root = std::env::temp_dir().join(format!("mlang-policy-{}", std::process::id()));
    fs::create_dir_all(root.join("config/base")).unwrap();
    fs::create_dir_all(root.join("src/generated")).unwrap();
    let write = |p: &str, body: &str| fs::write(root.join(p), body).unwrap();
    write(
        "config/base/shared.toml",
        "[scan]\nexclude=['**/*.test.ts']\n[[rule]]\nid='fields'\nmessage='Use camelCase.'\nkind='field'\nforbid='_'",
    );
    write(
        "config/sdk.toml",
        "extends=['base/shared.toml']\n[scan]\ninclude=['src/**/*.ts']\nexclude=['src/generated/**']\n[[rule]]\nid='client'\nmessage='Expose Client.'\nkind='type'\nselect='Client'\nrequire=true",
    );
    write(
        "src/sdk.ts",
        "export interface Sandbox { bad_name: string }",
    );
    for path in ["src/generated/api.ts", "src/sdk.test.ts", "app.ts"] {
        write(path, "export class {");
    }
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_mlang"))
            .current_dir(&root)
            .args(["--config", "config/sdk.toml", "--json"])
            .output()
            .unwrap()
    };
    let output = run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let errors: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(errors.as_array().unwrap().len(), 2);
    write("config/base/shared.toml", "extends=['../sdk.toml']");
    let output = run();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cycle"));
    fs::remove_dir_all(root).unwrap();
}
