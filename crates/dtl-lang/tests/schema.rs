//! Schema-mode static check tests for `dtl-lang`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use dtl_lang::{
    CheckErrorKind, CheckOptions, CheckStage, ColumnSpec, DataDep, DtlType, HostFunctionSpec,
    ParseErrorKind, ParseLimits, Stability, UseSite, check_with_schema, parse_expr_with_bools,
    parse_file,
};

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    Str(String),
    Array(Vec<Self>),
    Object(BTreeMap<String, Self>),
}

impl Json {
    fn as_object(&self) -> Option<&BTreeMap<String, Self>> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    fn as_u32(&self) -> Option<u32> {
        match self {
            Self::Number(raw) => raw.parse::<u32>().ok(),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn parse(mut self) -> Result<Json, String> {
        self.skip_ws();
        let value = self.parse_value()?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(format!("trailing JSON content at byte {}", self.pos));
        }
        Ok(value)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), String> {
        if self.peek() == Some(expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!(
                "expected {:?} at byte {}",
                expected as char, self.pos
            ))
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        let end = self.pos + lit.len();
        if self.bytes.get(self.pos..end) == Some(lit) {
            self.pos = end;
            Ok(())
        } else {
            Err(format!("invalid literal at byte {}", self.pos))
        }
    }

    fn parse_value(&mut self) -> Result<Json, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'n') => self.expect_literal(b"null").map(|()| Json::Null),
            Some(b't') => self.expect_literal(b"true").map(|()| Json::Bool(true)),
            Some(b'f') => self.expect_literal(b"false").map(|()| Json::Bool(false)),
            Some(b'"') => self.parse_string().map(Json::Str),
            Some(b'[') => self.parse_array().map(Json::Array),
            Some(b'{') => self.parse_object().map(Json::Object),
            Some(b'-' | b'0'..=b'9') => self.parse_number().map(Json::Number),
            Some(b) => Err(format!("unexpected byte 0x{b:02x} at byte {}", self.pos)),
            None => Err(format!("unexpected end of JSON at byte {}", self.pos)),
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        let mut chunk_start = self.pos;
        while let Some(b) = self.peek() {
            match b {
                b'"' => {
                    let chunk = self
                        .src
                        .get(chunk_start..self.pos)
                        .ok_or_else(|| format!("non-UTF-8 boundary at byte {}", self.pos))?;
                    out.push_str(chunk);
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    let chunk = self
                        .src
                        .get(chunk_start..self.pos)
                        .ok_or_else(|| format!("non-UTF-8 boundary at byte {}", self.pos))?;
                    out.push_str(chunk);
                    self.pos += 1;
                    let esc = self
                        .peek()
                        .ok_or_else(|| format!("unterminated escape at byte {}", self.pos))?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        other => return Err(format!("invalid escape \\{}", other as char)),
                    }
                    chunk_start = self.pos;
                }
                _ => self.pos += 1,
            }
        }
        Err("unterminated JSON string".to_owned())
    }

    fn parse_number(&mut self) -> Result<String, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        self.src
            .get(start..self.pos)
            .map(str::to_owned)
            .ok_or_else(|| format!("invalid number slice at byte {start}"))
    }

    fn parse_array(&mut self) -> Result<Vec<Json>, String> {
        self.expect_byte(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(items);
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(items);
                }
                _ => return Err(format!("expected ',' or ']' at byte {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self) -> Result<BTreeMap<String, Json>, String> {
        self.expect_byte(b'{')?;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(map);
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_byte(b':')?;
            let value = self.parse_value()?;
            map.insert(key, value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(map);
                }
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.pos)),
            }
        }
    }
}

fn schema_json_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../lotaki/docs/spec/cases/dtl/schema.json")
}

fn parse_schema_type(raw: &str) -> DtlType {
    if let Some(inner) = raw.strip_suffix('?') {
        return DtlType::Nullable(Box::new(parse_schema_type(inner)));
    }
    if let Some(inner) = raw.strip_suffix("[]") {
        return DtlType::Array(Box::new(parse_schema_type(inner)));
    }
    match raw {
        "any" => DtlType::Any,
        "null" => DtlType::Null,
        "bool" => DtlType::Bool,
        "int" => DtlType::Int,
        "float" => DtlType::Float,
        "decimal" => DtlType::Decimal,
        "text" | "string" => DtlType::String,
        "date" => DtlType::Date,
        "timestamp" => DtlType::Timestamp,
        "uuid" => DtlType::Uuid,
        "bytes" => DtlType::Bytes,
        "object" => DtlType::Object,
        "json" => DtlType::Json,
        other => panic!("unknown schema type {other:?}"),
    }
}

fn parse_use_site(raw: &str) -> UseSite {
    match raw {
        "filter" => UseSite::Filter,
        "computed_column" => UseSite::ComputedColumn,
        "stored_column" => UseSite::StoredColumn,
        "check" => UseSite::Check,
        "bound" => UseSite::Bound,
        "index" => UseSite::Index,
        "access_rule" => UseSite::AccessRule,
        "saved_function" => UseSite::SavedFunction {
            outside_service: false,
        },
        "background_job" => UseSite::BackgroundJob,
        other => panic!("unknown use site {other:?}"),
    }
}

