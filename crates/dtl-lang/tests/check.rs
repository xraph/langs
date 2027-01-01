//! Static check tests for standalone DTL expressions and named-function files.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use dtl_lang::{
    CheckErrorKind, CheckOptions, CheckStage, DataDep, DtlType, FreeName, HostFunctionSpec,
    ParseLimits, Stability, check_file, check_file_as, check_standalone, parse_expr,
    parse_expr_with_bools, parse_file,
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

    fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Number(raw) => raw.parse::<i64>().ok(),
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

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let start = self.pos;
        let end = start + 4;
        let slice = self
            .src
            .get(start..end)
            .ok_or_else(|| format!("short \\u escape at byte {start}"))?;
        let code = u16::from_str_radix(slice, 16)
            .map_err(|_| format!("invalid \\u escape {slice:?} at byte {start}"))?;
        self.pos = end;
        Ok(code)
    }

    fn parse_unicode_escape(&mut self) -> Result<char, String> {
        let first = self.parse_hex4()?;
        if (0xD800..=0xDBFF).contains(&first) {
            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                return Err(format!("unpaired high surrogate at byte {}", self.pos));
            }
            self.pos += 2;
            let second = self.parse_hex4()?;
            if !(0xDC00..=0xDFFF).contains(&second) {
                return Err(format!("invalid low surrogate at byte {}", self.pos));
            }
            let scalar = 0x1_0000 + (u32::from(first - 0xD800) << 10) + u32::from(second - 0xDC00);
            char::from_u32(scalar).ok_or_else(|| format!("invalid scalar 0x{scalar:x}"))
        } else if (0xDC00..=0xDFFF).contains(&first) {
            Err(format!("unexpected low surrogate at byte {}", self.pos))
        } else {
            char::from_u32(u32::from(first))
                .ok_or_else(|| format!("invalid code point 0x{first:x}"))
        }
    }

    fn parse_escape(&mut self) -> Result<char, String> {
        let esc = self
            .peek()
            .ok_or_else(|| format!("unterminated escape at byte {}", self.pos))?;
        self.pos += 1;
        match esc {
            b'"' => Ok('"'),
            b'\\' => Ok('\\'),
            b'/' => Ok('/'),
            b'b' => Ok('\u{0008}'),
            b'f' => Ok('\u{000c}'),
            b'n' => Ok('\n'),
            b'r' => Ok('\r'),
            b't' => Ok('\t'),
            b'u' => self.parse_unicode_escape(),
            other => Err(format!(
                "invalid escape \\{} at byte {}",
                other as char, self.pos
            )),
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
                    out.push(self.parse_escape()?);
                    chunk_start = self.pos;
                }
                0x00..=0x1F => {
                    return Err(format!("control byte 0x{b:02x} at byte {}", self.pos));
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
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at byte {start}")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            let frac = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == frac {
                return Err(format!("missing fraction digits at byte {start}"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == exp {
                return Err(format!("missing exponent digits at byte {start}"));
            }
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

fn parse_json(src: &str) -> Json {
    JsonParser::new(src)
        .parse()
        .unwrap_or_else(|e| panic!("failed to parse JSON: {e}"))
}

fn spec_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../lotaki/docs/spec")
}

fn list_standalone_case_files() -> Vec<PathBuf> {
    let dir = spec_dir().join("cases/dtl");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| {
            entry
                .unwrap_or_else(|e| panic!("directory entry error: {e}"))
                .path()
        })
        .filter(|path| {
            path.extension().and_then(|ext| ext.to_str()) == Some("json")
                && !matches!(
                    path.file_name().and_then(|s| s.to_str()),
                    Some("schema.json" | "access_rules.json")
                )
        })
        .collect();
    files.sort();
    files
}

fn load_json_object(path: &Path) -> BTreeMap<String, Json> {
    let text =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    parse_json(&text)
        .as_object()
        .cloned()
        .unwrap_or_else(|| panic!("{} root must be an object", path.display()))
}

struct ExpectedErr<'a> {
    stage: &'a str,
    kind: &'a str,
    line: Option<u32>,
    column: Option<u32>,
}

fn case_expected_error(case: &BTreeMap<String, Json>) -> Option<ExpectedErr<'_>> {
    let outcome = match case.get("rust") {
        Some(Json::Null) | None => case.get("go")?,
        Some(val) => val,
    };
    let err = outcome.as_object()?.get("error")?.as_object()?;
    Some(ExpectedErr {
        stage: err.get("stage")?.as_str()?,
        kind: err.get("kind")?.as_str()?,
        line: err.get("line").and_then(Json::as_u32),
        column: err.get("column").and_then(Json::as_u32),
    })
}

