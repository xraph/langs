//! Integration tests for identifier validation, alias/param allocation, options, and redaction.

use std::collections::BTreeMap;

use dql_lang::ErrorKind;
use dql_sql::{
    AliasAllocator, AliasPrefix, Dialect, ParamAllocator, PlanIdentError, PushdownReason, SqlBind,
    SqlColumnMeta, SqlOptions, SqlParam, SqlTableSchema, SqlType, TimestampPrecision, quote_ident,
    validate_non_negative_bound, validate_plan_ident, validate_schema_ident,
    validate_window_offset,
};

fn text_col(name: &str) -> SqlColumnMeta {
    SqlColumnMeta {
        name: name.to_string(),
        ty: SqlType::Text,
        nullable: false,
        may_have_nan_or_inf: false,
        unique: false,
        ascii_only: true,
        ts_precision: TimestampPrecision::UnknownOrSubMicro,
    }
}

fn typed_col(name: &str, ty: SqlType) -> SqlColumnMeta {
    SqlColumnMeta {
        name: name.to_string(),
        ty,
        nullable: true,
        may_have_nan_or_inf: false,
        unique: false,
        ascii_only: true,
        ts_precision: TimestampPrecision::PostgresMicros,
    }
}

fn base_schema(expose_tenant: bool) -> SqlTableSchema {
    SqlTableSchema {
        tenant_column: "tenant_id".to_string(),
        expose_tenant_column: expose_tenant,
        columns: vec![text_col("tenant_id"), typed_col("id", SqlType::Int)],
        stable_order: vec!["id".to_string()],
    }
}

fn options_with_schema(dialect: Dialect, table: &str, schema: SqlTableSchema) -> SqlOptions {
    let mut tables = BTreeMap::new();
    tables.insert(table.to_string(), schema);
    SqlOptions::new(dialect, tables)
}

#[test]
fn validate_schema_ident_accepts_valid_and_exact_byte_cap() {
    assert!(validate_schema_ident("asset", 63).is_ok());
    assert!(validate_schema_ident("a", 1).is_ok());
    assert!(validate_schema_ident(&"k".repeat(63), 63).is_ok());
    // "é" is 2 UTF-8 bytes; 3 chars = 6 bytes fits exactly in cap 6.
    assert!(validate_schema_ident("ééé", 6).is_ok());
    // Cap 0 disables length checking.
    assert!(validate_schema_ident(&"z".repeat(200), 0).is_ok());
}

#[test]
fn validate_schema_ident_rejects_bad_names_without_echoing_value() {
    let cases = [
        ("", 63),
        ("", 0),
        ("\0", 63),
        ("\0canary_start", 63),
        ("canary\0mid", 63),
        ("canary_end\0", 63),
        ("canary\0nul_unchecked", 0),
        ("canary_too_long_abcdef", 10),
        // 4 chars <= cap 6, but 8 UTF-8 bytes > cap 6.
        ("éééé", 6),
    ];
    for (name, max_bytes) in cases {
        let err = validate_schema_ident(name, max_bytes).expect_err("identifier should fail");
        assert_eq!(err.kind, ErrorKind::BadValue, "name len={}", name.len());
        assert_ne!(err.message, "");
        let displayed = format!("{err}");
        let debugged = format!("{err:?}");
        if !name.is_empty() {
            assert!(!err.message.contains(name), "message echoed identifier");
            assert!(!displayed.contains(name), "display echoed identifier");
            assert!(!debugged.contains(name), "debug echoed identifier");
        }
        assert!(!err.message.contains("canary"));
        assert!(!displayed.contains("canary"));
        assert!(!debugged.contains("canary"));
    }
}