fn default_columns() -> Vec<ColumnSpec> {
    vec![
        col("price", DtlType::Nullable(Box::new(DtlType::Float))),
        col("cost", DtlType::Float),
        col("qty", DtlType::Int),
        col("amount", DtlType::Decimal),
        col(
            "maybe_amount",
            DtlType::Nullable(Box::new(DtlType::Decimal)),
        ),
        col("name", DtlType::String),
        col("note", DtlType::Nullable(Box::new(DtlType::String))),
        col("active", DtlType::Bool),
        col("maybe", DtlType::Nullable(Box::new(DtlType::Bool))),
        col("tags", DtlType::Array(Box::new(DtlType::String))),
        col(
            "maybe_tags",
            DtlType::Nullable(Box::new(DtlType::Array(Box::new(DtlType::String)))),
        ),
        col("due", DtlType::Nullable(Box::new(DtlType::Timestamp))),
        col("made", DtlType::Timestamp),
        col("day", DtlType::Date),
        col("data", DtlType::Json),
        col("big", DtlType::Int),
        col("id", DtlType::Uuid),
        col("blob", DtlType::Bytes),
        col("obj", DtlType::Object),
        col(
            "rec",
            DtlType::Record(vec![
                ("name".to_owned(), false, DtlType::String),
                (
                    "age".to_owned(),
                    true,
                    DtlType::Nullable(Box::new(DtlType::Int)),
                ),
            ]),
        ),
    ]
}

fn col(name: &str, ty: DtlType) -> ColumnSpec {
    ColumnSpec {
        name: name.to_owned(),
        ty,
    }
}

fn default_opts() -> CheckOptions {
    let mut helper_files = BTreeMap::new();
    let order_count = parse_file(
        "fn order_count() -> int => count(query(\"orders\"))",
        &ParseLimits::CRATE,
    )
    .expect("parse order_count");
    helper_files.insert("order_count".to_owned(), order_count);

    CheckOptions {
        max_depth: 0,
        empty_totals_null: true,
        host_functions: vec![HostFunctionSpec {
            name: "convert_currency".to_owned(),
            min_args: 1,
            max_args: Some(1),
            takes: vec![DtlType::Float],
            returns: DtlType::Float,
            stability: Stability::Stable,
            outside_service: true,
        }],
        helper_files,
    }
}

fn check_ok(
    src: &str,
    cols: &[ColumnSpec],
    site: UseSite,
    opts: &CheckOptions,
) -> dtl_lang::CheckedInfo {
    let bools: Vec<&str> = cols
        .iter()
        .filter(|c| c.ty == DtlType::Bool)
        .map(|c| c.name.as_str())
        .collect();
    let parsed = parse_expr_with_bools(src, &ParseLimits::CRATE, &bools)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    let info = check_with_schema(&parsed, cols, site, opts)
        .unwrap_or_else(|e| panic!("expected Ok for {src:?} at {site:?}, got {e}"));
    assert_eq!(info.expr_types.len(), parsed.ast.exprs().len());
    info
}

fn check_err(
    src: &str,
    cols: &[ColumnSpec],
    site: UseSite,
    opts: &CheckOptions,
) -> dtl_lang::CheckError {
    let bools: Vec<&str> = cols
        .iter()
        .filter(|c| c.ty == DtlType::Bool)
        .map(|c| c.name.as_str())
        .collect();
    let parsed = parse_expr_with_bools(src, &ParseLimits::CRATE, &bools)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    let err = match check_with_schema(&parsed, cols, site, opts) {
        Err(err) => err,
        Ok(info) => panic!("expected Err for {src:?} at {site:?}, got Ok({info:?})"),
    };
    assert_eq!(err.stage, CheckStage::Save, "{src} at {site:?}");
    err
}

fn build_schema_fixture(
    root: &BTreeMap<String, Json>,
) -> (Vec<ColumnSpec>, Vec<String>, CheckOptions) {
    let col_map = root
        .get("columns")
        .and_then(Json::as_object)
        .expect("columns");
    let mut columns = Vec::new();
    let mut bool_names = Vec::new();
    for (name, ty_val) in col_map {
        let raw_ty = ty_val.as_str().expect("column type");
        if raw_ty == "bool" {
            bool_names.push(name.clone());
        }
        columns.push(col(name, parse_schema_type(raw_ty)));
    }

    let mut opts = CheckOptions {
        empty_totals_null: true,
        ..CheckOptions::default()
    };
    let fn_map = root
        .get("functions")
        .and_then(Json::as_object)
        .expect("functions");
    for (name, def_val) in fn_map {
        let def = def_val.as_object().expect("function def");
        if let Some(src) = def.get("source").and_then(Json::as_str) {
            let parsed = parse_file(src, &ParseLimits::CRATE).expect("parse schema helper");
            opts.helper_files.insert(name.clone(), parsed);
        } else {
            let takes: Vec<DtlType> = def
                .get("takes")
                .and_then(Json::as_array)
                .expect("takes")
                .iter()
                .map(|t| parse_schema_type(t.as_str().expect("take type")))
                .collect();
            let returns =
                parse_schema_type(def.get("returns").and_then(Json::as_str).expect("ret"));
            let outside = def
                .get("outside_service")
                .and_then(Json::as_bool)
                .unwrap_or(false);
            opts.host_functions.push(HostFunctionSpec {
                name: name.clone(),
                min_args: takes.len(),
                max_args: Some(takes.len()),
                takes,
                returns,
                stability: Stability::Stable,
                outside_service: outside,
            });
        }
    }
    (columns, bool_names, opts)
}

