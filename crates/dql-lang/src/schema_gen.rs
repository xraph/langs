//! Draft 2020-12 JSON Schema and Markdown step reference generators.

use std::fmt::Write as _;

use crate::catalogue::{StepKind, catalogue};
use crate::json_codec::{self, DocValue};

struct StepSpec {
    required: &'static [&'static str],
    optional: &'static [&'static str],
}

const fn step_spec(kind: StepKind) -> StepSpec {
    if let Some(spec) = step_spec_shape(kind) {
        spec
    } else if let Some(spec) = step_spec_agg_join(kind) {
        spec
    } else {
        step_spec_flow_write(kind)
    }
}

const fn step_spec_shape(kind: StepKind) -> Option<StepSpec> {
    Some(match kind {
        StepKind::Filter => StepSpec {
            required: &["where"],
            optional: &[],
        },
        StepKind::Project => StepSpec {
            required: &[],
            optional: &["select", "drop"],
        },
        StepKind::Rename => StepSpec {
            required: &["map"],
            optional: &[],
        },
        StepKind::Drop | StepKind::Returning => StepSpec {
            required: &["columns"],
            optional: &[],
        },
        StepKind::Compute => StepSpec {
            required: &["as"],
            optional: &["kind", "expr", "formula"],
        },
        StepKind::Sheet => StepSpec {
            required: &["formulas"],
            optional: &["onError", "columnBudgetBytes"],
        },
        StepKind::Transform => StepSpec {
            required: &["compute"],
            optional: &["drop", "replace"],
        },
        StepKind::Cast => StepSpec {
            required: &["casts"],
            optional: &[],
        },
        StepKind::DropNulls => StepSpec {
            required: &[],
            optional: &["columns", "any"],
        },
        StepKind::FillNulls => StepSpec {
            required: &[],
            optional: &["columns", "method", "value", "partitionBy", "orderBy"],
        },
        StepKind::Flatten => StepSpec {
            required: &["field"],
            optional: &["as", "indexAs", "preserveEmpty"],
        },
        StepKind::UnnestObject => StepSpec {
            required: &["field"],
            optional: &["prefix", "drop"],
        },
        StepKind::Nest => StepSpec {
            required: &["by", "into"],
            optional: &["include"],
        },
        StepKind::Pivot => StepSpec {
            required: &["columnKey", "valueField"],
            optional: &["rowKeys", "aggregate", "fillValue", "prefix"],
        },
        StepKind::Unpivot => StepSpec {
            required: &["nameAs", "valueAs"],
            optional: &["idCols", "valueCols"],
        },
        StepKind::Distinct => StepSpec {
            required: &[],
            optional: &["by"],
        },
        StepKind::Dedupe => StepSpec {
            required: &["by"],
            optional: &["keep", "orderBy"],
        },
        StepKind::Sample => StepSpec {
            required: &[],
            optional: &["n", "ratio", "seed", "method"],
        },
        _ => return None,
    })
}

const fn step_spec_agg_join(kind: StepKind) -> Option<StepSpec> {
    Some(match kind {
        StepKind::Assert => StepSpec {
            required: &["expr"],
            optional: &["scope", "message"],
        },
        StepKind::TimeBucket => StepSpec {
            required: &["field", "interval", "as"],
            optional: &["tz", "origin"],
        },
        StepKind::Gapfill => StepSpec {
            required: &["field", "interval"],
            optional: &["start", "end", "to", "method", "value", "groupBy", "carry"],
        },
        StepKind::Sort => StepSpec {
            required: &["by"],
            optional: &[],
        },
        StepKind::Limit | StepKind::Skip => StepSpec {
            required: &["n"],
            optional: &[],
        },
        StepKind::TopPerGroup => StepSpec {
            required: &["n", "by"],
            optional: &["partitionBy"],
        },
        StepKind::GroupBy => StepSpec {
            required: &["keys"],
            optional: &[],
        },
        StepKind::Aggregate => StepSpec {
            required: &["aggs"],
            optional: &["keys"],
        },
        StepKind::Histogram => StepSpec {
            required: &["field", "bins"],
            optional: &["min", "max", "asCount", "asStart", "asEnd"],
        },
        StepKind::Window => StepSpec {
            required: &["fn", "as"],
            optional: &["field", "offset", "default", "partitionBy", "orderBy"],
        },
        StepKind::Lookup => StepSpec {
            required: &["dataset", "on"],
            optional: &["mode", "as", "select", "where", "limit", "cacheTtlMs"],
        },
        StepKind::Join => StepSpec {
            required: &["type", "dataset", "on"],
            optional: &["as", "select", "where", "limit"],
        },
        StepKind::AsofJoin => StepSpec {
            required: &["dataset", "leftTime", "rightTime"],
            optional: &[
                "leftKey",
                "rightKey",
                "direction",
                "tolerance",
                "as",
                "select",
                "where",
                "limit",
            ],
        },
        StepKind::CrossJoin => StepSpec {
            required: &["dataset"],
            optional: &["as", "select", "where", "limit"],
        },
        _ => return None,
    })
}