#[test]
fn validate_plan_ident_and_into_dql_error_contracts() {
    assert_eq!(validate_plan_ident("asset_id", 63), Ok(()));
    assert_eq!(validate_plan_ident("ééé", 6), Ok(()));
    assert_eq!(validate_plan_ident(&"p".repeat(150), 0), Ok(()));

    assert_eq!(validate_plan_ident("", 63), Err(PlanIdentError::Empty));
    assert_eq!(validate_plan_ident("", 0), Err(PlanIdentError::Empty));
    assert_eq!(
        validate_plan_ident("\0", 63),
        Err(PlanIdentError::ContainsNul)
    );
    assert_eq!(
        validate_plan_ident("\0lead", 63),
        Err(PlanIdentError::ContainsNul)
    );
    assert_eq!(
        validate_plan_ident("a\0b", 63),
        Err(PlanIdentError::ContainsNul)
    );
    assert_eq!(
        validate_plan_ident("tail\0", 63),
        Err(PlanIdentError::ContainsNul)
    );
    assert_eq!(
        validate_plan_ident("secret\0nul", 0),
        Err(PlanIdentError::ContainsNul)
    );
    assert_eq!(
        validate_plan_ident(&"x".repeat(64), 63),
        Err(PlanIdentError::TooLong)
    );
    // 4 chars <= cap 6, but 8 UTF-8 bytes > cap 6.
    assert_eq!(validate_plan_ident("éééé", 6), Err(PlanIdentError::TooLong));

    for kind in [
        PlanIdentError::Empty,
        PlanIdentError::ContainsNul,
        PlanIdentError::TooLong,
    ] {
        let err = kind.into_dql_error();
        assert_eq!(err.kind, ErrorKind::BadValue);
        assert_ne!(err.message, "");
        assert!(!err.message.contains('\0'));
    }
}

#[test]
fn quote_ident_escapes_quotes_injections_newlines_and_unicode() {
    assert_eq!(quote_ident("asset"), "\"asset\"");
    assert_eq!(quote_ident(""), "\"\"");
    assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
    assert_eq!(quote_ident("a\"\"b"), "\"a\"\"\"\"b\"");
    assert_eq!(quote_ident("\""), "\"\"\"\"");
    assert_eq!(quote_ident("' OR 1=1 --"), "\"' OR 1=1 --\"");
    assert_eq!(
        quote_ident("\"; DROP TABLE asset; --"),
        "\"\"\"; DROP TABLE asset; --\""
    );
    assert_eq!(quote_ident("col\nline"), "\"col\nline\"");
    assert_eq!(quote_ident("täck\"é"), "\"täck\"\"é\"");
}

#[test]
fn validate_non_negative_bound_checks_range() {
    assert_eq!(validate_non_negative_bound(0), Ok(0));
    assert_eq!(validate_non_negative_bound(1), Ok(1));
    assert_eq!(
        validate_non_negative_bound(i64::MAX),
        Ok(9_223_372_036_854_775_807_u64)
    );
    assert_eq!(
        validate_non_negative_bound(-1),
        Err(PushdownReason::UnbindableValue)
    );
    assert_eq!(
        validate_non_negative_bound(i64::MIN),
        Err(PushdownReason::UnbindableValue)
    );
}

#[test]
fn validate_window_offset_respects_dialect_bounds() {
    let i32_max = i64::from(i32::MAX);
    let over_i32 = i32_max + 1;
    let i32_max_u64 = 2_147_483_647_u64;
    let over_i32_u64 = 2_147_483_648_u64;

    for dialect in [Dialect::Postgres, Dialect::Sqlite] {
        assert_eq!(
            validate_window_offset(dialect, 0),
            Err(PushdownReason::UnbindableValue)
        );
        assert_eq!(
            validate_window_offset(dialect, -1),
            Err(PushdownReason::UnbindableValue)
        );
        assert_eq!(
            validate_window_offset(dialect, i64::MIN),
            Err(PushdownReason::UnbindableValue)
        );
        assert_eq!(validate_window_offset(dialect, 1), Ok(1));
        assert_eq!(validate_window_offset(dialect, i32_max), Ok(i32_max_u64));
    }

    assert_eq!(
        validate_window_offset(Dialect::Postgres, over_i32),
        Err(PushdownReason::DialectUnsupported)
    );
    assert_eq!(
        validate_window_offset(Dialect::Postgres, i64::MAX),
        Err(PushdownReason::DialectUnsupported)
    );
    assert_eq!(
        validate_window_offset(Dialect::Sqlite, over_i32),
        Ok(over_i32_u64)
    );
    assert_eq!(
        validate_window_offset(Dialect::Sqlite, i64::MAX),
        Ok(9_223_372_036_854_775_807_u64)
    );
}

