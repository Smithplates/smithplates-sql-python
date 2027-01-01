use serde_json::{Value, json};
use smithplates_codegen_core::external::Protection;
use smithplates_sql_core::{Backend, Strategy, model, planner, settings};
use smithplates_sql_python::{Generation, Generator, generate, inspect};
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    process::{Command, Output},
};

const PROTOCOL: &str = "src/generated/example/task_repository_protocol.py";

fn tasks() -> Value {
    serde_json::from_str(include_str!("models/sql-enums.json")).unwrap()
}

fn config() -> Value {
    serde_json::from_str(include_str!("settings.json")).unwrap()
}

fn models_only() -> Value {
    json!({"python":{"sql":{"outputs":config()["python"]["sql"]["outputs"]}}})
}

fn text<'a>(out: &'a Generation, path: &str) -> &'a str {
    std::str::from_utf8(&out.artifacts[Path::new(path)]).unwrap()
}

fn cli(root: &Path, settings: &Value, args: &[&str]) -> Output {
    fs::write(root.join("settings.json"), settings.to_string()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_smithplates-sql-python"))
        .current_dir(root)
        .env_remove("SMITHY_ROOT_DIR")
        .env_remove("SMITHY_PLUGIN_DIR")
        .args(["--settings", "settings.json"])
        .args(args)
        .stdin(fs::File::open("tests/models/sql-enums.json").unwrap())
        .output()
        .unwrap()
}

#[test]
fn dialect_free_cli_and_library_share_enum_imports_and_protocol_inspection() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let config = models_only();
    let out = generate(&tasks(), &config, root).unwrap();
    assert!(out.warnings.is_empty());
    assert_eq!(out.artifacts.len(), 5);
    assert!(text(&out, "src/generated/example/task_priority.py").contains("TaskPriority(IntEnum)"));
    assert!(text(&out, "src/generated/example/task_status.py").contains("TaskStatus(StrEnum)"));
    assert!(
        text(&out, PROTOCOL).contains("from generated.example.task_priority import TaskPriority")
    );
    let contexts = inspect(&tasks(), &config, root, PROTOCOL).unwrap();
    assert_eq!(contexts[0]["types"]["sql_protocol"], "Protocol");
    let methods = &contexts[0]["values"]["sql_protocol"]["operations"];
    assert_eq!(
        methods[0]["parameters"][0],
        json!({"name":"label","ty":"str | None"})
    );
    assert_eq!(methods[1]["response"], "Task | None");
    let result = cli(root, &config, &["--inspect", PROTOCOL]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap(),
        contexts
    );
    assert!(!root.join("src").exists());
    for path in ["test/conftest.py", "src/generated/example/task_status.py"] {
        assert_eq!(
            inspect(&tasks(), &config, root, path).unwrap_err().stage,
            "inspection"
        );
    }
    let result = cli(root, &config, &["--output", "out"]);
    assert!(result.status.success(), "{result:?}");
    for (path, bytes) in out.artifacts {
        assert_eq!(fs::read(root.join("out").join(path)).unwrap(), bytes);
    }
}