fn host_options_for_case(case: &BTreeMap<String, Json>) -> CheckOptions {
    let mut opts = CheckOptions::default();
    let Some(fns) = case.get("functions").and_then(Json::as_object) else {
        return opts;
    };
    let call_ns = case
        .get("call")
        .and_then(Json::as_str)
        .and_then(|call| call.rsplit_once("::").map(|(ns, _)| ns));

    for (fn_name, def) in fns {
        let src = def
            .as_str()
            .unwrap_or_else(|| panic!("function {fn_name} source must be a string"));
        let parsed = parse_file(src, &ParseLimits::CRATE)
            .unwrap_or_else(|e| panic!("host function {fn_name} failed to parse: {e}"));
        let main_fn = parsed
            .functions
            .last()
            .unwrap_or_else(|| panic!("host function {fn_name} has no fn"));
        let min_args = main_fn
            .params
            .iter()
            .filter(|p| !p.rest && p.default.is_none())
            .count();
        let max_args = if main_fn.params.iter().any(|p| p.rest) {
            None
        } else {
            Some(main_fn.params.len())
        };
        let make_spec = |name: String| HostFunctionSpec {
            name,
            min_args,
            max_args,
            takes: vec![DtlType::Any; main_fn.params.len()],
            returns: DtlType::Any,
            stability: Stability::Stable,
            outside_service: false,
        };
        opts.host_functions.push(make_spec(fn_name.clone()));
        if let Some((ns, short)) = fn_name.rsplit_once("::")
            && call_ns == Some(ns)
        {
            opts.host_functions.push(make_spec(short.to_owned()));
        }
    }
    opts
}

fn eval_spec_case(
    file_name: &str,
    name: &str,
    source: &str,
    case: &BTreeMap<String, Json>,
) -> (Result<dtl_lang::CheckedInfo, dtl_lang::CheckError>, usize) {
    if case.contains_key("call") {
        let parsed = parse_file(source, &ParseLimits::CRATE)
            .unwrap_or_else(|e| panic!("{file_name}/{name}: unexpected parse error: {e}"));
        let opts = host_options_for_case(case);
        let call_leaf = case
            .get("call")
            .and_then(Json::as_str)
            .map(|call| call.rsplit_once("::").map_or(call, |(_, leaf)| leaf));
        return (
            check_file_as(&parsed, call_leaf, &opts),
            parsed.ast.exprs().len(),
        );
    }
    let parsed = if file_name == "leftover.json" {
        let bools: Vec<&str> =
            case.get("input")
                .and_then(Json::as_object)
                .map_or_default(|input| {
                    input
                        .iter()
                        .filter_map(|(k, v)| matches!(v, Json::Bool(_)).then_some(k.as_str()))
                        .collect()
                });
        parse_expr_with_bools(source, &ParseLimits::CRATE, &bools)
    } else {
        parse_expr(source, &ParseLimits::CRATE)
    }
    .unwrap_or_else(|e| panic!("{file_name}/{name}: unexpected parse error: {e}"));
    (
        check_standalone(&parsed, &CheckOptions::default()),
        parsed.ast.exprs().len(),
    )
}