#[test]
fn alias_prefix_lists_all_ten_prefixes() {
    let expected = [
        (AliasPrefix::Table, "_t"),
        (AliasPrefix::Stage, "_s"),
        (AliasPrefix::Base, "_b"),
        (AliasPrefix::RightBase, "_rb"),
        (AliasPrefix::Left, "_l"),
        (AliasPrefix::Right, "_r"),
        (AliasPrefix::Ord, "_ord"),
        (AliasPrefix::RightOrd, "_r_ord"),
        (AliasPrefix::Matched, "_matched"),
        (AliasPrefix::RowNum, "_rn"),
    ];
    assert_eq!(AliasPrefix::ALL.len(), 10);
    for (prefix, base) in expected {
        assert_eq!(prefix.base(), base);
    }
    let all_bases: Vec<&str> = AliasPrefix::ALL.iter().map(|p| p.base()).collect();
    let expected_bases: Vec<&str> = expected.iter().map(|(_, b)| *b).collect();
    assert_eq!(all_bases, expected_bases);
}

#[test]
fn alias_allocator_default_sequence_and_reservation() {
    let mut alloc = AliasAllocator::new([], 63);
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Table), Ok("_t0".into()));
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Table), Ok("_t1".into()));
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Stage), Ok("_s0".into()));
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Base), Ok("_b0".into()));
    assert_eq!(
        alloc.alloc_numbered(AliasPrefix::RightBase),
        Ok("_rb0".into())
    );
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Left), Ok("_l0".into()));
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Right), Ok("_r0".into()));
    assert_eq!(alloc.alloc_unique(AliasPrefix::Ord), Ok("_ord".into()));
    assert_eq!(
        alloc.alloc_unique(AliasPrefix::RightOrd),
        Ok("_r_ord".into())
    );
    assert_eq!(
        alloc.alloc_unique(AliasPrefix::Matched),
        Ok("_matched".into())
    );
    assert_eq!(alloc.alloc_unique(AliasPrefix::RowNum), Ok("_rn".into()));

    for name in [
        "_t0", "_T0", "_t1", "_s0", "_b0", "_rb0", "_l0", "_r0", "_ord", "_ORD", "_r_ord",
        "_matched", "_MATCHED", "_rn", "_RN",
    ] {
        assert!(alloc.contains(name), "expected {name} to be reserved");
    }
    assert!(!alloc.contains("_t2"));
}

#[test]
fn alias_allocator_handles_ascii_case_folding_and_non_ascii_distinctness() {
    let mut alloc = AliasAllocator::new(
        [
            "_T0", "_S0", "_B0", "_RB0", "_L0", "_R0", "_ORD", "_R_ORD", "_matched", "_rn",
        ],
        63,
    );
    alloc.reserve("_MATCHED");
    alloc.reserve("_RN");
    alloc.reserve("_ord0");

    for probe in [
        "_t0", "_T0", "_s0", "_b0", "_rb0", "_l0", "_r0", "_ord", "_ORD", "_ord0", "_r_ord",
        "_matched", "_MATCHED", "_rn", "_RN",
    ] {
        assert!(alloc.contains(probe), "expected collision for {probe}");
    }

    assert_eq!(alloc.alloc_numbered(AliasPrefix::Table), Ok("_t1".into()));
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Stage), Ok("_s1".into()));
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Base), Ok("_b1".into()));
    assert_eq!(
        alloc.alloc_numbered(AliasPrefix::RightBase),
        Ok("_rb1".into())
    );
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Left), Ok("_l1".into()));
    assert_eq!(alloc.alloc_numbered(AliasPrefix::Right), Ok("_r1".into()));
    assert_eq!(alloc.alloc_unique(AliasPrefix::Ord), Ok("_ord1".into()));
    assert_eq!(
        alloc.alloc_unique(AliasPrefix::RightOrd),
        Ok("_r_ord0".into())
    );
    assert_eq!(
        alloc.alloc_unique(AliasPrefix::Matched),
        Ok("_matched0".into())
    );
    assert_eq!(alloc.alloc_unique(AliasPrefix::RowNum), Ok("_rn0".into()));

    // Non-ASCII characters stay distinct under ASCII lowercasing.
    alloc.reserve("é");
    assert!(alloc.contains("é"));
    assert!(!alloc.contains("É"));
    alloc.reserve("É");
    assert!(alloc.contains("É"));
}

