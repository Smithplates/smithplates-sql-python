//! Python SQL settings validation for standalone providers.
use serde_json::Value;
use smithplates_codegen_core::settings::{Field, Language};
use smithplates_sql_core::settings::{self, Validation};

const DIALECTS: [&str; 2] = ["sqlite", "postgres"];
const DEFAULT_ROOT_NAMESPACE: &str = "generated";

/// Python settings rules shared by the Python backend and standalone JPA diagnostics.
pub const VALIDATION: Validation = Validation {
    owner: "python",
    sql_fields: &[
        ("migrationEngine", Field::BLOCK.exact(exact_error)),
        ("openTelemetry", Field::PROVIDER),
        ("migrationDiff", Field::BLOCK.exact(exact_error)),
    ],
    deferred_sql_fields: &["migrationDiff"],
    exclusive_language_keys: &["openTelemetry"],
    language_expected: Some(
        "`templateSourcesDirectory` for bundled languages, or Python-only `openTelemetry`",
    ),
    unknown_language_key,
    rejected_language_keys: &[(
        "openTelemetry",
        "smithplates.openTelemetry must be under smithplates.python",
    )],
    bundled_template: |feature| feature == "db",
    default_root_namespace: |_| Some(DEFAULT_ROOT_NAMESPACE),
    validate_sql,
    validate_sql_post,
    language_key,
    validate_language,
    migration_output_directory,
};

/// Shared model languages and namespace defaults for standalone settings readers.
pub const STANDALONE_SHARED_LANGUAGES: &[(&str, &str)] = &[
    ("rust", DEFAULT_ROOT_NAMESPACE),
    ("typescript", DEFAULT_ROOT_NAMESPACE),
    (VALIDATION.owner, DEFAULT_ROOT_NAMESPACE),
];

fn exact_error(path: &str, key: &str, name: &str) -> String {
    format!("{path}.{key}: use `{name}` with a non-null object")
}

fn unknown_language_key(path: &str, key: &str) -> Option<String> {
    (key == "openTelemetry").then(|| {
        format!(
            "{path}.openTelemetry is unsupported; use python, python.http.server, python.http.client or python.sql"
        )
    })
}

fn language_key(language: &mut Language<'_>, path: &str, key: &str, value: &mut Value) -> bool {
    match key {
        "templateSourcesDirectory" => template_sources(language, path, key, value),
        "openTelemetry" => true,
        _ => false,
    }
}

fn template_sources(language: &mut Language<'_>, path: &str, key: &str, value: &Value) -> bool {
    if !language.external() {
        language.errors.push(format!(
            "{path}.{key} requires `enableExternalTemplates` to be true"
        ));
    }
    if value.as_str().is_none_or(|s| s.trim().is_empty()) {
        language
            .errors
            .push(format!("{path}.{key} requires a nonempty path"));
    }
    true
}

fn validate_language(language: &mut Language<'_>, path: &str, config: &mut Value) {
    telemetry(language, path, config, false);
}

fn validate_sql(language: &mut Language<'_>, path: &str, sql: &mut Value, bundled: bool) {
    if let Some(fields) = sql["migrationEngine"].as_object() {
        let path = format!("{path}.migrationEngine");
        for (key, value) in fields {
            if key != "enabled" {
                language
                    .errors
                    .push(format!("{path}.{key} is unknown; expected enabled"));
            } else if !value.is_boolean() {
                language
                    .errors
                    .push(format!("{path}.enabled must be a boolean"));
            }
        }
        if sql["migrationEngine"]["enabled"] == true {
            if !bundled {
                language
                    .errors
                    .push(format!("{path} requires the bundled Python SQL deck"));
            }
            if !DIALECTS.iter().any(|key| sql[*key]["enable"] == true) {
                language
                    .errors
                    .push(format!("{path} requires an enabled SQL dialect"));
            }
        }
    }
    telemetry(language, path, sql, true);
}

fn validate_sql_post(language: &mut Language<'_>, path: &str, sql: &mut Value) {
    if sql.get("migrationDiff").is_some()
        && let Err(e) = smithplates_sql_core::ddl::diff::Config::parse(sql)
    {
        language.errors.push(format!("{path}.migrationDiff: {e}"));
    }
}

fn telemetry(language: &mut Language<'_>, path: &str, value: &mut Value, target: bool) {
    if let Some(flags) = value.get("openTelemetry") {
        let path = format!("{path}.openTelemetry");
        if let Some(fields) = flags.as_object() {
            for (key, field) in fields {
                if !matches!(key.as_str(), "enabled" | "traces" | "metrics") {
                    language.errors.push(format!(
                        "{path}.{key} is unknown; expected enabled, traces or metrics"
                    ));
                } else if !field.is_boolean() {
                    language
                        .errors
                        .push(format!("{path}.{key} must be a boolean"));
                }
            }
        } else {
            language.errors.push(format!("{path} must be an object"));
        }
    }
    if target {
        value["openTelemetry"] = settings::telemetry_effective(language.source, value);
    }
}

fn migration_output_directory(sql: &Value) -> Option<String> {
    sql["migrationDiff"]["outputDirectory"]
        .as_str()
        .map(str::to_owned)
}