#[test]
fn all_59_schema_json_cases_match() {
    let text = fs::read_to_string(schema_json_path()).expect("read schema.json");
    let root = JsonParser::new(&text)
        .parse()
        .expect("parse schema.json")
        .as_object()
        .cloned()
        .expect("root object");
    let (columns, bool_names, opts) = build_schema_fixture(&root);
    let bool_refs: Vec<&str> = bool_names.iter().map(String::as_str).collect();
    let cases = root.get("cases").and_then(Json::as_array).expect("cases");

    let mut syntax_count = 0usize;
    let mut save_err_count = 0usize;
    let mut typed_count = 0usize;

    for entry in cases {
        let case = entry.as_object().expect("case object");
        let name = case.get("name").and_then(Json::as_str).expect("name");
        let site = parse_use_site(case.get("where").and_then(Json::as_str).expect("where"));
        let source = case.get("source").and_then(Json::as_str).expect("source");
        let lotaki = case
            .get("lotaki")
            .and_then(Json::as_object)
            .expect("lotaki");

        if let Some(err_obj) = lotaki.get("error").and_then(Json::as_object) {
            let stage = err_obj.get("stage").and_then(Json::as_str).expect("stage");
            let kind = err_obj.get("kind").and_then(Json::as_str).expect("kind");
            assert_eq!(stage, "save", "{name}");
            if kind == "syntax" {
                syntax_count += 1;
                let line = err_obj.get("line").and_then(Json::as_u32).expect("line");
                let column = err_obj
                    .get("column")
                    .and_then(Json::as_u32)
                    .expect("column");
                let corr = err_obj.get("correction").and_then(Json::as_str);
                let perr = parse_expr_with_bools(source, &ParseLimits::CRATE, &bool_refs)
                    .expect_err("syntax case must fail parse");
                assert_eq!(perr.kind, ParseErrorKind::Syntax, "{name}");
                assert_eq!((perr.pos.line, perr.pos.column), (line, column), "{name}");
                assert_eq!(perr.correction.as_deref(), corr, "{name}");
            } else {
                save_err_count += 1;
                let parsed = parse_expr_with_bools(source, &ParseLimits::CRATE, &bool_refs)
                    .unwrap_or_else(|e| panic!("{name}: parse failed: {e}"));
                let cerr = match check_with_schema(&parsed, &columns, site, &opts) {
                    Err(err) => err,
                    Ok(info) => panic!("{name}: expected save error {kind}, got Ok({info:?})"),
                };
                assert_eq!(cerr.stage, CheckStage::Save, "{name}");
                assert_eq!(cerr.kind.name(), kind, "{name}: {cerr}");
            }
        } else {
            typed_count += 1;
            let want_ty =
                parse_schema_type(lotaki.get("type").and_then(Json::as_str).expect("type"));
            let parsed = parse_expr_with_bools(source, &ParseLimits::CRATE, &bool_refs)
                .unwrap_or_else(|e| panic!("{name}: parse failed: {e}"));
            let info = check_with_schema(&parsed, &columns, site, &opts)
                .unwrap_or_else(|e| panic!("{name}: expected {want_ty:?}, got {e}"));
            assert_eq!(info.ty, want_ty, "{name}");
            assert_eq!(info.expr_types.len(), parsed.ast.exprs().len(), "{name}");
            if name == "zone data in an index" {
                assert!(info.data_deps.contains(&DataDep::TimeZoneData));
                assert_eq!(info.stability, Stability::Stable);
            } else if name == "stable in an index" {
                assert!(info.data_deps.contains(&DataDep::UnicodeTables));
                assert_eq!(info.stability, Stability::Stable);
            }
        }
    }

    assert_eq!(cases.len(), 59);
    assert_eq!(syntax_count, 2);
    assert_eq!(save_err_count, 33);
    assert_eq!(typed_count, 24);
}