#[test]
fn replacing_the_deck_controls_all_python_files_and_rejects_the_bundled_engine() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let deck = root.join("deck");
    fs::create_dir(&deck).unwrap();
    fs::write(
        deck.join("outputs.json"),
        json!({"shared":[
            {"id":"custom.methods","artifactKind":"src","template":"methods.txt",
             "outputPath":"{{serviceModuleName}}.txt","binding":{"type":"service"}},
            {"id":"custom.asset","artifactKind":"test","type":"static",
             "filePath":"asset.bin","copyToPath":"file.bin"}
        ]})
        .to_string(),
    )
    .unwrap();
    fs::write(deck.join("asset.bin"), [0, 255]).unwrap();
    let page = deck.join("methods.txt");
    fs::write(
        &page,
        "{% for op in sql_protocol.operations %}{{ op.name }}: {{ op.response }}\n{% endfor %}",
    )
    .unwrap();
    let mut config = config();
    config["python"]["sql"]["templateDirectory"] = "deck".into();
    assert!(
        generate(&tasks(), &config, root)
            .unwrap_err()
            .message
            .contains("enableExternalTemplates")
    );
    config["python"]["enableExternalTemplates"] = true.into();
    let out = generate(&tasks(), &config, root).unwrap();
    let path = "src/generated/task_repository.txt";
    assert_eq!(out.artifacts.len(), 4);
    assert_eq!(
        text(&out, path),
        "create_task: uuid.UUID\nget_task: Task | None\n"
    );
    assert_eq!(out.artifacts[Path::new("test/file.bin")], [0, 255]);
    for dialect in ["sqlite", "postgres"] {
        assert!(
            text(
                &out,
                &format!("db/migrations/{dialect}/v1_initial_schema.sql")
            )
            .contains("CREATE TABLE tasks")
        );
    }
    let result = cli(root, &config, &["--output", "out"]);
    assert!(result.status.success(), "{result:?}");
    fs::write(&page, "{% if false %}{{ sql_protocol.absent }}{% endif %}").unwrap();
    let result = cli(root, &config, &["--output", "out"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("no field `absent` on Protocol"));
    for (file, bytes) in out.artifacts {
        assert_eq!(fs::read(root.join("out").join(file)).unwrap(), bytes);
    }
    let contexts = inspect(&tasks(), &config, root, path).unwrap();
    assert_eq!(contexts[0]["values"]["id"], "custom.methods");
    config["python"]["sql"]["migrationEngine"] = json!({"enabled":true});
    let err = generate(&tasks(), &config, root).unwrap_err();
    assert_eq!(err.stage, "settings");
    assert!(err.message.contains("requires the bundled Python SQL deck"));
}

#[test]
fn ordered_migrations_replace_only_the_selected_runner() {
    for (dialect, runner) in [
        ("sqlite", "sqlite_migrations.py"),
        ("postgres", "psycopg_migrations.py"),
    ] {
        let mut config = models_only();
        config["python"]["sql"]["migrationEngine"] = json!({"enabled":true});
        let error = generate(&tasks(), &config, Path::new(".")).unwrap_err();
        assert!(error.message.contains("requires an enabled SQL dialect"));
        config["python"]["sql"][dialect] = json!({"enable":true,"migrationLocation":"schema"});
        let out = generate(&tasks(), &config, Path::new(".")).unwrap();
        for (path, file) in [
            ("_migration_engine.py".to_string(), "_migration_engine.py"),
            (format!("{dialect}/{runner}"), runner),
        ] {
            let asset = Generator::asset(&format!("python/src/db/migrations/{file}")).unwrap();
            assert_eq!(
                text(&out, &format!("src/generated/example/{path}")).as_bytes(),
                asset
            );
        }
        assert_eq!(
            out.artifacts
                .keys()
                .filter(|p| p.ends_with("v1_initial_schema.sql"))
                .count(),
            1
        );
        assert_eq!(
            out.artifacts
                .keys()
                .filter(|p| p.to_str().unwrap().ends_with("_migrations.py"))
                .count(),
            1
        );
    }
}

#[test]
fn services_filter_repositories_and_leave_schema_validation_intact() {
    let mut config = config();
    config["python"]["sql"]["outputs"][0]["services"] = json!([42]);
    let err = generate(&tasks(), &config, Path::new(".")).unwrap_err();
    assert_eq!(err.stage, "settings");
    assert!(err.message.contains("services[0] must be a string"));
    config["python"]["sql"]["outputs"][0]["services"] = json!(["Missing"]);
    let out = generate(&tasks(), &config, Path::new(".")).unwrap();
    assert_eq!(out.artifacts.len(), 2);
    assert_eq!(
        out.warnings,
        [
            "python.sql.outputs[0]: no @sqlService matches filter; available services: example#TaskRepository"
        ]
    );
    let mut input = tasks();
    input["shapes"]["example#CreateTask"]["traits"]["smithplates.codegen.sql#sqlDeriveInsert"]["targetTable"] =
        "example#Missing".into();
    let err = generate(&input, &config, Path::new(".")).unwrap_err();
    assert!(err.message.contains("example#Missing"), "{err}");
    let mut dialect_free = models_only();
    dialect_free["python"]["sql"]["outputs"] = config["python"]["sql"]["outputs"].take();
    assert_eq!(
        generate(&input, &dialect_free, Path::new(".")).unwrap_err(),
        err
    );
}

