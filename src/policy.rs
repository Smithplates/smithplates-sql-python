//! Python SQL deck selection and migration hooks.
use serde_json::Value;
use smithplates_sql_core::settings;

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