#[test]
fn nullable_price_case_and_narrowing() {
    // covers: `price > 10` when a price may be empty
    let cols = default_columns();
    let opts = default_opts();

    let err = check_err("price > 10", &cols, UseSite::Filter, &opts);
    assert_eq!(err.stage, CheckStage::Save);
    assert_eq!(err.kind, CheckErrorKind::MayBeEmpty);

    let ok = check_ok("(price ?? 0) > 10", &cols, UseSite::Filter, &opts);
    assert_eq!(ok.ty, DtlType::Bool);

    for bad in [
        "price < 10",
        "price <= 10",
        "price >= 10",
        "price + 1",
        "price - 1",
        "price * 2",
        "price / 2",
        "price % 2",
        "-price",
        "\"a\" in maybe_tags",
        "if maybe then 1 else 2",
        "maybe and active",
        "active and maybe",
        "maybe or active",
        "not maybe",
        "if price == null then price + 1.0 else 0.0",
        "if price != null then 0.0 else price + 1.0",
    ] {
        let e = check_err(bad, &cols, UseSite::ComputedColumn, &opts);
        assert_eq!(e.kind, CheckErrorKind::MayBeEmpty, "{bad}");
    }

    for cond_site in [UseSite::Filter, UseSite::Check, UseSite::AccessRule] {
        let e = check_err("maybe", &cols, cond_site, &opts);
        assert_eq!(e.kind, CheckErrorKind::MayBeEmpty, "{cond_site:?}");
    }

    let cleared: &[(&str, DtlType)] = &[
        ("price ?? 0", DtlType::Float),
        ("coalesce(price, cost)", DtlType::Float),
        (
            "coalesce(price, null)",
            DtlType::Nullable(Box::new(DtlType::Float)),
        ),
        ("default(note, \"none\")", DtlType::String),
        ("is_null(price)", DtlType::Bool),
        ("is_blank(note)", DtlType::Bool),
        ("note == \"x\"", DtlType::Bool),
        ("note != \"x\"", DtlType::Bool),
        ("note == null", DtlType::Bool),
        ("note != null", DtlType::Bool),
        ("if price == null then 0.0 else price + 1.0", DtlType::Float),
        ("if price != null then price + 1.0 else 0.0", DtlType::Float),
        (
            "if note == null then \"\" else upper(note)",
            DtlType::String,
        ),
        (
            "if note != null then note else \"fallback\"",
            DtlType::String,
        ),
        ("price != null and price > 10", DtlType::Bool),
        ("price == null or price > 10", DtlType::Bool),
        (
            "if is_null(price) then 0.0 else price * 2.0",
            DtlType::Float,
        ),
        (
            "if not is_null(price) then price * 2.0 else 0.0",
            DtlType::Float,
        ),
    ];
    for (src, want) in cleared {
        let info = check_ok(src, &cols, UseSite::ComputedColumn, &opts);
        assert_eq!(&info.ty, want, "{src}");
    }
}

fn check_site_rules(site: UseSite, cols: &[ColumnSpec], opts: &CheckOptions) {
    let is_cond = matches!(site, UseSite::Filter | UseSite::Check | UseSite::AccessRule);
    let q_src = if is_cond {
        "len(query(\"orders\")) > 0"
    } else {
        "query(\"orders\")"
    };
    let q_allowed = matches!(
        site,
        UseSite::Filter
            | UseSite::ComputedColumn
            | UseSite::SavedFunction { .. }
            | UseSite::BackgroundJob
    );
    if q_allowed {
        assert!(check_ok(q_src, cols, site, opts).uses_query, "{site:?}");
    } else {
        let err = check_err(q_src, cols, site, opts);
        assert_eq!(err.kind, CheckErrorKind::NotAllowedHere, "{site:?}");
    }

    let o_src = if is_cond {
        "convert_currency(cost) > 1.0"
    } else {
        "convert_currency(cost)"
    };
    let o_allowed = matches!(
        site,
        UseSite::BackgroundJob
            | UseSite::SavedFunction {
                outside_service: true
            }
    );
    if o_allowed {
        assert!(
            check_ok(o_src, cols, site, opts).uses_outside_service,
            "{site:?}"
        );
    } else {
        let err = check_err(o_src, cols, site, opts);
        assert_eq!(err.kind, CheckErrorKind::NotAllowedHere, "{site:?}");
    }

    let c_src = if is_cond { "made < now()" } else { "now()" };
    let r_src = if is_cond {
        "random() < 0.5"
    } else {
        "random()"
    };
    let unstable_allowed = !matches!(
        site,
        UseSite::Index | UseSite::Check | UseSite::StoredColumn | UseSite::Bound
    );
    if unstable_allowed {
        assert_eq!(
            check_ok(c_src, cols, site, opts).stability,
            Stability::Clock
        );
        assert_eq!(
            check_ok(r_src, cols, site, opts).stability,
            Stability::Random
        );
    } else {
        assert_eq!(
            check_err(c_src, cols, site, opts).kind,
            CheckErrorKind::NotStable,
            "clock at {site:?}"
        );
        assert_eq!(
            check_err(r_src, cols, site, opts).kind,
            CheckErrorKind::NotStable,
            "random at {site:?}"
        );
    }
}

