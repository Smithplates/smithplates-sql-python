use serde_json::{Value, json};
use smithplates_sql_core::settings::{Policy, normalize_for, normalize_with_policy};
use smithplates_sql_python::{Generator, generate};
use std::{
    fs,
    process::{Command, Output},
};

fn outputs() -> Value {
    json!([{"sourceOutputDir":"src","testOutputDir":"tests"}])
}

fn python_config(sql: Value) -> Value {
    let mut sql = sql;
    sql["outputs"] = outputs();
    json!({"python":{"sql":sql}})
}

#[test]
fn python_migration_engine_validation_preserves_diagnostics() {
    let invalid = [
        (
            Value::Null,
            "migrationEngine: use `migrationEngine` with a non-null object",
        ),
        (json!(true), "migrationEngine must be an object"),
        (
            json!({"enabled":1}),
            "migrationEngine.enabled must be a boolean",
        ),
        (
            json!({"enable":true}),
            "migrationEngine.enable is unknown; expected enabled",
        ),
    ];
    for (engine, expected) in invalid {
        let config = python_config(json!({"migrationEngine": engine}));
        let error = normalize_for::<Generator>(&config).unwrap_err();
        assert!(
            error.contains(&format!("smithplates.python.sql.{expected}")),
            "{error}"
        );
    }
    normalize_for::<Generator>(&python_config(json!({"migrationEngine":{"enabled":false}})))
        .unwrap();

    let mut config = python_config(json!({"migrationEngine":{"enabled":true}}));
    let error = normalize_for::<Generator>(&config).unwrap_err();
    assert!(
        error.contains("smithplates.python.sql.migrationEngine requires an enabled SQL dialect"),
        "{error}"
    );
    config["python"]["sql"]["sqlite"] =
        json!({"enable":true,"migrationLocation":"db/migrations/sqlite"});
    normalize_for::<Generator>(&config).unwrap();
    config["python"]["sql"]["templateDirectory"] = "classpath:custom".into();
    let error = normalize_for::<Generator>(&config).unwrap_err();
    assert!(
        error.contains(
            "smithplates.python.sql.migrationEngine requires the bundled Python SQL deck"
        ),
        "{error}"
    );
}

#[test]
fn python_migration_diff_validation_and_locations_preserve_diagnostics() {
    let config = python_config(json!({
        "sqlite":{"enable":true,"migrationLocation":"schema/sqlite"},
        "migrationDiff":{"baseline":"old.json","outputDirectory":"changes","version":2}
    }));
    normalize_for::<Generator>(&config).unwrap();

    for (field, invalid) in [
        ("baseline", json!("../old.json")),
        ("baselineStorage", json!("auto")),
        ("baselineStorage", Value::Null),
        ("version", json!(1)),
        ("version", json!("2")),
        ("outputDirectory", json!("/tmp")),
        ("outputDirectory", json!("schema/sqlite")),
        ("unknown", json!(false)),
    ] {
        let mut config = config.clone();
        config["python"]["sql"]["migrationDiff"][field] = invalid;
        let error = normalize_for::<Generator>(&config).unwrap_err();
        assert!(
            error.contains("smithplates.python.sql.migrationDiff"),
            "{error}"
        );
    }

    let mut config = python_config(json!({
        "postgres":{"enable":true,"migrationLocation":"schema/postgres"},
        "migrationDiff":{"baseline":"old.json","outputDirectory":"schema/sqlite","version":2}
    }));
    config["custom"] = json!({"sql":{
        "templateDirectory":"classpath:custom/db",
        "postgres":{"enable":true,"migrationLocation":"schema/sqlite"},
        "outputs":outputs()
    }});
    let error =
        normalize_with_policy(&config, Policy::new().with_backend::<Generator>()).unwrap_err();
    assert!(
        error.contains(
            "smithplates.python.sql.migrationDiff.outputDirectory must be separate from custom.sql.postgres.migrationLocation"
        ),
        "{error}"
    );

    let mut config = python_config(json!({
        "sqlite":{"enable":true,"migrationLocation":"schema/sqlite"}
    }));
    config["custom"] = json!({"sql":{
        "templateDirectory":"classpath:custom/db",
        "sqlite":{"enable":true,"migrationLocation":"other"},
        "outputs":outputs()
    }});
    let error =
        normalize_with_policy(&config, Policy::new().with_backend::<Generator>()).unwrap_err();
    for part in [
        "conflicting sqlite migrationLocation",
        "python=schema/sqlite",
        "custom=other",
    ] {
        assert!(error.contains(part), "{error}");
    }
}

