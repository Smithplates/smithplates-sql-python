//! Generate async Python repositories from a projected Smithy JSON AST.
//!
//! Use [`generate`] for a standalone build. Hosts that combine outputs can
//! use [`Generator`] with the matching version of the SQL planner.

mod external;
mod policy;
mod sql_models;
mod sql_repo;
mod sql_support;

#[doc(hidden)]
pub mod resources {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

use external::Programs;
use serde_json::Value;
#[cfg(test)]
use smithplates_codegen_core::Strategy;
pub use smithplates_codegen_core::{Diagnostic, Generation};
use smithplates_codegen_core::{
    View,
    deck::Source,
    expose, name, namespace,
    planner::Inspection,
    settings::{Field, Language},
};
use smithplates_sql_core::{Backend, Output, ddl, sql_ir};
use smithplates_sql_python_settings::{STANDALONE_SHARED_LANGUAGES, VALIDATION};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// Generate relative paths, file bytes and warnings without publishing files.
/// Pass language-keyed `python.sql` settings and the project root for relative
/// paths to templates and migration baselines.
pub fn generate(model: &Value, settings: &Value, root: &Path) -> Result<Generation, Diagnostic> {
    smithplates_sql_core::generate::<Generator>(model, settings, root)
}

/// Return the typed contexts for a planned output path without running templates.
pub fn inspect(
    model: &Value,
    settings: &Value,
    root: &Path,
    path: &str,
) -> Result<Value, Diagnostic> {
    smithplates_sql_core::inspect::<Generator>(model, settings, root, path)
}

/// Python SQL backend. Use one instance per generation and call
/// [`Backend::finish`] after adding all providers' files to the output tree.
#[derive(Default)]
pub struct Generator {
    enum_modules: BTreeSet<PathBuf>,
}

impl Backend for Generator {
    const LANGUAGE: &'static str = VALIDATION.owner;

    fn asset(key: &str) -> Option<&'static [u8]> {
        // Custom decks can still refer to the original telemetry classpath.
        if let Some(name) = key.strip_prefix("python/src/telemetry/") {
            return resources::asset(&format!("python/src/db/telemetry/{name}"));
        }
        resources::asset(key)
    }

    fn bundled_template(feature: &str) -> bool {
        (VALIDATION.bundled_template)(feature)
    }