#[test]
fn alias_allocator_enforces_max_ident_bytes_and_unchecked_zero() {
    let mut too_tight = AliasAllocator::new([], 2);
    assert_eq!(
        too_tight.alloc_numbered(AliasPrefix::Table),
        Err(PushdownReason::IdentTooLong)
    );
    assert_eq!(
        too_tight.alloc_unique(AliasPrefix::Ord),
        Err(PushdownReason::IdentTooLong)
    );

    let reserved_ten: Vec<String> = (0..10).map(|i| format!("_t{i}")).collect();
    let refs: Vec<&str> = reserved_ten.iter().map(String::as_str).collect();
    let mut overflow_numbered = AliasAllocator::new(refs.iter().copied(), 3);
    assert_eq!(
        overflow_numbered.alloc_numbered(AliasPrefix::Table),
        Err(PushdownReason::IdentTooLong)
    );

    let mut overflow_unique = AliasAllocator::new(["_ORD"], 4);
    assert_eq!(
        overflow_unique.alloc_unique(AliasPrefix::Ord),
        Err(PushdownReason::IdentTooLong)
    );

    let mut overflow_matched = AliasAllocator::new([], 7);
    assert_eq!(
        overflow_matched.alloc_unique(AliasPrefix::Matched),
        Err(PushdownReason::IdentTooLong)
    );

    let mut exact_matched = AliasAllocator::new([], 8);
    assert_eq!(
        exact_matched.alloc_unique(AliasPrefix::Matched),
        Ok("_matched".into())
    );
    assert_eq!(
        exact_matched.alloc_unique(AliasPrefix::Matched),
        Err(PushdownReason::IdentTooLong)
    );

    let long_reserved = "x".repeat(63);
    let mut pg_cap = AliasAllocator::new([long_reserved.as_str()], 63);
    assert!(pg_cap.contains(&"X".repeat(63)));
    assert_eq!(pg_cap.alloc_numbered(AliasPrefix::Table), Ok("_t0".into()));
    assert_eq!(
        pg_cap.alloc_unique(AliasPrefix::Matched),
        Ok("_matched".into())
    );

    let mut unchecked = AliasAllocator::new(refs.iter().copied(), 0);
    assert_eq!(
        unchecked.alloc_numbered(AliasPrefix::Table),
        Ok("_t10".into())
    );
}

