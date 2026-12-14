use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use mlang_core::Source;
use mlang_rules::Policy;
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};
use walkdir::WalkDir;

#[derive(Parser)]
#[command(version, about = "Check SDK sources against a TOML policy")]
struct Args {
    #[command(subcommand)]
    command: Option<Action>,
    root: Option<PathBuf>,
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Action {
    /// List the normalized public API.
    Inventory {
        #[arg(default_value = ".")]
        root: PathBuf,
    },
    /// Compare public declarations and signatures.
    Compare { left: PathBuf, right: PathBuf },
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

fn scan(root: &Path, policy: &Policy) -> Result<Vec<Source>> {
    let mut project = mlang_languages::Project::default();
    let base = if root.is_file() {
        root.parent().unwrap_or(Path::new("."))
    } else {
        root
    };
    let entries = WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || !matches!(
                    e.file_name().to_str(),
                    Some(".git" | "node_modules" | "vendor" | "target" | ".venv" | "__pycache__")
                )
        });
    for entry in entries {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if let Some(language) = path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(mlang_languages::language)
        {
            let relative = path
                .strip_prefix(base)?
                .to_str()
                .context("non-UTF8 file path")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            if policy.includes(&relative) {
                project.add(relative, language, &read(path)?)?;
            }
        }
    }
    let files = project.finish(
        root.is_dir().then_some(root),
        &policy.typescript_entrypoints,
    )?;
    ensure!(
        !files.is_empty(),
        "no supported sources in {}",
        root.display()
    );
    policy.validate_languages(&files)?;
    Ok(files)
}

fn run(args: Args) -> Result<bool> {
    let default = Path::new("mlang.toml");
    if let Some(action) = args.command {
        ensure!(args.root.is_none(), "put the SDK path after the command");
        let policy = mlang_rules::load_analysis(
            args.config
                .as_deref()
                .or_else(|| default.exists().then_some(default)),
        )?;
        match action {
            Action::Inventory { root } => {
                let entries = policy.inventory(&scan(&root, &policy)?);
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&entries)?);
                } else {
                    for d in entries {
                        println!("{}\t{:?}\t{}:{}", d.key, d.language, d.path, d.symbol.line);
                    }
                }
                return Ok(true);
            }
            Action::Compare { left, right } => {
                let changes = policy.differences(&scan(&left, &policy)?, &scan(&right, &policy)?);
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&changes)?);
                } else {
                    for d in &changes {
                        println!("{}: {}", d.key, d.reason);
                    }
                }
                return Ok(changes.is_empty());
            }
        }
    }
    let config = args.config.as_deref().unwrap_or(default);
    let policy = mlang_rules::load(config)
        .with_context(|| format!("invalid policy {}", config.display()))?;
    let files = scan(args.root.as_deref().unwrap_or(Path::new(".")), &policy)?;
    let findings = policy.linter.lint(&files);
    if args.json {
        println!("{}", serde_json::to_string(&findings)?);
    } else {
        for f in &findings {
            println!(
                "{}:{}:{}: [{:?}/{}] {}",
                f.path, f.line, f.column, f.language, f.rule, f.message
            );
        }
        eprintln!("{} files, {} violations", files.len(), findings.len());
    }
    Ok(findings.is_empty())
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(2)
        }
    }
}