    fn default_root_namespace(sql: &Value) -> Option<&'static str> {
        (VALIDATION.default_root_namespace)(sql)
    }

    fn standalone_shared_languages() -> &'static [(&'static str, &'static str)] {
        STANDALONE_SHARED_LANGUAGES
    }

    fn uses_bundled_strategy(_settings: &Value) -> bool {
        true
    }

    fn sql_fields() -> &'static [(&'static str, Field)] {
        VALIDATION.sql_fields
    }

    fn validate_sql(language: &mut Language<'_>, path: &str, sql: &mut Value, bundled: bool) {
        (VALIDATION.validate_sql)(language, path, sql, bundled);
    }

    fn validate_sql_post(language: &mut Language<'_>, path: &str, sql: &mut Value) {
        (VALIDATION.validate_sql_post)(language, path, sql);
    }

    fn deferred_sql_fields() -> &'static [&'static str] {
        VALIDATION.deferred_sql_fields
    }

    fn language_key(language: &mut Language<'_>, path: &str, key: &str, value: &mut Value) -> bool {
        (VALIDATION.language_key)(language, path, key, value)
    }

    fn validate_language(language: &mut Language<'_>, path: &str, config: &mut Value) {
        (VALIDATION.validate_language)(language, path, config);
    }

    fn exclusive_language_keys() -> &'static [&'static str] {
        VALIDATION.exclusive_language_keys
    }

    fn language_expected() -> Option<&'static str> {
        VALIDATION.language_expected
    }

    fn unknown_language_key(path: &str, key: &str) -> Option<String> {
        (VALIDATION.unknown_language_key)(path, key)
    }

    fn rejected_language_keys() -> &'static [(&'static str, &'static str)] {
        VALIDATION.rejected_language_keys
    }

    fn migration_output_directory(sql: &Value) -> Option<String> {
        (VALIDATION.migration_output_directory)(sql)
    }

    fn migration_diff_label() -> &'static str {
        policy::migration_diff_label()
    }

    fn migration_diff_present(sql: &Value) -> bool {
        policy::migration_diff_present(sql)
    }

    fn migration_diff_requested(settings: &Value) -> bool {
        policy::migration_diff_requested(settings)
    }

    fn migration_engine_deck(sql: &Value) -> Option<&'static str> {
        policy::migration_engine_deck(sql)
    }

    fn telemetry_deck(settings: &Value, role: &str) -> Option<&'static str> {
        policy::telemetry_deck(settings, role)
    }

    fn render(
        &mut self,
        output: Output<'_>,
        result: &mut Generation,
        inspect: &mut Inspection<'_>,
    ) -> Result<(), String> {
        let plan = output.plan;
        let mut paths = BTreeMap::new();
        let mut jobs = Vec::new();
        for artifact in output.artifacts {
            plan.jobs(artifact, &mut paths, &mut jobs)?;
        }

        let mut programs = Programs::new(output.protection);
        programs.sql.sources = output.ddl.sources.clone();
        programs.sql.schema = Some(output.schema);
        let mut cache = Cache::new(plan.model);

        // Standalone enums accompany the bundled deck only. A replacement
        // deck controls all of its Python files.
        if inspect.is_none()
            && plan.target["templateDirectory"]
                .as_str()
                .is_none_or(|d| d.trim_end_matches('/') == "classpath:python/src/db")
        {
            for service in plan.services {
                let package = plan.package(namespace(&service.id));
                let view = plan.view(service, &package, "sql");
                for (file, text) in cache.models.enums(&view, &mut programs)? {
                    let path = plan.destination(false, &file)?;
                    if paths.contains_key(&path) {
                        return Err(format!("Duplicate resolved output path '{path}'"));
                    }
                    self.enum_modules.insert(PathBuf::from(&path));
                    result.insert(&path, text.into_bytes())?;
                }
            }
        }

        for (path, artifact, group) in jobs {
            let package = plan.package(namespace(&group.service.id));
            let view = plan.job_view(artifact, &group, &package);
            if artifact.id == "python.sql.db.postgres.testcontainers_stub"
                && sql_support::should_skip(&view, &cache.support)
            {
                continue;
            }
            if let Some((wanted, contexts)) = inspect {
                if path == *wanted && !matches!(artifact.source, Source::Copy(_)) {
                    contexts.push(external::inspect(&view, &programs.sql)?);
                }
                continue;
            }
            let data = match &artifact.source {
                Source::Copy(bytes) => bytes.clone(),
                Source::Template(dir) => programs
                    .render(&view, dir)
                    .map_err(|e| format!("{}: {e}", artifact.id))?
                    .into_bytes(),
                Source::Bundled => {
                    // A model group can narrow the set of reserved class names.
                    let text = if artifact.binding.kind == "model" && group.members.is_some() {
                        Cache::new(plan.model).render(&view, &mut programs, output.schema)
                    } else {
                        cache.render(&view, &mut programs, output.schema)
                    }
                    .map_err(|e| format!("{} ({}): {e}", artifact.id, group.service.id))?;
                    if text.is_empty() {
                        continue;
                    }
                    text.into_bytes()
                }
            };
            result.insert(&path, data)?;
        }
        Ok(())
    }

    fn finish(&self, result: &Generation) -> Result<(), String> {
        // A later output can add a namespace package beside an earlier enum.
        for module in &self.enum_modules {
            let package = module.with_extension("");
            if result
                .artifacts
                .range(package.clone()..)
                .take_while(|(path, _)| path.starts_with(&package))
                .any(|(path, _)| path.extension().is_some_and(|ext| ext == "py"))
            {
                return Err(format!(
                    "SQL enum module '{}' shadows package '{}'",
                    module.display(),
                    package.display()
                ));
            }
        }
        Ok(())
    }
}

struct Cache<'a> {
    models: sql_models::Cache<'a>,
    support: sql_support::Cache<'a>,
}

impl<'a> Cache<'a> {
    fn new(model: &'a Value) -> Self {
        Self {
            models: sql_models::Cache::new(model),
            support: sql_support::Cache::new(model),
        }
    }

    fn render(
        &mut self,
        view: &View<'_>,
        programs: &mut Programs<'_>,
        schema: &sql_ir::Schema,
    ) -> Result<String, String> {
        match view.template {
            "models/models.ssp" | "service_protocol.ssp" => {
                self.models.render(view, programs, schema)
            }
            "postgres/service_psycopg.ssp" | "sqlite/service_aiosqlite.ssp" => {
                sql_repo::render(view, programs, schema)
            }
            _ => sql_support::render(view, &mut self.support, programs),
        }
    }
}