fn check_single_spec_case(
    file_name: &str,
    case: &BTreeMap<String, Json>,
    check_err_counts: &mut BTreeMap<String, usize>,
    failures: &mut BTreeMap<String, Vec<String>>,
) {
    let name = case
        .get("name")
        .and_then(Json::as_str)
        .unwrap_or("<unnamed>");
    let source = case
        .get("source")
        .and_then(Json::as_str)
        .unwrap_or_else(|| panic!("{file_name}: case {name} missing source"));

    let expected = case_expected_error(case);
    if matches!(expected.as_ref(), Some(e) if e.stage == "parse") {
        return;
    }

    let is_owner_no_arms = file_name == "match.json" && name == "no arms";
    let is_owner_dup_param = file_name == "functions.json" && name == "form 17";
    let (result, node_count) = eval_spec_case(file_name, name, source, case);

    if is_owner_no_arms {
        verify_err(
            file_name,
            name,
            result,
            "match_not_exhaustive",
            1,
            1,
            failures,
        );
        return;
    }
    if is_owner_dup_param {
        verify_err(
            file_name,
            name,
            result,
            "duplicate_variable",
            1,
            14,
            failures,
        );
        return;
    }

    if let Some(exp) = expected
        && exp.stage == "check"
    {
        *check_err_counts.entry(file_name.to_owned()).or_default() += 1;
        let line = exp
            .line
            .unwrap_or_else(|| panic!("{file_name}/{name}: check error missing line"));
        let column = exp
            .column
            .unwrap_or_else(|| panic!("{file_name}/{name}: check error missing column"));
        verify_err(file_name, name, result, exp.kind, line, column, failures);
        return;
    }

    match result {
        Ok(info) => {
            if info.expr_types.len() != node_count {
                failures
                    .entry(file_name.to_owned())
                    .or_default()
                    .push(format!(
                        "{name}: expr_types len {} != ast exprs len {node_count}",
                        info.expr_types.len()
                    ));
            }
        }
        Err(err) => {
            failures
                .entry(file_name.to_owned())
                .or_default()
                .push(format!("{name}: expected Ok, got {err}"));
        }
    }
}

fn verify_err(
    file_name: &str,
    name: &str,
    result: Result<dtl_lang::CheckedInfo, dtl_lang::CheckError>,
    want_kind: &str,
    want_line: u32,
    want_col: u32,
    failures: &mut BTreeMap<String, Vec<String>>,
) {
    match result {
        Err(err) => {
            if err.stage != CheckStage::Check
                || err.kind.name() != want_kind
                || err.pos.line != want_line
                || err.pos.column != want_col
            {
                failures.entry(file_name.to_owned()).or_default().push(format!(
                    "{name}: expected (Check, {want_kind}, {want_line}:{want_col}), got ({:?}, {}, {}:{}, msg={:?})",
                    err.stage,
                    err.kind.name(),
                    err.pos.line,
                    err.pos.column,
                    err.message
                ));
            }
        }
        Ok(info) => {
            failures
                .entry(file_name.to_owned())
                .or_default()
                .push(format!(
                    "{name}: expected ({want_kind}, {want_line}:{want_col}), got Ok({:?})",
                    info.ty
                ));
        }
    }
}

fn format_failures(failures: &BTreeMap<String, Vec<String>>) -> String {
    let mut total = 0usize;
    let mut out = String::new();
    for (file, list) in failures {
        total += list.len();
        out.push_str(&format!("\n  {file}: {} failed", list.len()));
        for item in list.iter().take(5) {
            out.push_str(&format!("\n    - {item}"));
        }
        if list.len() > 5 {
            out.push_str(&format!("\n    - ... ({} more)", list.len() - 5));
        }
    }
    format!("{total} check spec failure(s):{out}")
}

fn standalone_ok(src: &str) -> dtl_lang::CheckedInfo {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    let info = check_standalone(&parsed, &CheckOptions::default())
        .unwrap_or_else(|e| panic!("expected Ok for {src:?}, got {e}"));
    assert_eq!(info.expr_types.len(), parsed.ast.exprs().len());
    info
}

fn standalone_err(src: &str) -> dtl_lang::CheckError {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    let err = match check_standalone(&parsed, &CheckOptions::default()) {
        Err(err) => err,
        Ok(info) => panic!("expected Err for {src:?}, got Ok({info:?})"),
    };
    assert_eq!(err.stage, CheckStage::Check);
    err
}

fn file_ok(src: &str, opts: &CheckOptions) -> dtl_lang::CheckedInfo {
    let parsed =
        parse_file(src, &ParseLimits::CRATE).unwrap_or_else(|e| panic!("parse failed: {e}"));
    let info = check_file(&parsed, opts).unwrap_or_else(|e| panic!("expected Ok, got {e}"));
    assert_eq!(info.expr_types.len(), parsed.ast.exprs().len());
    info
}