#[test]
fn use_site_matrix_for_query_outside_clock_and_random() {
    let cols = default_columns();
    let opts = default_opts();

    let all_sites = [
        UseSite::Filter,
        UseSite::ComputedColumn,
        UseSite::StoredColumn,
        UseSite::Check,
        UseSite::Bound,
        UseSite::Index,
        UseSite::AccessRule,
        UseSite::SavedFunction {
            outside_service: false,
        },
        UseSite::SavedFunction {
            outside_service: true,
        },
        UseSite::BackgroundJob,
    ];
    for site in all_sites {
        check_site_rules(site, &cols, &opts);
    }

    let both = check_ok(
        "if random() > 0.5 then now() else made",
        &cols,
        UseSite::ComputedColumn,
        &opts,
    );
    assert_eq!(both.stability, Stability::Random);
    assert_eq!(
        check_ok("today()", &cols, UseSite::ComputedColumn, &opts).stability,
        Stability::Clock
    );
    assert_eq!(
        check_ok("time::now()", &cols, UseSite::ComputedColumn, &opts).stability,
        Stability::Clock
    );
    assert_eq!(
        check_ok("random_int(1, 10)", &cols, UseSite::ComputedColumn, &opts).stability,
        Stability::Random
    );
    assert_eq!(
        check_ok("id::uuid()", &cols, UseSite::ComputedColumn, &opts).stability,
        Stability::Random
    );
}

#[test]
fn transitive_helpers_and_cycle_guards() {
    let cols = default_columns();
    let mut opts = default_opts();

    let add_helper = |map: &mut BTreeMap<String, dtl_lang::File>, name: &str, src: &str| {
        map.insert(
            name.to_owned(),
            parse_file(src, &ParseLimits::CRATE).unwrap_or_else(|e| panic!("{name}: {e}")),
        );
    };

    add_helper(
        &mut opts.helper_files,
        "local_chain",
        "fn inner() -> int => count(query(\"orders\"))\nfn outer() -> int => inner()",
    );
    add_helper(
        &mut opts.helper_files,
        "hop_c",
        "fn hop_c() -> float => convert_currency(1.0)",
    );
    add_helper(
        &mut opts.helper_files,
        "hop_b",
        "fn hop_b() -> float => hop_c()",
    );
    add_helper(
        &mut opts.helper_files,
        "hop_a",
        "fn hop_a() -> float => hop_b()",
    );
    add_helper(
        &mut opts.helper_files,
        "dep_helper",
        "fn dep_helper(s: string) -> int => hour(dt_in_zone(now(), s))",
    );
    add_helper(
        &mut opts.helper_files,
        "self_loop",
        "fn self_loop() -> int => self_loop()",
    );
    add_helper(
        &mut opts.helper_files,
        "cycle_a",
        "fn cycle_a() -> any => cycle_b()",
    );
    add_helper(
        &mut opts.helper_files,
        "cycle_b",
        "fn cycle_b() -> any:\n  let t = now()\n  cycle_a()",
    );
    add_helper(
        &mut opts.helper_files,
        "cycle_q_a",
        "fn cycle_q_a() -> any => cycle_q_b()",
    );
    add_helper(
        &mut opts.helper_files,
        "cycle_q_b",
        "fn cycle_q_b() -> any:\n  let rows = query(\"orders\")\n  cycle_q_a()",
    );

    let err_local = check_err("local_chain() < 5", &cols, UseSite::Check, &opts);
    assert_eq!(err_local.kind, CheckErrorKind::NotAllowedHere);

    let ok_local = check_ok("local_chain() < 5", &cols, UseSite::Filter, &opts);
    assert!(ok_local.uses_query);

    let err_out = check_err("hop_a() > 1.0", &cols, UseSite::Filter, &opts);
    assert_eq!(err_out.kind, CheckErrorKind::NotAllowedHere);

    let ok_out = check_ok("hop_a() > 1.0", &cols, UseSite::BackgroundJob, &opts);
    assert!(ok_out.uses_outside_service);

    let dep_info = check_ok("dep_helper(\"UTC\")", &cols, UseSite::ComputedColumn, &opts);
    assert_eq!(dep_info.stability, Stability::Clock);
    assert!(dep_info.data_deps.contains(&DataDep::TimeZoneData));

    let err_cycle = check_err("cycle_a()", &cols, UseSite::Index, &opts);
    assert_eq!(err_cycle.kind, CheckErrorKind::NotStable);

    let err_q_cycle = check_err("cycle_q_a()", &cols, UseSite::StoredColumn, &opts);
    assert_eq!(err_q_cycle.kind, CheckErrorKind::NotAllowedHere);

    let ok_self = check_ok("self_loop()", &cols, UseSite::ComputedColumn, &opts);
    assert_eq!(ok_self.stability, Stability::Stable);
}

