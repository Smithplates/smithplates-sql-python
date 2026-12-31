use super::{Programs, inspect};
use crate::{Strategy, View};
use serde_json::{Value, json};
use std::path::Path;

fn protocol(
    model: &Value,
    operation: &str,
    models: &[String],
    run: impl FnOnce(View<'_>, &mut Programs<'_>),
) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("templates/external/sql-additional-templates-override")
        .canonicalize()
        .unwrap();
    let selected = smithplates_codegen_core::model::Service {
        id: "demo#Catalog".into(),
        operations: vec![operation.into()],
    };
    let (schema, ddl) =
        crate::sql_ir::extract_with_ddl(model, std::slice::from_ref(&selected)).unwrap();
    let mut programs = Programs::default();
    programs.sql.schema = Some(&schema);
    programs.sql.sources = ddl.sources;
    run(
        View {
            model,
            language: "python",
            service: &selected.id,
            operations: &selected.operations,
            models,
            subject: None,
            tag: None,
            role: "sql",
            variant: "",
            template: "service_protocol.askama",
            id: "custom.catalog",
            package: "catalog",
            strategy: &Strategy::new("python").unwrap(),
            settings: &json!({"enableExternalTemplates":true}),
            output: &Value::Null,
            root: &root,
        },
        &mut programs,
    );
}

#[test]
fn uuid_imports_and_sparse_collections_match_both_protocols_and_drivers() {
    let model = json!({"smithy":"2.0","shapes":{
        "demo#Catalog":{"type":"service","version":"1","traits":{"smithplates.codegen.sql#sqlService":{}}},
        "demo#Add":{"type":"operation","traits":{"smithplates.codegen.sql#sqlDeriveInsert":{"targetTable":"demo#Entry"}},
            "input":{"target":"smithplates.codegen.sql#DerivedStruct"},"output":{"target":"demo#Created"}},
        "demo#Created":{"type":"structure","members":{"id":{"target":"smithy.api#String","traits":{"smithy.api#required":{}}}}},
        "demo#Entry":{"type":"structure","traits":{"smithplates.codegen.sql#sqlTable":{"name":"entries"}},
            "members":{
                "id":{"target":"smithy.api#String","traits":{"smithplates.codegen.sql#sqlPrimaryKey":{},"smithplates.codegen.sql#sqlAutoUuid":{}}},
                "owner":{"target":"demo#uuid"},
                "token":{"target":"smithy.api#String","traits":{"smithplates.codegen.sql#sqlUuid":{}}},
                "contacts":{"target":"demo#Contacts","traits":{"smithplates.codegen.sql#sqlJson":{},"smithy.api#required":{}}},
                "dense":{"target":"demo#Dense","traits":{"smithplates.codegen.sql#sqlJson":{}}},
                "lookup":{"target":"demo#Lookup","traits":{"smithplates.codegen.sql#sqlJson":{}}}
            }},
        "demo#uuid":{"type":"string","traits":{"smithplates.codegen.sql#sqlUuid":{}}},
        "demo#ContactId":{"type":"string","traits":{"smithplates.codegen.sql#sqlUuid":{}}},
        "demo#Contacts":{"type":"list","traits":{"smithy.api#sparse":{}},"member":{"target":"demo#ContactId"}},
        "demo#Dense":{"type":"list","member":{"target":"demo#ContactId"}},
        "demo#Lookup":{"type":"map","traits":{"smithy.api#sparse":{}},"key":{"target":"smithy.api#String"},"value":{"target":"demo#Contacts"}},
        "smithy.api#String":{"type":"string"}
    }});
    protocol(&model, "demo#Add", &[], |mut v, programs| {
        let custom = programs.render(&v, v.root).unwrap();
        let mut cache = crate::sql_models::Cache::new(&model);
        let sql = crate::sql_ir::extract(&model, &[]).unwrap();
        let mut programs = Programs::default();
        v.template = "models/models.ssp";
        let models = cache.render(&v, &mut programs, &sql).unwrap();
        assert!(models.contains("uuid = uuid_.UUID"));
        assert!(models.contains("id: uuid_.UUID"));
        v.template = "service_protocol.ssp";
        let bundled = cache.render(&v, &mut programs, &sql).unwrap();
        for text in [&custom, &bundled, &models] {
            assert!(text.contains("import uuid as uuid_"));
            assert!(text.contains("contacts: list[ContactId | None]"));
            assert!(text.contains("lookup: dict[str, list[ContactId | None] | None] | None"));
            assert!(text.contains("dense: list[ContactId] | None"));
            assert!(text.contains("token: uuid_.UUID | None"));
        }
        for text in [custom, bundled] {
            assert!(text.contains("    ContactId,"));
            assert!(text.contains("    uuid,"));
        }
        for template in [
            "sqlite/service_aiosqlite.ssp",
            "postgres/service_psycopg.ssp",
        ] {
            v.template = template;
            let repo = crate::sql_repo::render(&v, &mut programs, &sql).unwrap();
            assert!(repo.contains("import uuid as uuid_"));
            assert!(repo.contains("isinstance(value, uuid_.UUID)"));
            assert!(repo.contains("contacts: list[ContactId | None]"));
            assert!(repo.contains("str(_require_uuid(item)) if item is not None else None"));
            assert!(repo.contains("uuid_.UUID(cast(str, item)) if item is not None else None"));
            assert!(repo.contains("if mapped_value is not None else None"));
            assert!(repo.contains("[str(_require_uuid(item)) for item in value]"));
        }
    });
}

