//! Python annotation view for service protocols. Parameter order, generated
//! columns, table relationships and projections come from the SQL extractor.
use super::{Result, SqlContext, View, checked::Projection, record::expose};
use crate::sql_ir::{Aggregate, Column, Expression, Query, Schema, Select};
use crate::{
    name,
    sql_models::{Imports, SqlView, annotation, input_type, member_optional, response_type},
};
use std::collections::BTreeSet;

struct Protocol {
    operations: Vec<Method>,
    results: Vec<ResultModel>,
    imports: Vec<Import>,
    datetime: bool,
    decimal: bool,
    uuid: bool,
    uuid_module: String,
}

struct Method {
    name: String,
    response: String,
    parameters: Vec<Parameter>,
}

struct ResultModel {
    name: String,
    fields: Vec<Parameter>,
}

struct Parameter {
    name: String,
    ty: String,
}

struct Import {
    module: String,
    names: BTreeSet<String>,
    grouped: bool,
}

expose!(Protocol {
    operations,
    results,
    imports,
    datetime,
    decimal,
    uuid,
    uuid_module
});
expose!(Method {
    name,
    response,
    parameters
});
expose!(ResultModel { name, fields });
expose!(Parameter { name, ty });
expose!(Import {
    module,
    names,
    grouped
});

pub(super) fn projection<'a>(v: &'a View<'a>, sql: &'a SqlContext<'a>) -> Option<Projection<'a>> {
    (v.language == "python" && v.role == "sql")
        .then(|| Projection::new("sql_protocol", move || build(v, sql)))
}

fn build(v: &View<'_>, sql: &SqlContext<'_>) -> Result<Protocol> {
    let schema = sql.schema.ok_or("missing SQL schema for protocol")?;
    let v = &sql.view(v);
    let projections_by_shape = v.projections(schema)?;
    let selected = v.operations.iter().collect::<BTreeSet<_>>();
    let mut operations = vec![];
    let mut results = vec![];
    for op in &schema.services[v.service].operations {
        if !selected.contains(&op.id) {
            continue;
        }
        let query = schema.queries.get(&op.id);
        let parameters = match query {
            Some(q) if op.input == "smithplates.codegen.sql#DerivedStruct" => {
                let table = q
                    .derived_table()
                    .ok_or_else(|| format!("{}: select requires a concrete input", op.id))?;
                q.bound_members()
                    .map(|member| {
                        let column = schema.tables[table]
                            .member(member)
                            .ok_or_else(|| format!("{table}: missing column {member}"))?;
                        parameter(v, table, column, &|_| false)
                    })
                    .collect::<Result<_>>()?
            }
            _ => v.shape(&op.input)["members"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(key, m)| {
                    Ok(Parameter {
                        name: key.clone(),
                        ty: input_type(
                            v,
                            v.shape(&op.input),
                            key,
                            m,
                            projections_by_shape.get(op.input.as_str()),
                        )?,
                    })
                })
                .collect::<Result<_>>()?,
        };
        let mut response = vec![];
        if op.output == "smithplates.codegen.sql#DerivedStruct" {
            let class = format!("{}Result", name(&op.id));
            let fields = match query {
                Some(Query::SelectOne { from, joins, .. }) => {
                    let mut fields: Vec<_> = schema.tables[&from.id]
                        .columns
                        .iter()
                        .map(|c| {
                            parameter(v, &from.id, c, &|alias| {
                                v.shape(&from.id)["members"].get(alias).is_some()
                            })
                        })
                        .collect::<Result<_>>()?;
                    for join in joins {
                        let (key, ty) = crate::sql_models::joined_field(v, join)?;
                        fields.push(Parameter { name: key, ty });
                    }
                    response.push(class.clone());
                    fields
                }
                Some(Query::Select(select)) => {
                    response.push(format!("list[{class}]"));
                    projections(v, schema, select)?
                }
                _ => return Err(format!("{}: no result projection", op.id)),
            };
            results.push(ResultModel {
                name: class,
                fields,
            });
        } else if op.output != "smithy.api#Unit" {
            response.push(response_type(v, &op.output, query)?);
        }
        if matches!(query, Some(Query::SelectOne { .. })) {
            response.push("None".into());
        } else {
            response.extend(op.errors.iter().map(|id| name(id).to_owned()));
        }
        operations.push(Method {
            name: v.strategy.function(name(&op.id)),
            parameters,
            response: if response.is_empty() {
                "None".into()
            } else {
                response.join(" | ")
            },
        });
    }
    results.sort_by(|a, b| a.name.cmp(&b.name));
    let used = operations
        .iter()
        .flat_map(|m| m.parameters.iter().map(|p| &p.ty).chain([&m.response]))
        .chain(results.iter().flat_map(|m| m.fields.iter().map(|p| &p.ty)))
        .map(String::as_str);
    let imports = Imports::protocol(v, used)?;
    Ok(Protocol {
        operations,
        results,
        imports: imports
            .local
            .into_iter()
            .map(|(module, local)| Import {
                module,
                grouped: local.class.is_none(),
                names: local.class.into_iter().chain(local.models).collect(),
            })
            .collect(),
        datetime: imports.datetime,
        decimal: imports.decimal,
        uuid: imports.uuid,
        uuid_module: imports.uuid_module,
    })
}

fn parameter(
    v: &SqlView<'_>,
    table: &str,
    col: &Column,
    shadowed: &dyn Fn(&str) -> bool,
) -> Result<Parameter> {
    let optional = !col.required && !col.primary && col.generation.is_none();
    Ok(Parameter {
        name: col.member.clone(),
        ty: annotation(
            v,
            &col.target,
            &v.shape(table)["members"][&col.member],
            optional,
            shadowed,
        )?,
    })
}

fn projections(v: &SqlView<'_>, schema: &Schema, select: &Select) -> Result<Vec<Parameter>> {
    let names: BTreeSet<_> = select
        .projections
        .iter()
        .map(|p| p.alias.as_str())
        .collect();
    select
        .projections
        .iter()
        .map(|projection| {
            let ty = match &projection.expression {
                Expression::CountAll | Expression::Aggregate(Aggregate::Count, _) => "int".into(),
                Expression::Aggregate(Aggregate::Avg, _) => "float | None".into(),
                Expression::Column(c) | Expression::Aggregate(_, c) => {
                    let (table, col) = select.column(schema, c)?;
                    let member = &v.shape(table)["members"][&col.member];
                    let optional = matches!(projection.expression, Expression::Aggregate(..))
                        || member_optional(v.shape(table), member);
                    annotation(v, &col.target, member, optional, &|alias| {
                        names.contains(alias)
                    })?
                }
            };
            Ok(Parameter {
                name: projection.alias.clone(),
                ty,
            })
        })
        .collect()
}