#[test]
fn data_deps_timezone_and_unicode_recorded_accurately() {
    let cols = default_columns();
    let opts = default_opts();

    let tz_calls = [
        "dt_in_zone(made, \"UTC\")",
        "business_days_between(made, made)",
        "day(made)",
        "day_of_week(made)",
        "day_of_year(made)",
        "diff(made, made, \"days\")",
        "dt_add(made, 1, \"days\")",
        "dt_format(made, \"YYYY\")",
        "dt_subtract(made, 1, \"days\")",
        "duration_between(made, made, \"days\")",
        "end_of(made, \"day\")",
        "hour(made)",
        "is_business_day(made)",
        "iso_week(made)",
        "minute(made)",
        "month(made)",
        "second(made)",
        "start_of(made, \"day\")",
        "time_bucket(made, \"day\")",
        "year(made)",
        "system::datetime::add(made, 1, \"days\")",
    ];
    for src in tz_calls {
        let info = check_ok(src, &cols, UseSite::Index, &opts);
        assert!(
            info.data_deps.contains(&DataDep::TimeZoneData),
            "expected TimeZoneData for {src}, got {:?}",
            info.data_deps
        );
    }

    let unicode_calls = [
        "upper(name)",
        "lower(name)",
        "capitalize(name)",
        "title_case(name)",
        "camel_case(name)",
        "kebab_case(name)",
        "pascal_case(name)",
        "snake_case(name)",
        "slugify(name)",
        "trim(name)",
        "trim_start(name)",
        "trim_end(name)",
        "trim_chars(name, \"x\")",
        "is_blank(name)",
        "default(name, \"x\")",
        "word_count(name)",
        "normalize_space(name)",
        "match_regex(name, \"a\")",
        "regex::escape(name)",
        "regex::find(name, \"a\")",
        "regex::find_all(name, \"a\")",
        "regex::groups(name, \"a\")",
        "regex::replace(name, \"a\", \"b\")",
        "regex::split(name, \"a\")",
        "regex::test(name, \"a\")",
    ];
    for src in unicode_calls {
        let info = check_ok(src, &cols, UseSite::Index, &opts);
        assert!(
            info.data_deps.contains(&DataDep::UnicodeTables),
            "expected UnicodeTables for {src}, got {:?}",
            info.data_deps
        );
    }

    for src in [
        "abs(qty)",
        "len(name)",
        "concat(tags, tags)",
        "hash::sha256(name)",
        "to_unix(made)",
        "from_unix(qty)",
    ] {
        let info = check_ok(src, &cols, UseSite::Index, &opts);
        assert!(
            info.data_deps.is_empty(),
            "expected no data_deps for {src}, got {:?}",
            info.data_deps
        );
    }

    let both = check_ok(
        "upper(dt_format(made, \"YYYY\"))",
        &cols,
        UseSite::Index,
        &opts,
    );
    let want: BTreeSet<DataDep> = [DataDep::TimeZoneData, DataDep::UnicodeTables]
        .into_iter()
        .collect();
    assert_eq!(both.data_deps, want);
}

#[test]
fn d8_empty_totals_null_toggle() {
    let cols = default_columns();
    let opts_true = CheckOptions {
        empty_totals_null: true,
        ..default_opts()
    };
    let opts_false = CheckOptions {
        empty_totals_null: false,
        ..default_opts()
    };

    let nullable_on_empty = [
        "avg([])",
        "avg_by([], x => x)",
        "median([])",
        "percentile([], 50)",
        "quantile([], 0.5)",
        "stdev([])",
        "variance([])",
        "cv([])",
        "moving_avg([], 3)",
        "ewma([])",
        "covariance([], [])",
        "correlation([], [])",
        "z_score(1, [])",
    ];
    for src in nullable_on_empty {
        assert_eq!(
            check_ok(src, &cols, UseSite::ComputedColumn, &opts_true).ty,
            DtlType::Nullable(Box::new(DtlType::Float)),
            "empty_totals_null=true for {src}"
        );
        assert_eq!(
            check_ok(src, &cols, UseSite::ComputedColumn, &opts_false).ty,
            DtlType::Float,
            "empty_totals_null=false for {src}"
        );
    }

    for src in [
        "sum([])",
        "sum_by([], x => x)",
        "sum_where([], x => true)",
        "sum_squares([])",
    ] {
        assert_eq!(
            check_ok(src, &cols, UseSite::ComputedColumn, &opts_true).ty,
            DtlType::Float,
            "{src}"
        );
        assert_eq!(
            check_ok(src, &cols, UseSite::ComputedColumn, &opts_false).ty,
            DtlType::Float,
            "{src}"
        );
    }
    for src in ["count([])", "count_where([], x => true)"] {
        assert_eq!(
            check_ok(src, &cols, UseSite::ComputedColumn, &opts_true).ty,
            DtlType::Int,
            "{src}"
        );
        assert_eq!(
            check_ok(src, &cols, UseSite::ComputedColumn, &opts_false).ty,
            DtlType::Int,
            "{src}"
        );
    }
    for src in ["outlier_bounds([])", "linreg([], [])"] {
        assert_eq!(
            check_ok(src, &cols, UseSite::ComputedColumn, &opts_true).ty,
            DtlType::Object,
            "{src}"
        );
        assert_eq!(
            check_ok(src, &cols, UseSite::ComputedColumn, &opts_false).ty,
            DtlType::Object,
            "{src}"
        );
    }
}