#[test]
fn protocol_override_uses_derived_parameters() {
    let model = json!({"smithy":"2.0","shapes":{
        "demo#Catalog":{"type":"service","version":"1","traits":{"smithplates.codegen.sql#sqlService":{}}},
        "demo#AddEntry":{"type":"operation","traits":{"smithplates.codegen.sql#sqlDeriveInsert":{"targetTable":"demo#Entry"}},
            "input":{"target":"smithplates.codegen.sql#DerivedStruct"},"output":{"target":"smithy.api#Integer"}},
        "demo#Entry":{"type":"structure","traits":{"smithplates.codegen.sql#sqlTable":{"name":"entries"}},
            "members":{
                "key":{"target":"smithy.api#Integer","traits":{"smithplates.codegen.sql#sqlPrimaryKey":{},"smithplates.codegen.sql#sqlAutoIncrement":{}}},
                "title":{"target":"smithy.api#String","traits":{"smithy.api#required":{}}},
                "note":{"target":"smithy.api#String"}
            }},
        "smithy.api#String":{"type":"string"},"smithy.api#Integer":{"type":"integer"}
    }});
    protocol(
        &model,
        "demo#AddEntry",
        &["demo#Entry".into()],
        |v, programs| {
            let out = programs.render(&v, v.root).unwrap();
            assert!(out.contains("async def add_entry(\n        self,\n        title: str,\n        note: str | None,\n        *,"), "{out}");
            assert!(out.ends_with(") -> int: ...\n"), "{out}");
            assert!(!out.contains("key:"));

            let context = inspect(&v, &programs.sql).unwrap();
            assert_eq!(context["types"]["sql_protocol"], "Protocol");
            assert_eq!(
                context["values"]["sql_protocol"]["operations"],
                json!([{
                    "name":"add_entry","response":"int",
                    "parameters":[{"name":"title","ty":"str"},{"name":"note","ty":"str | None"}]
                }])
            );
            for other in [
                View {
                    role: "client",
                    ..v
                },
                View {
                    language: "rust",
                    ..v
                },
            ] {
                let context = inspect(&other, &programs.sql).unwrap();
                assert!(context["types"].get("sql_protocol").is_none());
                assert!(
                    programs
                        .render(&other, v.root)
                        .unwrap_err()
                        .contains("unknown template variable `sql_protocol`")
                );
            }
        },
    );
}