#[test]
fn param_allocator_postgres_and_sqlite_placeholders_and_guards() {
    let mut pg = ParamAllocator::new(Dialect::Postgres, 5);
    assert!(pg.is_empty());
    assert_eq!(pg.len(), 0);

    assert_eq!(pg.push(None, SqlBind::Null), Ok("$1".into()));
    assert_eq!(
        pg.push(Some("flag".into()), SqlBind::Bool(true)),
        Ok("$2".into())
    );
    assert_eq!(
        pg.push(Some("n".into()), SqlBind::Int(-42)),
        Ok("$3".into())
    );
    assert_eq!(pg.push(None, SqlBind::Float(-0.0)), Ok("$4".into()));
    assert_eq!(
        pg.push(Some("s".into()), SqlBind::Text("hello".into())),
        Ok("$5".into())
    );
    assert!(!pg.is_empty());
    assert_eq!(pg.len(), 5);
    assert_eq!(
        pg.push(None, SqlBind::Int(1)),
        Err(PushdownReason::ParamLimitExceeded)
    );
    assert_eq!(pg.len(), 5);

    let expected = vec![
        SqlParam {
            source_param: None,
            value: SqlBind::Null,
        },
        SqlParam {
            source_param: Some("flag".into()),
            value: SqlBind::Bool(true),
        },
        SqlParam {
            source_param: Some("n".into()),
            value: SqlBind::Int(-42),
        },
        SqlParam {
            source_param: None,
            value: SqlBind::Float(-0.0),
        },
        SqlParam {
            source_param: Some("s".into()),
            value: SqlBind::Text("hello".into()),
        },
    ];
    assert_eq!(pg.params(), expected.as_slice());
    assert_eq!(pg.into_params(), expected);

    // SQLite emits sequential "?" placeholders, never "?1".
    let mut sq = ParamAllocator::new(Dialect::Sqlite, 3);
    assert_eq!(sq.push(None, SqlBind::Int(1)), Ok("?".into()));
    assert_eq!(
        sq.push(Some("b".into()), SqlBind::Bool(false)),
        Ok("?".into())
    );
    assert_eq!(sq.push(None, SqlBind::Text("ok".into())), Ok("?".into()));
    assert_eq!(
        sq.push(None, SqlBind::Int(2)),
        Err(PushdownReason::ParamLimitExceeded)
    );
    assert_eq!(sq.len(), 3);

    // Zero cap rejects immediately without appending.
    let mut zero = ParamAllocator::new(Dialect::Postgres, 0);
    assert_eq!(
        zero.push(None, SqlBind::Null),
        Err(PushdownReason::ParamLimitExceeded)
    );
    assert!(zero.is_empty());

    // Non-finite floats and NUL text never append or consume placeholder indices.
    for dialect in [Dialect::Postgres, Dialect::Sqlite] {
        let mut alloc = ParamAllocator::new(dialect, 5);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                alloc.push(Some("f".into()), SqlBind::Float(bad)),
                Err(PushdownReason::NonFiniteFloat)
            );
            assert!(alloc.is_empty());
        }
        for bad in ["\0", "a\0b", "end\0"] {
            assert_eq!(
                alloc.push(Some("t".into()), SqlBind::Text(bad.into())),
                Err(PushdownReason::UnbindableValue)
            );
            assert!(alloc.is_empty());
        }
        let expected_ph = match dialect {
            Dialect::Postgres => "$1",
            Dialect::Sqlite => "?",
        };
        assert_eq!(alloc.push(None, SqlBind::Int(9)), Ok(expected_ph.into()));
        assert_eq!(alloc.len(), 1);
    }
}

#[test]
fn sql_options_defaults_and_valid_boundaries() {
    let pg = SqlOptions::new(Dialect::Postgres, BTreeMap::new());
    assert_eq!(pg.max_params, 65_535);
    assert_eq!(pg.max_in_items, 100_000);
    assert_eq!(pg.max_ident_bytes, 63);
    assert!(pg.materialize_ctes);
    assert!(pg.validate().is_ok());

    let sq = SqlOptions::new(Dialect::Sqlite, BTreeMap::new());
    assert_eq!(sq.max_params, 32_766);
    assert_eq!(sq.max_in_items, 100_000);
    assert_eq!(sq.max_ident_bytes, 0);
    assert!(!sq.materialize_ctes);
    assert!(sq.validate().is_ok());

    // Exposed tenant_column may appear in stable_order.
    let mut exposed = base_schema(true);
    exposed.stable_order = vec!["tenant_id".into(), "id".into()];
    assert!(
        options_with_schema(Dialect::Postgres, "asset", exposed)
            .validate()
            .is_ok()
    );

    // Hidden tenant_column absent from stable_order is valid.
    assert!(
        options_with_schema(Dialect::Postgres, "asset", base_schema(false))
            .validate()
            .is_ok()
    );

    // Postgres boundary caps.
    let mut pg_min = options_with_schema(
        Dialect::Postgres,
        "a",
        SqlTableSchema {
            tenant_column: "t".into(),
            expose_tenant_column: false,
            columns: vec![text_col("t"), typed_col("i", SqlType::Int)],
            stable_order: vec!["i".into()],
        },
    );
    pg_min.max_params = 1;
    pg_min.max_in_items = 1;
    pg_min.max_ident_bytes = 1;
    assert!(pg_min.validate().is_ok());

    let long_name = "c".repeat(80);
    let sq_long = options_with_schema(
        Dialect::Sqlite,
        &long_name,
        SqlTableSchema {
            tenant_column: long_name.clone(),
            expose_tenant_column: false,
            columns: vec![text_col(&long_name), typed_col("i", SqlType::Int)],
            stable_order: vec!["i".into()],
        },
    );
    assert!(sq_long.validate().is_ok());
}