const fn step_spec_flow_write(kind: StepKind) -> StepSpec {
    match kind {
        StepKind::Intersect => StepSpec {
            required: &["sources"],
            optional: &["by"],
        },
        StepKind::Except => StepSpec {
            required: &["left", "right"],
            optional: &["by"],
        },
        StepKind::Merge => StepSpec {
            required: &["sources"],
            optional: &[],
        },
        StepKind::Branch => StepSpec {
            required: &["when", "then"],
            optional: &["else"],
        },
        StepKind::Tap => StepSpec {
            required: &[],
            optional: &["label"],
        },
        StepKind::CallFunction => StepSpec {
            required: &["name"],
            optional: &["args", "as", "mode", "pure", "literalArgs"],
        },
        StepKind::CallApp => StepSpec {
            required: &["appId"],
            optional: &["method", "payload", "capability", "batch", "dataset"],
        },
        StepKind::Algo => StepSpec {
            required: &["name"],
            optional: &["params"],
        },
        StepKind::AsOf => StepSpec {
            required: &["at"],
            optional: &[],
        },
        StepKind::Match => StepSpec {
            required: &["columns", "for"],
            optional: &["as"],
        },
        StepKind::Near => StepSpec {
            required: &["field", "to"],
            optional: &["within", "as"],
        },
        StepKind::Walk => StepSpec {
            required: &["links"],
            optional: &[
                "start",
                "direction",
                "to",
                "depthFrom",
                "depth",
                "rule",
                "path",
                "budget",
                "as",
            ],
        },
        StepKind::With => StepSpec {
            required: &["link"],
            optional: &["as", "select", "where", "orderBy", "limit"],
        },
        StepKind::Set => StepSpec {
            required: &["set"],
            optional: &[],
        },
        _ => StepSpec {
            required: &["rows"],
            optional: &[],
        },
    }
}

fn s(val: &str) -> DocValue {
    DocValue::Text(val.to_string())
}

