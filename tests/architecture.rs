//! Tests that pin the invariants and pinned names written in `ARCHITECTURE.md`: they read the source files and the
//! page, so no feature and no database are needed.

use std::fs;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The code lines of `src/<name>` (doc and line comments dropped).
fn code_lines(name: &str) -> Vec<String> {
    let path = root().join("src").join(name);
    fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .map(str::to_owned)
        .collect()
}

fn source_files() -> Vec<String> {
    let src_dir = root().join("src");
    let mut names: Vec<String> = fs::read_dir(&src_dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", src_dir.display()))
        .map(|entry| {
            entry
                .unwrap_or_else(|e| panic!("cannot read src entry: {e}"))
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| {
            std::path::Path::new(name)
                .extension()
                .is_some_and(|e| e == "rs")
        })
        .collect();
    names.sort();
    names
}

fn page() -> String {
    let path = root().join("ARCHITECTURE.md");
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

/// Every `[anchor::<module>]` tag on the page.
fn module_tags(page: &str) -> Vec<String> {
    page.split("[anchor::")
        .skip(1)
        .filter_map(|rest| rest.split_once(']'))
        .map(|(module, _)| module.split(',').next().unwrap_or(module).to_owned())
        .collect()
}

#[test]
fn the_page_names_only_real_modules_and_all_of_them() {
    let page = page();
    let modules: Vec<String> = source_files()
        .into_iter()
        .map(|f| f.trim_end_matches(".rs").to_owned())
        .filter(|m| m != "lib")
        .collect();
    for tag in module_tags(&page) {
        assert!(
            modules.contains(&tag),
            "ARCHITECTURE.md tags `[anchor::{tag}]`, which is not a module in src/"
        );
    }
    for module in &modules {
        assert!(
            page.contains(&format!("`src/{module}.rs`")),
            "the codemap does not list `src/{module}.rs`"
        );
    }
}

#[test]
fn the_crate_participants_name_the_package() {
    let manifest = fs::read_to_string(root().join("Cargo.toml")).expect("Cargo.toml");
    assert!(manifest.contains("name = \"anchor\""));
    let page = page();
    let tagged: Vec<&str> = page
        .lines()
        .filter(|l| l.trim_start().starts_with("participant ") && l.contains("[crate]"))
        .collect();
    assert!(
        !tagged.is_empty(),
        "no sequence participant is tagged [crate]"
    );
    for line in tagged {
        assert!(
            line.contains("anchor [crate]"),
            "a [crate] participant must be the package `anchor`: {line}"
        );
    }
}

#[test]
fn testing_is_a_feature_and_off_by_default() {
    let lib = code_lines("lib.rs").join("\n");
    assert!(
        lib.contains("#[cfg(feature = \"testing\")]\npub mod testing;"),
        "`testing` must be gated by its feature"
    );
    let manifest = fs::read_to_string(root().join("Cargo.toml")).expect("Cargo.toml");
    assert!(
        manifest.contains("default = []"),
        "no feature is on by default"
    );
    assert!(
        manifest.contains("testing = [\"dep:tracing\"]"),
        "`testing` pulls in only `tracing` (already a transitive dependency of sqlx)"
    );
}

#[test]
fn only_pool_builds_connection_options_and_forces_utc() {
    for name in source_files() {
        let lines = code_lines(&name).join("\n");
        if name == "pool.rs" {
            assert!(
                lines.contains("PgConnectOptions::from_str"),
                "pool.rs parses the URL"
            );
            assert!(
                lines.contains("(\"TimeZone\", \"UTC\")"),
                "pool.rs must force TimeZone=UTC"
            );
        } else {
            for needle in ["PgConnectOptions::from_str", "PgPoolOptions::new"] {
                assert!(
                    !lines.contains(needle),
                    "src/{name} builds connections itself (`{needle}`); go through pool::connect_options"
                );
            }
        }
    }
}

#[test]
fn jobs_and_its_worker_are_a_feature() {
    let lib = code_lines("lib.rs").join("\n");
    for module in ["jobs", "worker"] {
        assert!(
            lib.contains(&format!("#[cfg(feature = \"jobs\")]\npub mod {module};")),
            "`{module}` must be gated by the feature `jobs`"
        );
    }
}

#[test]
fn only_migrations_jobs_and_testing_run_queries() {
    for name in source_files() {
        let queries = code_lines(&name)
            .iter()
            .filter(|l| l.contains("sqlx::query"))
            .count();
        if name != "migrations.rs" && name != "jobs.rs" && name != "testing.rs" {
            assert_eq!(queries, 0, "src/{name} runs {queries} queries of its own");
        }
    }
}

#[test]
fn modules_depend_only_downwards() {
    // error and pool know nothing above them; migrations never knows the test helpers.
    let forbidden: [(&str, &[&str]); 6] = [
        (
            "error.rs",
            &[
                "crate::pool",
                "crate::migrations",
                "crate::testing",
                "crate::jobs",
            ],
        ),
        ("pool.rs", &["crate::migrations", "crate::testing"]),
        ("migrations.rs", &["crate::testing", "crate::pool"]),
        ("jobs.rs", &["crate::testing", "crate::worker"]),
        ("worker.rs", &["crate::testing"]),
        ("lib.rs", &[]),
    ];
    for (name, modules) in forbidden {
        let lines = code_lines(name).join("\n");
        for module in modules {
            assert!(
                !lines.contains(module),
                "src/{name} must not use `{module}`"
            );
        }
    }
}