#[test]
fn sql_options_validate_rejects_invalid_caps() {
    let mut bad = SqlOptions::new(Dialect::Postgres, BTreeMap::new());
    bad.max_params = 0;
    assert_eq!(bad.validate().expect_err("cap 0").kind, ErrorKind::BadValue);

    bad = SqlOptions::new(Dialect::Postgres, BTreeMap::new());
    bad.max_params = 65_536;
    assert_eq!(
        bad.validate().expect_err("pg cap over").kind,
        ErrorKind::BadValue
    );

    bad = SqlOptions::new(Dialect::Sqlite, BTreeMap::new());
    bad.max_params = 0;
    assert_eq!(
        bad.validate().expect_err("sq cap 0").kind,
        ErrorKind::BadValue
    );

    bad = SqlOptions::new(Dialect::Sqlite, BTreeMap::new());
    bad.max_params = 32_767;
    assert_eq!(
        bad.validate().expect_err("sq cap over").kind,
        ErrorKind::BadValue
    );

    for dialect in [Dialect::Postgres, Dialect::Sqlite] {
        let mut o = SqlOptions::new(dialect, BTreeMap::new());
        o.max_in_items = 0;
        assert_eq!(o.validate().expect_err("in 0").kind, ErrorKind::BadValue);
    }

    bad = SqlOptions::new(Dialect::Postgres, BTreeMap::new());
    bad.max_ident_bytes = 0;
    assert_eq!(
        bad.validate().expect_err("pg ident 0").kind,
        ErrorKind::BadValue
    );

    bad = SqlOptions::new(Dialect::Postgres, BTreeMap::new());
    bad.max_ident_bytes = 64;
    assert_eq!(
        bad.validate().expect_err("pg ident 64").kind,
        ErrorKind::BadValue
    );
}

#[test]
fn sql_options_validate_rejects_bad_names_duplicates_and_tenant_defects() {
    // Bad table, tenant, column, and stable_order names (without echoing canary).
    for bad_name in ["", "tbl\0canary", "éééééééééééééééééééééééééééééééé"]
    {
        let err = options_with_schema(Dialect::Postgres, bad_name, base_schema(false))
            .validate()
            .expect_err("bad table name");
        assert_eq!(err.kind, ErrorKind::BadValue);
        assert!(!err.message.contains("canary"));

        let mut s = base_schema(false);
        s.tenant_column = bad_name.into();
        let err = options_with_schema(Dialect::Postgres, "asset", s)
            .validate()
            .expect_err("bad tenant column");
        assert_eq!(err.kind, ErrorKind::BadValue);
        assert!(!err.message.contains("canary"));

        let mut s = base_schema(false);
        s.columns.push(text_col(bad_name));
        let err = options_with_schema(Dialect::Postgres, "asset", s)
            .validate()
            .expect_err("bad col name");
        assert_eq!(err.kind, ErrorKind::BadValue);
        assert!(!err.message.contains("canary"));

        let mut s = base_schema(false);
        s.stable_order.push(bad_name.into());
        let err = options_with_schema(Dialect::Postgres, "asset", s)
            .validate()
            .expect_err("bad stable_order name");
        assert_eq!(err.kind, ErrorKind::BadValue);
        assert!(!err.message.contains("canary"));
    }

    // Duplicate columns (exact and ASCII case-insensitive).
    for dup in ["id", "ID"] {
        let mut s = base_schema(false);
        s.columns.push(typed_col(dup, SqlType::Int));
        assert_eq!(
            options_with_schema(Dialect::Postgres, "asset", s)
                .validate()
                .expect_err("dup col")
                .kind,
            ErrorKind::BadValue
        );
    }

    // Duplicate stable_order (exact and ASCII case-insensitive).
    for dup in ["id", "ID"] {
        let mut s = base_schema(false);
        s.stable_order.push(dup.into());
        assert_eq!(
            options_with_schema(Dialect::Postgres, "asset", s)
                .validate()
                .expect_err("dup order")
                .kind,
            ErrorKind::BadValue
        );
    }
}