fn obj(pairs: Vec<(&str, DocValue)>) -> DocValue {
    DocValue::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn list(items: Vec<DocValue>) -> DocValue {
    DocValue::List(items)
}

fn str_enum(vals: &[&str]) -> DocValue {
    obj(vec![("enum", list(vals.iter().map(|v| s(v)).collect()))])
}

fn pipe_doc_schema() -> DocValue {
    obj(vec![
        ("type", s("object")),
        ("required", list(vec![s("mode"), s("from")])),
        ("additionalProperties", DocValue::Bool(false)),
        (
            "properties",
            obj(vec![
                ("mode", obj(vec![("const", s("pipe"))])),
                ("from", obj(vec![("$ref", s("#/$defs/source"))])),
                (
                    "pipe",
                    obj(vec![
                        ("type", s("array")),
                        ("items", obj(vec![("$ref", s("#/$defs/step"))])),
                    ]),
                ),
                (
                    "params",
                    obj(vec![
                        ("type", s("array")),
                        ("items", obj(vec![("$ref", s("#/$defs/paramDecl"))])),
                    ]),
                ),
                ("parameters", obj(vec![("type", s("object"))])),
                ("write", str_enum(&["insert", "upsert", "update", "delete"])),
                (
                    "on",
                    obj(vec![
                        ("type", s("array")),
                        ("items", obj(vec![("type", s("string"))])),
                    ]),
                ),
                ("all", obj(vec![("type", s("boolean"))])),
                ("viz", obj(vec![("$ref", s("#/$defs/viz"))])),
                ("expand", obj(vec![])),
                ("projectId", obj(vec![("type", s("string"))])),
                ("withFormulas", obj(vec![])),
                ("withFunctions", obj(vec![])),
                ("omit_pipe_stats", obj(vec![("type", s("boolean"))])),
            ]),
        ),
    ])
}

fn classic_join_item_schema() -> DocValue {
    obj(vec![
        ("type", s("object")),
        ("required", list(vec![s("dataset"), s("type")])),
        ("additionalProperties", DocValue::Bool(false)),
        (
            "properties",
            obj(vec![
                ("dataset", obj(vec![("type", s("string"))])),
                ("alias", obj(vec![("type", s("string"))])),
                (
                    "type",
                    str_enum(&["inner", "left", "right", "full", "cross"]),
                ),
                (
                    "on",
                    obj(vec![
                        ("type", s("object")),
                        ("required", list(vec![s("left"), s("right")])),
                        ("additionalProperties", DocValue::Bool(false)),
                        (
                            "properties",
                            obj(vec![
                                ("left", obj(vec![("type", s("string"))])),
                                ("right", obj(vec![("type", s("string"))])),
                            ]),
                        ),
                    ]),
                ),
            ]),
        ),
    ])
}

fn classic_doc_schema() -> DocValue {
    let join_item = classic_join_item_schema();
    let computed_item = obj(vec![
        ("type", s("object")),
        ("required", list(vec![s("name"), s("expr")])),
        ("additionalProperties", DocValue::Bool(false)),
        (
            "properties",
            obj(vec![
                ("name", obj(vec![("type", s("string"))])),
                ("expr", obj(vec![("type", s("string"))])),
            ]),
        ),
    ]);
    let aggregate_item = obj(vec![
        ("type", s("object")),
        ("required", list(vec![s("fn"), s("as")])),
        ("additionalProperties", DocValue::Bool(false)),
        (
            "properties",
            obj(vec![
                ("fn", obj(vec![("type", s("string"))])),
                ("field", obj(vec![("type", s("string"))])),
                ("expr", obj(vec![("type", s("string"))])),
                ("args", obj(vec![("type", s("array"))])),
                ("as", obj(vec![("type", s("string"))])),
            ]),
        ),
    ]);
    let select_item = obj(vec![(
        "oneOf",
        list(vec![
            obj(vec![("type", s("string"))]),
            obj(vec![
                ("type", s("object")),
                ("additionalProperties", DocValue::Bool(false)),
                (
                    "properties",
                    obj(vec![
                        ("field", obj(vec![("type", s("string"))])),
                        ("expr", obj(vec![("type", s("string"))])),
                        ("as", obj(vec![("type", s("string"))])),
                    ]),
                ),
            ]),
        ]),
    )]);
    let order_item = obj(vec![
        ("type", s("object")),
        ("additionalProperties", DocValue::Bool(false)),
        (
            "properties",
            obj(vec![
                ("field", obj(vec![("type", s("string"))])),
                ("expr", obj(vec![("type", s("string"))])),
                ("dir", str_enum(&["asc", "desc"])),
                ("nulls", str_enum(&["first", "last"])),
            ]),
        ),
    ]);
    classic_doc_object(
        join_item,
        computed_item,
        aggregate_item,
        select_item,
        order_item,
    )
}

fn classic_doc_object(
    join_item: DocValue,
    computed_item: DocValue,
    aggregate_item: DocValue,
    select_item: DocValue,
    order_item: DocValue,
) -> DocValue {
    obj(vec![
        ("type", s("object")),
        ("required", list(vec![s("from")])),
        ("additionalProperties", DocValue::Bool(false)),
        (
            "properties",
            obj(vec![
                ("mode", obj(vec![("const", s("classic"))])),
                ("from", obj(vec![("$ref", s("#/$defs/source"))])),
                (
                    "params",
                    obj(vec![
                        ("type", s("array")),
                        ("items", obj(vec![("$ref", s("#/$defs/paramDecl"))])),
                    ]),
                ),
                ("parameters", obj(vec![("type", s("object"))])),
                ("viz", obj(vec![("$ref", s("#/$defs/viz"))])),
                ("expand", obj(vec![])),
                ("projectId", obj(vec![("type", s("string"))])),
                ("withFormulas", obj(vec![])),
                ("withFunctions", obj(vec![])),
                ("omit_pipe_stats", obj(vec![("type", s("boolean"))])),
                (
                    "join",
                    obj(vec![("type", s("array")), ("items", join_item)]),
                ),
                ("where", obj(vec![("$ref", s("#/$defs/condition"))])),
                ("having", obj(vec![("$ref", s("#/$defs/condition"))])),
                (
                    "computed",
                    obj(vec![("type", s("array")), ("items", computed_item)]),
                ),
                (
                    "groupBy",
                    obj(vec![
                        ("type", s("array")),
                        ("items", obj(vec![("type", s("string"))])),
                    ]),
                ),
                (
                    "aggregate",
                    obj(vec![("type", s("array")), ("items", aggregate_item)]),
                ),
                (
                    "select",
                    obj(vec![("type", s("array")), ("items", select_item)]),
                ),
                (
                    "orderBy",
                    obj(vec![("type", s("array")), ("items", order_item)]),
                ),
                ("limit", obj(vec![("type", s("integer"))])),
                ("offset", obj(vec![("type", s("integer"))])),
            ]),
        ),
    ])
}

fn source_schema() -> DocValue {
    obj(vec![(
        "oneOf",
        list(vec![
            obj(vec![("type", s("string"))]),
            obj(vec![
                ("type", s("object")),
                ("required", list(vec![s("dataset")])),
                (
                    "properties",
                    obj(vec![("dataset", obj(vec![("type", s("string"))]))]),
                ),
            ]),
            obj(vec![
                ("type", s("object")),
                ("required", list(vec![s("call")])),
                (
                    "properties",
                    obj(vec![
                        ("call", obj(vec![("type", s("string"))])),
                        ("args", obj(vec![("type", s("array"))])),
                        ("named", obj(vec![("type", s("object"))])),
                    ]),
                ),
            ]),
            obj(vec![
                ("type", s("object")),
                ("required", list(vec![s("walk"), s("start"), s("links")])),
                (
                    "properties",
                    obj(vec![
                        ("walk", obj(vec![("type", s("string"))])),
                        ("start", obj(vec![("type", s("array"))])),
                        ("links", obj(vec![("type", s("array"))])),
                    ]),
                ),
            ]),
        ]),
    )])
}

fn condition_schema() -> DocValue {
    let ops = [
        "==",
        "!=",
        ">",
        ">=",
        "<",
        "<=",
        "in",
        "not_in",
        "between",
        "is_null",
        "is_not_null",
        "starts_with",
        "ends_with",
        "contains",
        "istarts_with",
        "iends_with",
        "icontains",
        "like",
        "not_like",
        "ilike",
        "not_ilike",
    ];
    obj(vec![(
        "oneOf",
        list(vec![
            obj(vec![("type", s("string"))]),
            obj(vec![
                ("type", s("object")),
                ("required", list(vec![s("field"), s("op")])),
                (
                    "properties",
                    obj(vec![
                        ("field", obj(vec![("type", s("string"))])),
                        ("op", str_enum(&ops)),
                        (
                            "value",
                            obj(vec![(
                                "anyOf",
                                list(vec![
                                    obj(vec![("$ref", s("#/$defs/wrappers"))]),
                                    obj(vec![]),
                                ]),
                            )]),
                        ),
                    ]),
                ),
            ]),
            obj(vec![
                ("type", s("object")),
                ("required", list(vec![s("and")])),
                (
                    "properties",
                    obj(vec![("and", obj(vec![("type", s("array"))]))]),
                ),
            ]),
            obj(vec![
                ("type", s("object")),
                ("required", list(vec![s("or")])),
                (
                    "properties",
                    obj(vec![("or", obj(vec![("type", s("array"))]))]),
                ),
            ]),
            obj(vec![
                ("type", s("object")),
                ("required", list(vec![s("not")])),
                (
                    "properties",
                    obj(vec![("not", obj(vec![("$ref", s("#/$defs/condition"))]))]),
                ),
            ]),
            obj(vec![
                ("type", s("object")),
                ("required", list(vec![s("expr")])),
                (
                    "properties",
                    obj(vec![("expr", obj(vec![("type", s("string"))]))]),
                ),
            ]),
        ]),
    )])
}

fn wrappers_schema() -> DocValue {
    let wrap = |key: &str, prop: DocValue| {
        obj(vec![
            ("type", s("object")),
            ("required", list(vec![s(key)])),
            ("additionalProperties", DocValue::Bool(false)),
            ("properties", obj(vec![(key, prop)])),
        ])
    };
    obj(vec![(
        "oneOf",
        list(vec![
            wrap("$text", obj(vec![("type", s("string"))])),
            wrap("$param", obj(vec![("type", s("string"))])),
            wrap("$json", obj(vec![])),
        ]),
    )])
}

/// Generates the JSON Schema (draft 2020-12) describing pipe and classic DQL documents.
#[must_use]
pub fn json_schema() -> String {
    let steps: Vec<DocValue> = catalogue()
        .iter()
        .map(|info| {
            let spec = step_spec(info.kind);
            let mut props = vec![
                ("op".to_string(), obj(vec![("const", s(info.op))])),
                ("id".to_string(), obj(vec![("type", s("string"))])),
                ("from".to_string(), obj(vec![("type", s("string"))])),
            ];
            for &k in spec.required.iter().chain(spec.optional.iter()) {
                props.push((k.to_string(), obj(vec![])));
            }
            let mut req = vec![s("op")];
            for &k in spec.required {
                req.push(s(k));
            }
            obj(vec![
                ("type", s("object")),
                ("required", list(req)),
                ("properties", DocValue::Object(props)),
                ("additionalProperties", DocValue::Bool(false)),
            ])
        })
        .collect();

    let schema = obj(vec![
        ("$schema", s("https://json-schema.org/draft/2020-12/schema")),
        ("title", s("DQL Document")),
        (
            "oneOf",
            list(vec![
                obj(vec![("$ref", s("#/$defs/pipeDocument"))]),
                obj(vec![("$ref", s("#/$defs/classicDocument"))]),
            ]),
        ),
        (
            "$defs",
            obj(vec![
                ("pipeDocument", pipe_doc_schema()),
                ("classicDocument", classic_doc_schema()),
                ("source", source_schema()),
                (
                    "paramDecl",
                    obj(vec![
                        ("type", s("object")),
                        ("required", list(vec![s("name"), s("type")])),
                        (
                            "properties",
                            obj(vec![
                                ("name", obj(vec![("type", s("string"))])),
                                (
                                    "type",
                                    str_enum(&[
                                        "string", "int32", "int64", "float", "bool", "datetime",
                                    ]),
                                ),
                                ("required", obj(vec![("type", s("boolean"))])),
                                ("default", obj(vec![])),
                                ("description", obj(vec![])),
                            ]),
                        ),
                    ]),
                ),
                (
                    "viz",
                    obj(vec![
                        ("type", s("object")),
                        (
                            "properties",
                            obj(vec![
                                ("type", obj(vec![("type", s("string"))])),
                                ("config", obj(vec![("type", s("object"))])),
                                ("autoViz", obj(vec![("type", s("boolean"))])),
                            ]),
                        ),
                    ]),
                ),
                ("condition", condition_schema()),
                ("wrappers", wrappers_schema()),
                ("step", obj(vec![("oneOf", list(steps))])),
            ]),
        ),
    ]);

    json_codec::format_json(&schema).unwrap_or_default()
}

fn yes_no(flag: bool) -> &'static str {
    if flag { "yes" } else { "no" }
}

