//! Python-owned SQL settings and migration policy.
use serde_json::Value;
use smithplates_codegen_core::settings::{Field, Language};
use smithplates_sql_core::settings;

const DIALECTS: [&str; 2] = ["sqlite", "postgres"];

fn exact_error(path: &str, key: &str, name: &str) -> String {
    format!("{path}.{key}: use `{name}` with a non-null object")
}

pub(crate) const SQL_FIELDS: &[(&str, Field)] = &[
    ("migrationEngine", Field::BLOCK.exact(exact_error)),
    ("openTelemetry", Field::PROVIDER),
    ("migrationDiff", Field::BLOCK.exact(exact_error)),
];

pub(crate) const DEFERRED_SQL_FIELDS: &[&str] = &["migrationDiff"];
pub(crate) const EXCLUSIVE_LANGUAGE_KEYS: &[&str] = &["openTelemetry"];
pub(crate) const LANGUAGE_EXPECTED: Option<&str> =
    Some("`templateSourcesDirectory` for bundled languages, or Python-only `openTelemetry`");
pub(crate) const REJECTED_LANGUAGE_KEYS: &[(&str, &str)] = &[(
    "openTelemetry",
    "smithplates.openTelemetry must be under smithplates.python",
)];

pub(crate) fn unknown_language_key(path: &str, key: &str) -> Option<String> {
    (key == "openTelemetry").then(|| {
        format!(
            "{path}.openTelemetry is unsupported; use python, python.http.server, python.http.client or python.sql"
        )
    })
}

pub(crate) fn language_key(
    language: &mut Language<'_>,
    path: &str,
    key: &str,
    value: &mut Value,
) -> bool {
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

pub(crate) fn validate_language(language: &mut Language<'_>, path: &str, config: &mut Value) {
    telemetry(language, path, config, false);
}

pub(crate) fn validate_sql(
    language: &mut Language<'_>,
    path: &str,
    sql: &mut Value,
    bundled: bool,
) {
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

pub(crate) fn validate_sql_post(language: &mut Language<'_>, path: &str, sql: &mut Value) {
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

pub(crate) fn migration_engine_deck(sql: &Value) -> Option<&'static str> {
    (sql["migrationEngine"]["enabled"] == true).then_some("python/src/db/migrations")
}

pub(crate) fn telemetry_deck(settings: &Value, role: &str) -> Option<&'static str> {
    (role == "sql" && settings::instrumented(settings, "sql")).then_some("python/src/db/telemetry")
}

pub(crate) fn migration_diff_present(sql: &Value) -> bool {
    sql.get("migrationDiff").is_some()
}

pub(crate) fn migration_diff_requested(settings: &Value) -> bool {
    settings.as_object().is_some_and(|fields| {
        fields.iter().any(|(key, value)| {
            key.eq_ignore_ascii_case("sql") && value["migrationDiff"].is_object()
        })
    })
}

pub(crate) fn migration_diff_label() -> &'static str {
    "python.sql.migrationDiff"
}

pub(crate) fn migration_output_directory(sql: &Value) -> Option<String> {
    sql["migrationDiff"]["outputDirectory"]
        .as_str()
        .map(str::to_owned)
}