fn file_err(src: &str, opts: &CheckOptions) -> dtl_lang::CheckError {
    let parsed =
        parse_file(src, &ParseLimits::CRATE).unwrap_or_else(|e| panic!("parse failed: {e}"));
    let err = check_file(&parsed, opts).expect_err("expected check_file error");
    assert_eq!(err.stage, CheckStage::Check);
    err
}

#[test]
fn all_standalone_spec_cases_and_523_check_errors() {
    let files = list_standalone_case_files();
    assert_eq!(files.len(), 13);

    let mut check_err_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for path in files {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .expect("utf-8 file name");
        let root = load_json_object(&path);
        let cases = root
            .get("cases")
            .and_then(Json::as_array)
            .unwrap_or_else(|| panic!("{file_name}: missing cases"));
        for entry in cases {
            let case = entry
                .as_object()
                .unwrap_or_else(|| panic!("{file_name}: case must be object"));
            check_single_spec_case(file_name, case, &mut check_err_counts, &mut failures);
        }
    }

    assert!(failures.is_empty(), "{}", format_failures(&failures));

    let total_check_errors: usize = check_err_counts.values().sum();
    assert_eq!(total_check_errors, 523);
    assert_eq!(check_err_counts.get("functions.json"), Some(&22));
    assert_eq!(check_err_counts.get("grammar.json"), Some(&5));
    assert_eq!(check_err_counts.get("limits.json"), Some(&2));
    assert_eq!(check_err_counts.get("match.json"), Some(&2));
    assert_eq!(check_err_counts.get("numbers.json"), Some(&4));
    assert_eq!(check_err_counts.get("operators_written.json"), Some(&56));
    assert_eq!(check_err_counts.get("stdlib_arguments.json"), Some(&432));
}

#[test]
fn free_variables_match_spec_and_p13() {
    let cases: &[(&str, &[(&str, bool)])] = &[
        ("price * qty > 10", &[("price", false), ("qty", false)]),
        (
            "xs | filter(x => x > low)",
            &[("low", false), ("xs", false)],
        ),
        ("let a = b in a + c", &[("b", false), ("c", false)]),
        ("user.site.id", &[("user", false)]),
        ("$rate + x", &[("$rate", true), ("x", false)]),
        ("global.env", &[]),
        ("1 + 1", &[]),
        ("\"{a} and {b}\"", &[("a", false), ("b", false)]),
        (
            "z + a + z + $b + $a + global.x",
            &[("$a", true), ("$b", true), ("a", false), ("z", false)],
        ),
        ("match 5: when y => 1 when _ => 2", &[("y", false)]),
    ];

    for (src, want) in cases {
        let info = standalone_ok(src);
        let expected: Vec<FreeName> = want
            .iter()
            .map(|(name, is_param)| FreeName {
                name: (*name).to_owned(),
                is_param: *is_param,
            })
            .collect();
        assert_eq!(info.free, expected, "free mismatch for {src}");
    }
}

fn load_aliases() -> BTreeMap<String, String> {
    let path = spec_dir().join("tools/dtl/aliases.txt");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read aliases: {e}"));
    let mut aliases = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let quoted: Vec<&str> = trimmed.split('"').collect();
        assert!(quoted.len() >= 4, "malformed alias line: {trimmed}");
        aliases.insert(quoted[1].to_owned(), quoted[3].to_owned());
    }
    aliases
}