fn format_key_list(keys: &[&str]) -> String {
    if keys.is_empty() {
        return "none".to_string();
    }
    let mut out = String::new();
    for (i, k) in keys.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "`{k}`");
    }
    out
}

/// Generates a Markdown reference page covering all 49 steps from `catalogue()`.
#[must_use]
pub fn step_reference_markdown() -> String {
    let mut out = String::from("# DQL step reference\n\n");
    out.push_str(
        "Every step accepts optional `id` and `from` keys in addition to its own keys.\n\n",
    );
    for info in catalogue() {
        let spec = step_spec(info.kind);
        let _ = writeln!(out, "## `{}`\n", info.op);
        let _ = writeln!(out, "- Aliases: {}", format_key_list(info.aliases));
        let _ = writeln!(out, "- Required keys: {}", format_key_list(spec.required));
        let _ = writeln!(out, "- Optional keys: {}", format_key_list(spec.optional));
        let _ = writeln!(out, "- Streams: {}", yes_no(info.streams));
        let _ = writeln!(out, "- Calls out: {}", yes_no(info.calls_out));
        let _ = writeln!(out, "- Lotaki only: {}", yes_no(info.lotaki_only));
        let _ = writeln!(out, "- Write only: {}\n", yes_no(info.write_only));
    }
    out
}