#[test]
fn shared_language_deck_errors_precede_standalone_selection() {
    for id in ["rust", "TypeScript", "Python"] {
        let config = json!({(id):{"sql":{"outputs":[]}}});
        let diagnostic = generate(&tasks(), &config, Path::new(".")).unwrap_err();
        assert_eq!(diagnostic.stage, "settings");
        assert_eq!(
            diagnostic.message,
            format!(
                "smithplates.{id}.sql: missing codegen output deck: classpath:{id}/src/db/outputs.json; specify `templateDirectory`\nsmithplates.{id}.sql requires at least one entry in `outputs`"
            )
        );
    }
}

#[test]
fn provider_owned_telemetry_helpers_are_emitted_once_and_follow_sql_overrides() {
    for file in [
        "outputs.json",
        "_otel.py",
        "_otel_db.py",
        "_otel_db_metrics.py",
    ] {
        let bytes = Generator::asset(&format!("python/src/db/telemetry/{file}")).unwrap();
        let old = format!("python/src/telemetry/{file}");
        assert_eq!(Generator::asset(&old), Some(bytes));
        assert!(smithplates_codegen_core::asset(&old).is_none());
    }
    for file in ["_otel_http.py", "_otel_server.py", "_otel_websocket.py"] {
        assert!(Generator::asset(&format!("python/src/telemetry/{file}")).is_none());
        assert!(Generator::asset(&format!("python/src/http/telemetry/{file}")).is_none());
    }
    let directory = smithplates_codegen_core::deck::Directory::Builtin(
        "python/src/db/telemetry".into(),
        Generator::asset,
    );
    let artifacts = directory
        .load()
        .unwrap()
        .expand(&directory, "sql", &["sql".into()], true)
        .unwrap();
    assert_eq!(
        artifacts
            .iter()
            .map(|artifact| (artifact.id.as_str(), artifact.path.as_str()))
            .collect::<Vec<_>>(),
        [
            ("python.telemetry.core", "smithplates/codegen/_otel.py"),
            ("python.telemetry.db", "smithplates/codegen/_otel_db.py"),
            (
                "python.telemetry.db_metrics",
                "smithplates/codegen/_otel_db_metrics.py"
            ),
        ]
    );

    let dir = Path::new("src/generated/smithplates/codegen");
    let files = |out: &Generation| {
        out.artifacts
            .keys()
            .filter_map(|path| path.strip_prefix(dir).ok())
            .map(|path| path.to_string_lossy().into_owned())
            .filter(|path| path.starts_with("_otel"))
            .collect::<BTreeSet<_>>()
    };
    let all = BTreeSet::from([
        "_otel.py".to_string(),
        "_otel_db.py".to_string(),
        "_otel_db_metrics.py".to_string(),
    ]);
    for (global, sql, expected) in [
        (json!({"enabled":false}), json!({}), BTreeSet::new()),
        (json!({"enabled":true}), json!({}), all.clone()),
        (
            json!({"enabled":true,"metrics":false}),
            json!({}),
            all.clone(),
        ),
        (
            json!({"enabled":true,"traces":false}),
            json!({}),
            all.clone(),
        ),
        (
            json!({"enabled":true,"traces":false,"metrics":false}),
            json!({}),
            BTreeSet::new(),
        ),
        (
            json!({"enabled":false}),
            json!({"enabled":true}),
            all.clone(),
        ),
        (
            json!({"enabled":true}),
            json!({"enabled":false}),
            BTreeSet::new(),
        ),
    ] {
        let mut config = config();
        config["python"]["openTelemetry"] = global;
        config["python"]["sql"]["openTelemetry"] = sql;
        let out = generate(&tasks(), &config, Path::new(".")).unwrap();
        assert_eq!(files(&out), expected);
        for file in expected {
            let key = format!("python/src/db/telemetry/{file}");
            assert_eq!(
                out.artifacts[&dir.join(&file)],
                Generator::asset(&key).unwrap()
            );
        }
    }

    let mut config = config();
    let python = &mut config["python"];
    python["openTelemetry"] = json!({"enabled":true,"metrics":false});
    python["sql"]["openTelemetry"] = json!({"metrics":true,"traces":false});
    let entry = &python["sql"]["outputs"][0];
    python["sql"]["outputs"] = json!([entry, entry]);
    let out = generate(&tasks(), &config, Path::new(".")).unwrap();
    assert_eq!(
        out.artifacts.keys().filter(|p| p.starts_with(dir)).count(),
        3
    );
    for file in ["_otel.py", "_otel_db.py", "_otel_db_metrics.py"] {
        let key = format!("python/src/db/telemetry/{file}");
        assert_eq!(
            out.artifacts[&dir.join(file)],
            Generator::asset(&key).unwrap()
        );
    }
    for file in [
        "sqlite/task_repository_aiosqlite.py",
        "sqlite/sqlite_transaction_run.py",
        "postgres/task_repository_psycopg.py",
        "postgres/psycopg_transaction_run.py",
    ] {
        let page = text(&out, &format!("src/generated/example/{file}"));
        assert!(page.contains("traces=False, metrics=True"), "{file}");
    }
    config["python"]["sql"]["openTelemetry"]["metrics"] = false.into();
    let out = generate(&tasks(), &config, Path::new(".")).unwrap();
    assert!(!out.artifacts.keys().any(|p| p.starts_with(dir)));
}