#[test]
fn decimal_arithmetic_literal_and_float_rules() {
    let cols = default_columns();
    let opts = default_opts();

    for (src, want) in [
        ("amount + amount", DtlType::Decimal),
        ("amount - amount", DtlType::Decimal),
        ("amount * amount", DtlType::Decimal),
        ("amount / amount", DtlType::Decimal),
        ("amount + qty", DtlType::Decimal),
        ("qty + amount", DtlType::Decimal),
        ("amount - qty", DtlType::Decimal),
        ("amount * qty", DtlType::Decimal),
        ("amount / qty", DtlType::Decimal),
        ("amount + 1.5", DtlType::Decimal),
        ("amount * -1.5", DtlType::Decimal),
        ("amount == qty", DtlType::Bool),
        ("amount < qty", DtlType::Bool),
        ("amount == 1.5", DtlType::Bool),
        ("1.5 == amount", DtlType::Bool),
        ("amount == -1.5", DtlType::Bool),
        ("-1.5 < amount", DtlType::Bool),
        ("sum([amount])", DtlType::Decimal),
        ("min(amount, amount)", DtlType::Decimal),
        ("max(amount, amount)", DtlType::Decimal),
        ("(maybe_amount ?? 0) + 1", DtlType::Decimal),
    ] {
        assert_eq!(
            check_ok(src, &cols, UseSite::ComputedColumn, &opts).ty,
            want,
            "{src}"
        );
    }

    for bad in [
        "amount * cost",
        "cost + amount",
        "amount == cost",
        "amount < cost",
    ] {
        let err = check_err(bad, &cols, UseSite::ComputedColumn, &opts);
        assert_eq!(err.kind, CheckErrorKind::TypeMismatch, "{bad}");
    }
    let may = check_err("maybe_amount + 1", &cols, UseSite::ComputedColumn, &opts);
    assert_eq!(may.kind, CheckErrorKind::MayBeEmpty);
}

#[test]
fn date_uuid_and_bytes_rules() {
    let cols = default_columns();
    let opts = default_opts();

    for ok in [
        "day == \"2026-01-15\"",
        "day == \"2024-02-29\"",
        "day == \"2000-02-29\"",
        "day < \"2026-12-31\"",
        "\"2026-01-01\" <= day",
        "day == day",
        "day < day",
        "id == \"550e8400-e29b-41d4-a716-446655440000\"",
        "id == \"550E8400-E29B-41D4-A716-446655440000\"",
        "id != \"550e8400-e29b-41d4-a716-446655440000\"",
        "id < \"550e8400-e29b-41d4-a716-446655440000\"",
        "id == id",
        "id < id",
        "blob == blob",
        "blob != blob",
    ] {
        assert_eq!(
            check_ok(ok, &cols, UseSite::Filter, &opts).ty,
            DtlType::Bool,
            "{ok}"
        );
    }
    assert_eq!(
        check_ok("len(blob)", &cols, UseSite::ComputedColumn, &opts).ty,
        DtlType::Int
    );

    for bad in [
        "day == \"2026-02-29\"",
        "day == \"1900-02-29\"",
        "day == \"2026-13-01\"",
        "day == \"2026-00-10\"",
        "day == \"2026-04-31\"",
        "day == \"2026-01-00\"",
        "day == \"2026-1-5\"",
        "day == \"2026/01/05\"",
        "day == \"not-a-date\"",
        "day == \"2026-01-{qty}\"",
        "day == name",
        "day == made",
        "id == \"550e8400e29b41d4a716446655440000\"",
        "id == \"550e8400-e29b-41d4-a716-44665544000\"",
        "id == \"550e8400-e29b-41d4-a716-4466554400000\"",
        "id == \"550e8400-e29b-41d4-a716-44665544000g\"",
        "id == \"550e840-0e29b-41d4-a716-446655440000\"",
        "id == \"550e8400-e29b-41d4-a716-44665544{qty}\"",
        "id == name",
        "blob < blob",
        "blob <= blob",
        "blob > blob",
        "blob >= blob",
        "blob + blob",
        "blob ++ blob",
        "blob in tags",
        "blob[0]",
        "blob.x",
        "blob == \"abc\"",
    ] {
        let err = check_err(bad, &cols, UseSite::ComputedColumn, &opts);
        assert_eq!(err.kind, CheckErrorKind::TypeMismatch, "{bad}");
    }
}