#[test]
fn sql_options_validate_rejects_tenant_defects() {
    // Missing tenant_column (absent and wrong ASCII case).
    let absent = SqlTableSchema {
        tenant_column: "tenant_id".into(),
        expose_tenant_column: false,
        columns: vec![typed_col("id", SqlType::Int)],
        stable_order: vec!["id".into()],
    };
    assert_eq!(
        options_with_schema(Dialect::Postgres, "asset", absent)
            .validate()
            .expect_err("missing tenant")
            .kind,
        ErrorKind::BadValue
    );

    let wrong_case = SqlTableSchema {
        tenant_column: "tenant_id".into(),
        expose_tenant_column: false,
        columns: vec![text_col("TENANT_ID"), typed_col("id", SqlType::Int)],
        stable_order: vec!["id".into()],
    };
    assert_eq!(
        options_with_schema(Dialect::Postgres, "asset", wrong_case)
            .validate()
            .expect_err("wrong case tenant")
            .kind,
        ErrorKind::BadValue
    );

    // Non-text tenant_column across every other SqlType.
    for ty in [
        SqlType::Int,
        SqlType::Float,
        SqlType::Bool,
        SqlType::Timestamp,
        SqlType::Other,
    ] {
        let s = SqlTableSchema {
            tenant_column: "tenant_id".into(),
            expose_tenant_column: false,
            columns: vec![typed_col("tenant_id", ty), typed_col("id", SqlType::Int)],
            stable_order: vec!["id".into()],
        };
        assert_eq!(
            options_with_schema(Dialect::Postgres, "asset", s)
                .validate()
                .expect_err("non-text tenant")
                .kind,
            ErrorKind::BadValue
        );
    }

    // Hidden tenant_column inside stable_order (exact and ASCII case-insensitive).
    for hidden_ref in ["tenant_id", "TENANT_ID"] {
        let mut s = base_schema(false);
        s.stable_order.push(hidden_ref.into());
        assert_eq!(
            options_with_schema(Dialect::Postgres, "asset", s)
                .validate()
                .expect_err("hidden tenant in stable_order")
                .kind,
            ErrorKind::BadValue
        );
    }
}

#[test]
fn sql_bind_and_sql_param_debug_redact_values() {
    let null_dbg = format!("{:?}", SqlBind::Null);
    assert!(null_dbg.contains("Null"));

    let bool_dbg = format!("{:?}", SqlBind::Bool(true));
    assert!(bool_dbg.contains("Bool"));
    assert!(bool_dbg.contains("<redacted>"));
    assert!(!bool_dbg.contains("true"));

    let bool_f_dbg = format!("{:?}", SqlBind::Bool(false));
    assert!(bool_f_dbg.contains("<redacted>"));
    assert!(!bool_f_dbg.contains("false"));

    let int_dbg = format!("{:?}", SqlBind::Int(987_654_321));
    assert!(int_dbg.contains("Int"));
    assert!(int_dbg.contains("<redacted>"));
    assert!(!int_dbg.contains("987654321"));

    let float_dbg = format!("{:?}", SqlBind::Float(12.345_678_9));
    assert!(float_dbg.contains("Float"));
    assert!(float_dbg.contains("<redacted>"));
    assert!(!float_dbg.contains("12.34567"));

    let text_dbg = format!("{:?}", SqlBind::Text("super-secret-value-42".into()));
    assert!(text_dbg.contains("Text"));
    assert!(text_dbg.contains("<redacted>"));
    assert!(!text_dbg.contains("super-secret-value-42"));

    let named = SqlParam {
        source_param: Some("api_token".into()),
        value: SqlBind::Text("tok-canary-77".into()),
    };
    let named_dbg = format!("{named:?}");
    assert!(named_dbg.contains("api_token"));
    assert!(named_dbg.contains("<redacted>"));
    assert!(!named_dbg.contains("tok-canary-77"));

    let unnamed = SqlParam {
        source_param: None,
        value: SqlBind::Int(42_424_242),
    };
    let unnamed_dbg = format!("{unnamed:?}");
    assert!(unnamed_dbg.contains("None"));
    assert!(unnamed_dbg.contains("<redacted>"));
    assert!(!unnamed_dbg.contains("42424242"));
}