#[test]
fn unsupported_language_settings_and_telemetry_preserve_diagnostics() {
    let config = python_config(json!({
        "sqlite":{"enable":true,"migrationLocation":"schema/sqlite"},
        "migrationEngine":{"enabled":true},
        "migrationDiff":{"baseline":"old.json","outputDirectory":"changes","version":2}
    }));
    let mut other = config["python"].clone();
    other["sql"]["openTelemetry"] = json!({"enabled":true});
    other["openTelemetry"] = json!({"enabled":true});
    let error = normalize_with_policy(
        &json!({"other": other}),
        Policy::new().with_backend::<Generator>(),
    )
    .unwrap_err();
    for expected in [
        "smithplates.other.sql.migrationEngine is supported only for python",
        "smithplates.other.sql.openTelemetry is supported only for python",
        "smithplates.other.sql.migrationDiff is supported only for python",
        "smithplates.other.openTelemetry is supported only for python",
    ] {
        assert!(error.contains(expected), "{error}");
    }

    let mut config = python_config(json!({
        "openTelemetry":{"logs":true,"enabled":1}
    }));
    let error = normalize_for::<Generator>(&config).unwrap_err();
    for expected in [
        "smithplates.python.sql.openTelemetry.logs is unknown; expected enabled, traces or metrics",
        "smithplates.python.sql.openTelemetry.enabled must be a boolean",
    ] {
        assert!(error.contains(expected), "{error}");
    }
    config["python"]["sql"]["openTelemetry"] = json!({"metrics":false,"traces":true});
    config["python"]["openTelemetry"] = json!({"enabled":true,"metrics":false});
    let normalized = normalize_for::<Generator>(&config).unwrap();
    assert_eq!(
        normalized["python"]["sql"]["openTelemetry"],
        json!({"enabled":true,"traces":true,"metrics":false})
    );

    let mut config = python_config(json!({}));
    config["python"]["templateSourcesDirectory"] = "pages".into();
    let error = normalize_for::<Generator>(&config).unwrap_err();
    assert!(
        error.contains(
            "smithplates.python.templateSourcesDirectory requires `enableExternalTemplates` to be true"
        ),
        "{error}"
    );
    config["python"]["enableExternalTemplates"] = true.into();
    config["python"]["templateSourcesDirectory"] = " ".into();
    let error = normalize_for::<Generator>(&config).unwrap_err();
    assert!(
        error.contains("smithplates.python.templateSourcesDirectory requires a nonempty path"),
        "{error}"
    );
}

fn migration_model() -> Value {
    json!({"smithy":"2.0","shapes":{
        "records#Item":{
            "type":"structure",
            "traits":{"smithplates.codegen.sql#sqlTable":{"name":"items"}},
            "members":{"id":{"target":"smithy.api#String","traits":{
                "smithplates.codegen.sql#sqlPrimaryKey":{}
            }}}
        }
    }})
}