fn args_list(count: usize) -> String {
    (0..count)
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[test]
fn registry_224_builtins_and_40_aliases_arity_and_canonical_names() {
    let reg_path = spec_dir().join("tools/dtl/registry.json");
    let reg_text = fs::read_to_string(&reg_path).unwrap_or_else(|e| panic!("read registry: {e}"));
    let entries = parse_json(&reg_text)
        .as_array()
        .expect("registry array")
        .to_vec();
    let aliases = load_aliases();

    assert_eq!(entries.len(), 264);
    assert_eq!(aliases.len(), 40);

    let mut canonical_seen = BTreeSet::new();
    for item in &entries {
        let obj = item.as_object().expect("registry entry object");
        let name = obj.get("Name").and_then(Json::as_str).expect("Name");
        let raw_min = obj.get("Min").and_then(Json::as_i64).expect("Min");
        let raw_max = obj.get("Max").and_then(Json::as_i64).expect("Max");

        let (min_args, max_args) = if matches!(name, "DEBUG" | "PRINT") {
            (0usize, None)
        } else {
            let min = usize::try_from(raw_min).expect("non-negative min");
            let max = if raw_max < 0 {
                None
            } else {
                Some(usize::try_from(raw_max).expect("non-negative max"))
            };
            (min, max)
        };

        let canonical = aliases.get(name).map_or(name, String::as_str);
        if !aliases.contains_key(name) {
            canonical_seen.insert(name.to_owned());
        }

        let ok_min = format!("{name}({})", args_list(min_args));
        let info = standalone_ok(&ok_min);
        assert!(
            info.used_functions.contains(canonical),
            "{ok_min}: expected canonical {canonical:?} in {:?}",
            info.used_functions
        );

        if let Some(max) = max_args {
            if max > min_args {
                let ok_max = format!("{name}({})", args_list(max));
                let info_max = standalone_ok(&ok_max);
                assert!(info_max.used_functions.contains(canonical));
            }
            let too_many = format!("{name}({})", args_list(max + 1));
            let err = standalone_err(&too_many);
            assert_eq!(err.kind, CheckErrorKind::WrongArity, "{too_many}");
            assert_eq!((err.pos.line, err.pos.column), (1, 1), "{too_many}");
        } else {
            let ok_variadic = format!("{name}({})", args_list(min_args + 3));
            let info_var = standalone_ok(&ok_variadic);
            assert!(info_var.used_functions.contains(canonical));
        }

        if min_args > 0 {
            let too_few = format!("{name}({})", args_list(min_args - 1));
            let err = standalone_err(&too_few);
            assert_eq!(err.kind, CheckErrorKind::WrongArity, "{too_few}");
            assert_eq!((err.pos.line, err.pos.column), (1, 1), "{too_few}");
        }
    }

    assert_eq!(canonical_seen.len(), 224);

    for src in [
        "DEBUG()",
        "PRINT()",
        "debug()",
        "print()",
        "Debug(1, 2)",
        "Print(1)",
    ] {
        let info = standalone_ok(src);
        let expected = if src.to_ascii_lowercase().starts_with("debug") {
            "DEBUG"
        } else {
            "PRINT"
        };
        assert!(info.used_functions.contains(expected), "{src}");
    }
}

#[test]
fn deprecated_builtins_and_query_canonicalization() {
    let deprecated = [
        "query_count",
        "schema_get",
        "schema_columns",
        "schema_validate",
        "http_get",
        "http_post",
        "pipeline_run",
        "viz_transform",
        "agent_call",
    ];
    for name in deprecated {
        let err = standalone_err(&format!("{name}(\"x\")"));
        assert_eq!(err.kind, CheckErrorKind::DeprecatedBuiltin, "{name}");
        assert_eq!((err.pos.line, err.pos.column), (1, 1), "{name}");

        let ferr = file_err(
            &format!("fn f() -> any => {name}()"),
            &CheckOptions::default(),
        );
        assert_eq!(ferr.kind, CheckErrorKind::DeprecatedBuiltin, "{name}");
        assert_eq!((ferr.pos.line, ferr.pos.column), (1, 18), "{name}");
    }

    let shadowed = file_ok(
        "fn http_get(x: any) -> any => x\nfn f() -> any => http_get(1)",
        &CheckOptions::default(),
    );
    assert!(!shadowed.used_functions.contains("http_get"));

    let q1 = standalone_ok("query(\"orders\")");
    assert!(q1.uses_query);
    assert!(q1.used_functions.contains("dataset::query"));

    let q2 = standalone_ok("dataset::query(\"orders\")");
    assert!(q2.uses_query);
    assert!(q2.used_functions.contains("dataset::query"));

    let q3 = standalone_ok("\"orders\" | dataset::query");
    assert!(q3.uses_query);
    assert!(q3.used_functions.contains("dataset::query"));

    for bad in [
        "dataset::query()",
        "dataset::query(\"a\", \"b\")",
        "\"a\" | dataset::query(\"b\")",
    ] {
        let err = standalone_err(bad);
        assert_eq!(err.kind, CheckErrorKind::WrongArity, "{bad}");
    }

    let unknown = standalone_err("app::query(\"x\")");
    assert_eq!(unknown.kind, CheckErrorKind::UnknownFunction);
    assert_eq!((unknown.pos.line, unknown.pos.column), (1, 1));
}

#[test]
fn scope_shadowing_recursion_use_and_known_arithmetic() {
    let opts = CheckOptions::default();

    let dup_param = file_err("fn f(a: int, a: int) -> any => a", &opts);
    assert_eq!(dup_param.kind, CheckErrorKind::DuplicateVariable);
    assert_eq!((dup_param.pos.line, dup_param.pos.column), (1, 14));

    let dup_rest = file_err("fn f(a: int, ...a: int) -> any => a", &opts);
    assert_eq!(dup_rest.kind, CheckErrorKind::DuplicateVariable);

    let dup_global_let_in = standalone_err("let global = 1 in global");
    assert_eq!(dup_global_let_in.kind, CheckErrorKind::DuplicateVariable);

    let self_call = file_err(
        "fn f() -> any:\n  let g = (n => if n <= 0 then 0 else g(n - 1))\n  g(3)",
        &opts,
    );
    assert_eq!(self_call.kind, CheckErrorKind::UnknownFunction);
    assert_eq!((self_call.pos.line, self_call.pos.column), (2, 39));

    let self_val = file_err(
        "fn f() -> any:\n  let g = (n => if n <= 0 then 0 else g)\n  g(3)",
        &opts,
    );
    assert_eq!(self_val.kind, CheckErrorKind::UndefinedVar);
    assert_eq!((self_val.pos.line, self_val.pos.column), (2, 39));

    file_ok(
        "fn f() -> any:\n  let abs = (n => if n <= 0 then \"done\" else abs(n - 1))\n  abs(3)",
        &opts,
    );
    file_ok(
        "fn f() -> any:\n  let abs = ((a, b) => a + b)\n  abs(1, 2)",
        &opts,
    );
    standalone_ok("let x = 1 in let x = 2 in x");
    standalone_ok("let double = (x => x * 2) in 3 | double");

    let use_regex = file_ok(
        "fn f() -> bool:\n  use regex\n  test(\"abc\", \"a\")",
        &opts,
    );
    assert!(use_regex.used_functions.contains("regex::test"));
    assert!(use_regex.data_deps.contains(&DataDep::UnicodeTables));

    let match_err = file_err(
        "fn f(y: int) -> any => match 5: when z => 1 when _ => 2",
        &opts,
    );
    assert_eq!(match_err.kind, CheckErrorKind::UndefinedVar);

    let no_arms = standalone_err("match 5:");
    assert_eq!(no_arms.kind, CheckErrorKind::MatchNotExhaustive);
    assert_eq!((no_arms.pos.line, no_arms.pos.column), (1, 1));

    for bad_arith in [
        "let s = \"a\" in s + 1",
        "let s = \"a\" in 1 + s",
        "let s = \"a\" in s - 1",
        "let s = \"a\" in s * 1",
        "let s = \"a\" in s / 1",
        "let s = \"a\" in s % 1",
    ] {
        let err = standalone_err(bad_arith);
        assert_eq!(err.kind, CheckErrorKind::TypeMismatch, "{bad_arith}");
    }
    standalone_ok("\"a\" + \"b\"");
    standalone_ok("x + 1");
    standalone_ok("x + \"a\"");
}

#[test]
fn deterministic_suggestions_error_display_and_expr_types() {
    let opts = CheckOptions::default();

    for _ in 0..10 {
        let prise = file_err("fn f(price: int) -> int => prise", &opts);
        assert_eq!(prise.kind, CheckErrorKind::UndefinedVar);
        assert_eq!(prise.suggestion.as_deref(), Some("price"));

        let uper = standalone_err("uper(\"a\")");
        assert_eq!(uper.kind, CheckErrorKind::UnknownFunction);
        assert_eq!(uper.suggestion.as_deref(), Some("upper"));

        let var_tie = file_err("fn f(b_val: int, a_val: int) -> int => c_val", &opts);
        assert_eq!(var_tie.kind, CheckErrorKind::UndefinedVar);
        assert_eq!(var_tie.suggestion.as_deref(), Some("a_val"));

        let fn_tie = standalone_err("lan(1)");
        assert_eq!(fn_tie.kind, CheckErrorKind::UnknownFunction);
        assert_eq!(fn_tie.suggestion.as_deref(), Some("len"));

        let fn_tie2 = standalone_err("ma([1], x => x)");
        assert_eq!(fn_tie2.kind, CheckErrorKind::UnknownFunction);
        assert_eq!(fn_tie2.suggestion.as_deref(), Some("map"));
    }

    let far = standalone_err("zzzzzzzzzzzzzzzzzz()");
    assert_eq!(far.suggestion, None);

    let err = standalone_err("nope(1)");
    let display = format!("{err}");
    let debug = format!("{err:?}");
    assert_eq!(display, debug);
    assert!(display.starts_with("unknown_function: "));
    assert!(display.ends_with("(line 1, column 1)"));
    let as_err: &dyn Error = &err;
    assert!(as_err.source().is_none());

    let names = [
        (CheckErrorKind::TooDeep, "too_deep"),
        (CheckErrorKind::UndefinedVar, "undefined_var"),
        (CheckErrorKind::UnknownFunction, "unknown_function"),
        (CheckErrorKind::WrongArity, "wrong_arity"),
        (CheckErrorKind::TypeMismatch, "type_mismatch"),
        (CheckErrorKind::DuplicateVariable, "duplicate_variable"),
        (CheckErrorKind::MatchNotExhaustive, "match_not_exhaustive"),
        (CheckErrorKind::DeprecatedBuiltin, "deprecated_builtin"),
        (CheckErrorKind::MayBeEmpty, "may_be_empty"),
        (CheckErrorKind::NotAllowedHere, "not_allowed_here"),
        (CheckErrorKind::NotStable, "not_stable"),
        (CheckErrorKind::NotACondition, "not_a_condition"),
    ];
    for (kind, wire) in names {
        assert_eq!(kind.name(), wire);
    }

    assert_eq!(standalone_ok("1 + 2").ty, DtlType::Int);
    assert_eq!(standalone_ok("\"a\" ++ 1").ty, DtlType::String);
    assert_eq!(standalone_ok("true and false").ty, DtlType::Bool);
    assert_eq!(standalone_ok("1.5").ty, DtlType::Float);
    assert_eq!(standalone_ok("null").ty, DtlType::Null);
    assert_eq!(standalone_ok("()").ty, DtlType::Null);
    assert_eq!(
        standalone_ok("[1, 2]").ty,
        DtlType::Array(Box::new(DtlType::Int))
    );

    let parsed = parse_expr("1 + 2", &ParseLimits::CRATE).expect("parse");
    let info = check_standalone(&parsed, &opts).expect("check");
    assert_eq!(info.expr_types.len(), 3);
    assert_eq!(info.expr_types[parsed.root.0 as usize], DtlType::Int);

    let custom_opts = CheckOptions {
        max_depth: 5,
        ..CheckOptions::default()
    };
    let ok5 = parse_expr("1+1+1+1+1", &ParseLimits::CRATE).expect("parse 5");
    assert!(check_standalone(&ok5, &custom_opts).is_ok());
    let err6 = parse_expr("1+1+1+1+1+1", &ParseLimits::CRATE).expect("parse 6");
    let derr = check_standalone(&err6, &custom_opts).expect_err("6 exceeds max_depth 5");
    assert_eq!(derr.kind, CheckErrorKind::TooDeep);
    assert_eq!((derr.pos.line, derr.pos.column), (1, 1));
}

#[test]
fn deep_chains_and_nesting_safe_on_one_mib_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(1_048_576)
        .spawn(|| {
            let plus_256 = vec!["1"; 256].join("+");
            let plus_257 = vec!["1"; 257].join("+");
            let or_257 = vec!["false"; 257].join(" or ");
            let and_256 = vec!["true"; 256].join(" and ");
            let coal_257 = vec!["x"; 257].join(" ?? ");
            let parens_256 = format!("{}1{}", "(".repeat(255), ")".repeat(255));
            let lists_256 = format!("{}{}", "[".repeat(255), "]".repeat(255));

            let opts = CheckOptions::default();

            let p256 = parse_expr(&plus_256, &ParseLimits::CRATE).expect("plus 256 parse");
            assert!(check_standalone(&p256, &opts).is_ok());

            let p257 = parse_expr(&plus_257, &ParseLimits::CRATE).expect("plus 257 parse");
            let e257 = check_standalone(&p257, &opts).expect_err("plus 257 err");
            assert_eq!(e257.kind, CheckErrorKind::TooDeep);
            assert_eq!((e257.pos.line, e257.pos.column), (1, 1));

            let o257 = parse_expr(&or_257, &ParseLimits::CRATE).expect("or 257 parse");
            let eo257 = check_standalone(&o257, &opts).expect_err("or 257 err");
            assert_eq!(eo257.kind, CheckErrorKind::TooDeep);
            assert_eq!((eo257.pos.line, eo257.pos.column), (1, 1));

            let a256 = parse_expr(&and_256, &ParseLimits::CRATE).expect("and 256 parse");
            assert!(check_standalone(&a256, &opts).is_ok());

            let c257 = parse_expr(&coal_257, &ParseLimits::CRATE).expect("coal 257 parse");
            let ec257 = check_standalone(&c257, &opts).expect_err("coal 257 err");
            assert_eq!(ec257.kind, CheckErrorKind::TooDeep);
            assert_eq!((ec257.pos.line, ec257.pos.column), (1, 1));

            let pr = parse_expr(&parens_256, &ParseLimits::CRATE).expect("parens parse");
            assert!(check_standalone(&pr, &opts).is_ok());

            let ls = parse_expr(&lists_256, &ParseLimits::CRATE).expect("lists parse");
            assert!(check_standalone(&ls, &opts).is_ok());
        })
        .expect("spawn 1 MiB stack thread");
    handle.join().expect("1 MiB stack thread panicked");
}

