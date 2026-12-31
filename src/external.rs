//! Add the typed SQL protocol to the checked deck context.
use crate::{View, sql_models::SqlContext};
use serde_json::Value;
use smithplates_codegen_core::external as checked;
use std::ops::{Deref, DerefMut};
use std::path::Path;

pub(crate) use checked::record;
mod sql;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, String>;

#[derive(Default)]
pub(crate) struct Programs<'a> {
    templates: checked::Interpreter,
    pub(crate) sql: SqlContext<'a>,
}

impl Programs<'_> {
    pub(crate) fn new(protection: Option<checked::Protection>) -> Self {
        let mut programs = Self::default();
        if let Some(protection) = protection {
            programs.templates.protect(protection);
        }
        programs
    }

    pub(crate) fn render(&mut self, v: &View<'_>, root: &Path) -> Result<String> {
        self.templates
            .render_with(v, root, sql::projection(v, &self.sql))
    }
}

// Pages expose their own typed fields. Only deck templates need the SQL root.
impl Deref for Programs<'_> {
    type Target = checked::Interpreter;

    fn deref(&self) -> &Self::Target {
        &self.templates
    }
}

impl DerefMut for Programs<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.templates
    }
}

pub(crate) fn inspect(v: &View<'_>, sql: &SqlContext<'_>) -> Result<Value> {
    checked::inspect_with(v, sql::projection(v, sql))
}