#[test]
fn edited_pages_are_checked_on_every_generation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let pages = root.join("pages/sql_models");
    fs::create_dir_all(&pages).unwrap();
    for file in fs::read_dir("templates/sql_models").unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), pages.join(file.file_name())).unwrap();
    }
    let mut config = models_only();
    let original = generate(&tasks(), &config, root).unwrap();
    config["python"]["enableExternalTemplates"] = true.into();
    config["python"]["templateSourcesDirectory"] = "pages".into();
    let run = || generate(&tasks(), &config, root);
    assert_eq!(run().unwrap(), original);
    let page = pages.join("protocol.py.askama");
    fs::write(&page, "{% if false %}{{ imports.unknown }}{% endif %}").unwrap();
    let error = run().unwrap_err();
    assert!(error.message.contains("sql_models/protocol.py.askama"));
    assert!(error.message.contains("no field `unknown`"));
    fs::write(&page, "# edited {{ service }}").unwrap();
    assert!(text(&run().unwrap(), PROTOCOL).ends_with("# edited TaskRepository\n"));
}

#[test]
fn composition_checks_protected_includes_and_late_enum_shadows() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let pages = root.join("pages/sql_models");
    fs::create_dir_all(&pages).unwrap();
    for file in ["enum", "models", "protocol"] {
        fs::write(pages.join(format!("{file}.py.askama")), "# edited").unwrap();
    }
    fs::write(
        pages.join("models.py.askama"),
        r#"{% include "shared.py" %}"#,
    )
    .unwrap();
    let shared = root.join("pages/shared.py");
    fs::write(&shared, "# changed").unwrap();
    let mut config = models_only();
    config["python"]["enableExternalTemplates"] = true.into();
    config["python"]["templateSourcesDirectory"] = "pages".into();
    let config = settings::normalize_for::<Generator>(&config).unwrap();
    let model = model::normalize(&tasks()).unwrap();
    let strategy = Strategy::new("python").unwrap();
    let target = planner::Target {
        language: Generator::LANGUAGE,
        settings: &config["python"],
        root,
        strategy: &strategy,
        asset: Generator::asset,
        include: |_, _| true,
        protection: Some(Protection {
            lookup: |name| (name == "shared.py").then_some(b"# protected"),
            reason: "protected source changed",
        }),
    };
    let render = || {
        let mut out = Generation::default();
        let mut generator = Generator::default();
        let capabilities = planner::Capabilities::for_backend::<Generator>();
        let plan = planner::Schema::extract_with_capabilities(
            &model,
            &config["python"]["sql"],
            root,
            &mut out,
            capabilities,
        )?;
        plan.render(
            &target,
            capabilities,
            &mut out,
            &mut None,
            |output, out, inspect| generator.render(output, out, inspect),
        )?;
        Ok::<_, String>((generator, out))
    };
    let error = render().err().unwrap();
    assert!(
        error.contains("shared.py: protected source changed"),
        "{error}"
    );
    fs::write(&shared, "# protected").unwrap();
    let (generator, mut out) = render().unwrap();
    generator.finish(&out).unwrap();
    out.insert("src/generated/example/task_status/__init__.py", vec![])
        .unwrap();
    let error = generator.finish(&out).unwrap_err();
    assert!(
        error.contains("task_status.py' shadows package 'src/generated/example/task_status'"),
        "{error}"
    );
}