#[test]
fn check_file_as_main_selection_and_effect_isolation() {
    let opts = CheckOptions::default();

    let first_main = parse_file(
        "fn f() -> int => helper(4)\nfn helper(a: int) -> int => a * 2",
        &ParseLimits::CRATE,
    )
    .expect("parse first_main");
    let info = check_file_as(&first_main, Some("f"), &opts).expect("first_main ok");
    assert_eq!(info.ty, DtlType::Int);

    let fallback = parse_file(
        "fn first() -> string => \"a\"\nfn last() -> int => 1",
        &ParseLimits::CRATE,
    )
    .expect("parse fallback");
    let fallback_info = check_file_as(&fallback, Some("missing"), &opts).expect("fallback ok");
    assert_eq!(fallback_info.ty, DtlType::Int);

    let helper_calls_main = parse_file(
        "fn f() -> int => helper()\nfn helper() -> int => f()",
        &ParseLimits::CRATE,
    )
    .expect("parse helper_calls_main");
    let err =
        check_file_as(&helper_calls_main, Some("f"), &opts).expect_err("helper cannot call main");
    assert_eq!(err.stage, CheckStage::Check);
    assert_eq!(err.kind, CheckErrorKind::UnknownFunction);

    let uncalled_effects = parse_file(
        "fn noisy() -> any:\n  let q = query(\"orders\")\n  let t = dt_in_zone(now(), \"UTC\")\n  let s = upper(\"a\")\n  random()\nfn f() -> int => 42",
        &ParseLimits::CRATE,
    )
    .expect("parse uncalled_effects");
    let clean = check_file_as(&uncalled_effects, Some("f"), &opts).expect("uncalled_effects ok");
    assert_eq!(clean.ty, DtlType::Int);
    assert_eq!(clean.stability, Stability::Stable);
    assert!(!clean.uses_query);
    assert!(!clean.uses_outside_service);
    assert!(clean.data_deps.is_empty());

    let mut empty = parse_file("fn f() -> int => 1", &ParseLimits::CRATE).expect("parse empty");
    empty.functions.clear();
    let empty_info = check_file_as(&empty, Some("f"), &opts).expect("empty file ok");
    assert_eq!(empty_info.ty, DtlType::Null);
    assert_eq!(empty_info.stability, Stability::Stable);
    assert!(!empty_info.uses_query);
    assert!(!empty_info.uses_outside_service);
    assert!(empty_info.data_deps.is_empty());
}