#[test]
fn migration_diff_baseline_errors_and_cli_no_op_use_python_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let config = python_config(json!({
        "sqlite":{"enable":true,"migrationLocation":"schema/sqlite"},
        "migrationDiff":{"baseline":"old.json","outputDirectory":"changes","version":2}
    }));
    fs::write(root.join("old.json"), "{}").unwrap();
    let error = generate(&migration_model(), &config, root).unwrap_err();
    assert_eq!(error.stage, "generation");
    assert!(
        error
            .message
            .starts_with("python.sql.migrationDiff baseline \"old.json\": "),
        "{error}"
    );

    let old = migration_model();
    fs::write(root.join("old.json"), old.to_string()).unwrap();
    let current = json!({"smithy":"2.0","shapes":{
        "records#Retire":{"type":"structure","traits":{
            "smithplates.codegen.sql#sqlManualMigration":{
                "version":2,"tables":["records#Item"],
                "sqlite":{"performed":"Dropped items."}
            }
        }}
    }});
    fs::write(root.join("settings.json"), config.to_string()).unwrap();
    let run = || -> Output {
        Command::new(env!("CARGO_BIN_EXE_smithplates-sql-python"))
            .current_dir(root)
            .env_remove("SMITHY_ROOT_DIR")
            .env_remove("SMITHY_PLUGIN_DIR")
            .args(["--settings", "settings.json", "--output", "out"])
            .stdin(fs::File::open(root.join("current.json")).unwrap())
            .output()
            .unwrap()
    };
    fs::write(root.join("current.json"), current.to_string()).unwrap();
    let result = run();
    assert!(result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
    assert!(!root.join("out").exists());

    let mut without_diff = config.clone();
    without_diff["python"]["sql"]
        .as_object_mut()
        .unwrap()
        .remove("migrationDiff");
    fs::write(root.join("settings.json"), without_diff.to_string()).unwrap();
    let result = run();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("No files generated"));
    assert!(!root.join("out").exists());
}

#[test]
fn python_language_level_rules_preserve_diagnostics() {
    let mut config = python_config(json!({}));
    config["openTelemetry"] = json!({"enabled":true});
    let error = normalize_for::<Generator>(&config).unwrap_err();
    assert_eq!(
        error,
        "smithplates.openTelemetry must be under smithplates.python"
    );

    let mut config = python_config(json!({}));
    config["python"]["unknown"] = true.into();
    let error = normalize_for::<Generator>(&config).unwrap_err();
    assert_eq!(
        error,
        "smithplates.python contains unknown key 'unknown'; expected `sql`, `http`, `enableExternalTemplates`, `templateSourcesDirectory` for bundled languages, or Python-only `openTelemetry`"
    );

    let mut config = python_config(json!({}));
    config["python"]["sql"]["outputs"][0]["openTelemetry"] = json!({});
    let error = normalize_for::<Generator>(&config).unwrap_err();
    assert_eq!(
        error,
        "smithplates.python.sql.outputs[0].openTelemetry is unsupported; use python, python.http.server, python.http.client or python.sql"
    );
}

#[test]
fn multi_error_diagnostics_keep_legacy_order() {
    let config = json!({"python":{"SQL":{
        "sqlite":{"enable":true},
        "migrationEngine":{"enabled":true,"extra":true},
        "openTelemetry":{"logs":true},
        "migrationDiff":{"baseline":"old.json","outputDirectory":"changes","version":1},
        "outputs":[]
    }}});
    let error = normalize_for::<Generator>(&config).unwrap_err();
    assert_eq!(
        error,
        concat!(
            "smithplates.python.sql.migrationEngine.extra is unknown; expected enabled\n",
            "smithplates.python.sql.openTelemetry.logs is unknown; expected enabled, traces or metrics\n",
            "smithplates.python.sql.sqlite requires `migrationLocation` when `enable` is true\n",
            "smithplates.python.sql.migrationDiff: version must be an Integer >= 2\n",
            "smithplates.python.sql requires at least one entry in `outputs`"
        )
    );
}

#[test]
fn location_checks_run_on_normalized_feature_keys_even_with_errors() {
    let config = json!({
        "python":{"SQL":{
            "outputs":outputs(),
            "sqlite":{"enable":true,"migrationLocation":"schema/sqlite"},
            "migrationDiff":{"baseline":"old.json","outputDirectory":"schema/sqlite","version":1}
        }},
        "custom":{"sql":{
            "templateDirectory":"classpath:custom/db",
            "sqlite":{"enable":true,"migrationLocation":"schema/sqlite"},
            "outputs":outputs()
        }}
    });
    let error =
        normalize_with_policy(&config, Policy::new().with_backend::<Generator>()).unwrap_err();
    assert!(
        error.contains("smithplates.python.sql.migrationDiff: version must be an Integer >= 2"),
        "{error}"
    );
    assert!(
        error.contains(
            "smithplates.python.sql.migrationDiff.outputDirectory must be separate from custom.sql.sqlite.migrationLocation"
        ),
        "{error}"
    );
}