#[test]
fn json_rules_in_access_rule_vs_filter() {
    let cols = default_columns();
    let opts = default_opts();

    check_ok("data.level > 3", &cols, UseSite::Filter, &opts);
    check_ok("slugify(data.name)", &cols, UseSite::ComputedColumn, &opts);
    check_ok(
        "regex::test(data.name, \"a\")",
        &cols,
        UseSite::Filter,
        &opts,
    );
    check_ok(
        "path::get(data, \"a.b\")",
        &cols,
        UseSite::ComputedColumn,
        &opts,
    );

    let allowed_in_rule = [
        "data.ok",
        "data.ok and active",
        "not data.ok",
        "if data.ok then true else false",
        "data.role == \"admin\"",
        "data.role != \"guest\"",
        "data.level > 3",
        "data.level <= 10",
        "data.level + 1 > 3",
        "\"admin\" in data.roles",
        "data.role in [\"admin\"]",
        "(data.name ?? \"x\") == \"x\"",
        "coalesce(data.name, \"x\") == \"x\"",
        "default(data.name, \"x\") == \"x\"",
        "is_null(data.x)",
        "is_blank(data.x)",
        "type_of(data.x) == \"string\"",
        "lower(data.name) == \"a\"",
        "upper(data.name) == \"A\"",
        "trim(data.name) == \"a\"",
        "contains(data.name, \"a\")",
        "starts_with(data.name, \"a\")",
        "ends_with(data.name, \"a\")",
        "len(data.items) > 0",
        "some(data.roles, r => r == \"admin\")",
        "every(data.roles, r => r != \"banned\")",
        "includes(data.roles, \"admin\")",
        "count_where(data.roles, r => r == \"admin\") > 0",
        "has_key(data, \"role\")",
        "as_int(data.level) > 1",
        "as_float(data.score) > 1.0",
        "as_string(data.id) == \"1\"",
        "as_bool(data.ok)",
    ];
    for src in allowed_in_rule {
        assert_eq!(
            check_ok(src, &cols, UseSite::AccessRule, &opts).ty,
            DtlType::Bool,
            "{src}"
        );
    }

    let disallowed_in_rule = [
        "slugify(data.name) == \"a\"",
        "regex::test(data.name, \"a\")",
        "path::get(data, \"a.b\") == \"x\"",
        "split(data.name, \",\") == [\"a\"]",
        "let x = data.name in slugify(x) == \"a\"",
        "let f = (x => slugify(x)) in f(data.name) == \"a\"",
        "let p = path::get(data, \"a\") in lower(p) == \"x\"",
        "some(data.roles, r => slugify(r) == \"a\")",
        "let r = (x => x) in slugify(r(data.name)) == \"a\"",
    ];
    for src in disallowed_in_rule {
        let err = check_err(src, &cols, UseSite::AccessRule, &opts);
        assert_eq!(err.kind, CheckErrorKind::TypeMismatch, "{src}");
    }
}

#[test]
fn record_in_indexing_and_not_a_condition() {
    let cols = default_columns();
    let opts = default_opts();

    assert_eq!(
        check_ok("rec.name", &cols, UseSite::ComputedColumn, &opts).ty,
        DtlType::String
    );
    assert_eq!(
        check_ok("rec.age", &cols, UseSite::ComputedColumn, &opts).ty,
        DtlType::Nullable(Box::new(DtlType::Int))
    );
    assert_eq!(
        check_err("rec.age + 1", &cols, UseSite::ComputedColumn, &opts).kind,
        CheckErrorKind::MayBeEmpty
    );
    assert_eq!(
        check_ok("(rec.age ?? 0) + 1", &cols, UseSite::ComputedColumn, &opts).ty,
        DtlType::Int
    );
    assert_eq!(
        check_err("rec.missing", &cols, UseSite::ComputedColumn, &opts).kind,
        CheckErrorKind::TypeMismatch
    );
    check_ok("obj.any_field", &cols, UseSite::ComputedColumn, &opts);
    check_ok("obj[\"k\"]", &cols, UseSite::ComputedColumn, &opts);
    assert_eq!(
        check_ok("\"k\" in obj", &cols, UseSite::Filter, &opts).ty,
        DtlType::Bool
    );
    assert_eq!(
        check_ok("tags[0]", &cols, UseSite::ComputedColumn, &opts).ty,
        DtlType::String
    );
    assert_eq!(
        check_ok("tags[qty]", &cols, UseSite::ComputedColumn, &opts).ty,
        DtlType::String
    );

    for bad_idx in [
        "tags[\"admin\"]",
        "tags[active]",
        "tags[cost]",
        "tags[null]",
        "tags[1.5]",
        "name[0]",
    ] {
        let err = check_err(bad_idx, &cols, UseSite::ComputedColumn, &opts);
        assert_eq!(err.kind, CheckErrorKind::TypeMismatch, "{bad_idx}");
    }

    for bad_cond in [
        "if name then 1 else 2",
        "if qty then 1 else 2",
        "if cost then 1 else 2",
        "active and name",
        "name or active",
        "not qty",
        "not name",
    ] {
        let err = check_err(bad_cond, &cols, UseSite::ComputedColumn, &opts);
        assert_eq!(err.kind, CheckErrorKind::NotACondition, "{bad_cond}");
    }

    for site in [UseSite::Filter, UseSite::Check, UseSite::AccessRule] {
        assert_eq!(
            check_err("name", &cols, site, &opts).kind,
            CheckErrorKind::NotACondition,
            "{site:?}"
        );
        assert_eq!(
            check_err("qty", &cols, site, &opts).kind,
            CheckErrorKind::NotACondition,
            "{site:?}"
        );
    }
    assert_eq!(
        check_ok("name", &cols, UseSite::ComputedColumn, &opts).ty,
        DtlType::String
    );
}
