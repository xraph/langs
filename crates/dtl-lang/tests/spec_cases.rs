//! Spec case runner for `dtl-lang` against the shared DTL JSON case suite.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use dtl_lang::{ParseErrorKind, ParseLimits, parse_expr, parse_expr_with_bools, parse_file};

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
            Some(b'n') => {
                self.expect_literal(b"null")?;
                Ok(Json::Null)
            }
            Some(b't') => {
                self.expect_literal(b"true")?;
                Ok(Json::Bool(true))
            }
            Some(b'f') => {
                self.expect_literal(b"false")?;
                Ok(Json::Bool(false))
            }
            Some(b'"') => self.parse_string().map(Json::Str),
            Some(b'[') => self.parse_array().map(Json::Array),
            Some(b'{') => self.parse_object().map(Json::Object),
            Some(b'-' | b'0'..=b'9') => self.parse_number().map(Json::Number),
            Some(b) => Err(format!(
                "unexpected byte 0x{b:02x} in JSON at byte {}",
                self.pos
            )),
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
            let high = u32::from(first - 0xD800);
            let low = u32::from(second - 0xDC00);
            let scalar = 0x1_0000 + (high << 10) + low;
            char::from_u32(scalar).ok_or_else(|| format!("invalid scalar 0x{scalar:x}"))
        } else if (0xDC00..=0xDFFF).contains(&first) {
            Err(format!("unexpected low surrogate at byte {}", self.pos))
        } else {
            char::from_u32(u32::from(first))
                .ok_or_else(|| format!("invalid code point 0x{first:x}"))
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
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => out.push(self.parse_unicode_escape()?),
                        other => {
                            return Err(format!(
                                "invalid escape \\{} at byte {}",
                                other as char, self.pos
                            ));
                        }
                    }
                    chunk_start = self.pos;
                }
                0x00..=0x1F => {
                    return Err(format!(
                        "unescaped control byte 0x{b:02x} at byte {}",
                        self.pos
                    ));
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
            let frac_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err(format!("missing fraction digits at byte {start}"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == exp_start {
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

fn cases_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../lotaki/docs/spec/cases/dtl")
}

fn list_case_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read cases directory {}: {e}", dir.display()))
        .map(|entry| {
            entry
                .unwrap_or_else(|e| panic!("directory entry error: {e}"))
                .path()
        })
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect();
    files.sort();
    files
}

fn load_case_file(path: &Path) -> BTreeMap<String, Json> {
    let text =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    parse_json(&text)
        .as_object()
        .cloned()
        .unwrap_or_else(|| panic!("{} root must be an object", path.display()))
}

struct ExpectedParseErr<'a> {
    kind: &'a str,
    line: u32,
    column: u32,
    correction: Option<&'a str>,
}

fn expected_parse_error(case: &BTreeMap<String, Json>) -> Option<ExpectedParseErr<'_>> {
    let (outcome, want_stage) = match case.get("rust") {
        Some(Json::Null) | None => match case.get("go") {
            Some(Json::Null) | None => (case.get("lotaki")?, "save"),
            Some(val) => (val, "parse"),
        },
        Some(val) => (val, "parse"),
    };
    let err = outcome.as_object()?.get("error")?.as_object()?;
    if err.get("stage")?.as_str()? != want_stage {
        return None;
    }
    let kind = err.get("kind")?.as_str()?;
    if want_stage == "save" && kind != "syntax" {
        return None;
    }
    let line = err.get("line")?.as_u32()?;
    let column = err.get("column")?.as_u32()?;
    let correction = match err.get("correction") {
        Some(Json::Str(s)) => Some(s.as_str()),
        Some(Json::Null) | None => None,
        Some(other) => panic!("unexpected correction value {other:?}"),
    };
    Some(ExpectedParseErr {
        kind,
        line,
        column,
        correction,
    })
}

fn schema_bool_columns(root: &BTreeMap<String, Json>) -> Vec<&str> {
    root.get("columns")
        .and_then(Json::as_object)
        .map_or_default(|cols| {
            cols.iter()
                .filter_map(|(k, v)| (v.as_str() == Some("bool")).then_some(k.as_str()))
                .collect()
        })
}

fn run_case(
    file_name: &str,
    schema_bools: &[&str],
    case: &BTreeMap<String, Json>,
) -> Result<(), dtl_lang::ParseError> {
    let source = case
        .get("source")
        .and_then(Json::as_str)
        .unwrap_or_else(|| panic!("{file_name}: case missing string 'source'"));
    if case.contains_key("call") {
        return parse_file(source, &ParseLimits::CRATE).map(|_| ());
    }
    if file_name == "leftover.json"
        && let Some(input) = case.get("input").and_then(Json::as_object)
    {
        let bools: Vec<&str> = input
            .iter()
            .filter_map(|(k, v)| matches!(v, Json::Bool(_)).then_some(k.as_str()))
            .collect();
        return parse_expr_with_bools(source, &ParseLimits::CRATE, &bools).map(|_| ());
    }
    if file_name == "schema.json" && !schema_bools.is_empty() {
        return parse_expr_with_bools(source, &ParseLimits::CRATE, schema_bools).map(|_| ());
    }
    parse_expr(source, &ParseLimits::CRATE).map(|_| ())
}

fn check_case(
    file_name: &str,
    schema_bools: &[&str],
    case: &BTreeMap<String, Json>,
    failures: &mut BTreeMap<String, Vec<String>>,
) {
    let name = case
        .get("name")
        .and_then(Json::as_str)
        .unwrap_or("<unnamed>");
    let result = run_case(file_name, schema_bools, case);
    match (expected_parse_error(case), result) {
        (Some(exp), Err(err)) => {
            if err.kind.name() != exp.kind
                || err.pos.line != exp.line
                || err.pos.column != exp.column
                || err.correction.as_deref() != exp.correction
            {
                failures.entry(file_name.to_owned()).or_default().push(format!(
                    "{name}: expected ({}, {}:{}, corr={:?}), got ({}, {}:{}, corr={:?}, msg={:?})",
                    exp.kind,
                    exp.line,
                    exp.column,
                    exp.correction,
                    err.kind.name(),
                    err.pos.line,
                    err.pos.column,
                    err.correction.as_deref(),
                    err.message,
                ));
            }
        }
        (Some(exp), Ok(())) => {
            failures
                .entry(file_name.to_owned())
                .or_default()
                .push(format!(
                    "{name}: expected parse error ({}, {}:{}, corr={:?}), got Ok",
                    exp.kind, exp.line, exp.column, exp.correction
                ));
        }
        (None, Err(err)) => {
            failures
                .entry(file_name.to_owned())
                .or_default()
                .push(format!("{name}: expected Ok, got {err}"));
        }
        (None, Ok(())) => {}
    }
}

fn check_top_functions(
    file_name: &str,
    root: &BTreeMap<String, Json>,
    failures: &mut BTreeMap<String, Vec<String>>,
) -> usize {
    let Some(fns) = root.get("functions").and_then(Json::as_object) else {
        return 0;
    };
    let mut checked = 0;
    for (fn_name, def) in fns {
        if let Some(src) = def
            .as_object()
            .and_then(|obj| obj.get("source"))
            .and_then(Json::as_str)
        {
            checked += 1;
            if let Err(err) = parse_file(src, &ParseLimits::CRATE) {
                failures
                    .entry(file_name.to_owned())
                    .or_default()
                    .push(format!(
                        "top-level function {fn_name}: expected Ok, got {err}"
                    ));
            }
        }
    }
    checked
}

fn check_case_functions(
    file_name: &str,
    case: &BTreeMap<String, Json>,
    failures: &mut BTreeMap<String, Vec<String>>,
) -> usize {
    let Some(fns) = case.get("functions").and_then(Json::as_object) else {
        return 0;
    };
    let case_name = case
        .get("name")
        .and_then(Json::as_str)
        .unwrap_or("<unnamed>");
    let mut checked = 0;
    for (fn_name, val) in fns {
        if let Some(src) = val.as_str() {
            checked += 1;
            if let Err(err) = parse_file(src, &ParseLimits::CRATE) {
                failures
                    .entry(file_name.to_owned())
                    .or_default()
                    .push(format!(
                        "{case_name} helper {fn_name}: expected Ok, got {err}"
                    ));
            }
        }
    }
    checked
}

fn format_failure_summary(failures: &BTreeMap<String, Vec<String>>) -> String {
    let mut total = 0;
    let mut out = String::new();
    for (file, list) in failures {
        total += list.len();
        out.push_str(&format!("\n  {file}: {} failed", list.len()));
        for line in list.iter().take(5) {
            out.push_str(&format!("\n    - {line}"));
        }
        if list.len() > 5 {
            out.push_str(&format!("\n    - ... ({} more)", list.len() - 5));
        }
    }
    format!("{total} spec case failure(s):{out}")
}

#[test]
fn json_helper_decodes_unicode_and_surrogate_pairs() {
    let parsed = parse_json(r#"{"e":"\u00e9","p":"\uD83D\uDE00","n":-1.5e+2,"ok":true,"x":null}"#);
    let obj = parsed.as_object().expect("object");
    assert_eq!(obj.get("e").and_then(Json::as_str), Some("é"));
    assert_eq!(obj.get("p").and_then(Json::as_str), Some("😀"));
    assert_eq!(obj.get("ok"), Some(&Json::Bool(true)));
    assert_eq!(obj.get("x"), Some(&Json::Null));
}

#[test]
fn all_spec_case_files_match_parser() {
    let dir = cases_dir();
    let files = list_case_files(&dir);
    assert_eq!(files.len(), 15, "expected 15 DTL spec case files");

    let mut total_cases = 0usize;
    let mut skipped_rules = 0usize;
    let mut access_cases = 0usize;
    let mut schema_cases = 0usize;
    let mut top_fn_sources = 0usize;
    let mut case_fn_sources = 0usize;
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for path in files {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .expect("utf-8 file name");
        let root = load_case_file(&path);
        let schema_bools = if file_name == "schema.json" {
            schema_bool_columns(&root)
        } else {
            Vec::new()
        };
        top_fn_sources += check_top_functions(file_name, &root, &mut failures);

        if let Some(rules) = root.get("rules").and_then(Json::as_array) {
            assert_eq!(file_name, "access_rules.json");
            skipped_rules += rules.len();
        }

        let cases = root
            .get("cases")
            .and_then(Json::as_array)
            .unwrap_or_else(|| panic!("{file_name}: missing 'cases' array"));
        total_cases += cases.len();
        if file_name == "access_rules.json" {
            access_cases = cases.len();
        } else if file_name == "schema.json" {
            schema_cases = cases.len();
        }

        for entry in cases {
            let case = entry
                .as_object()
                .unwrap_or_else(|| panic!("{file_name}: case must be object"));
            case_fn_sources += check_case_functions(file_name, case, &mut failures);
            check_case(file_name, &schema_bools, case, &mut failures);
        }
    }

    assert_eq!(total_cases, 6_694);
    assert_eq!(skipped_rules, 49);
    assert_eq!(total_cases + skipped_rules, 6_743);
    assert_eq!(access_cases, 187);
    assert_eq!(schema_cases, 59);
    assert_eq!(top_fn_sources, 1);
    assert_eq!(case_fn_sources, 10);

    assert!(failures.is_empty(), "{}", format_failure_summary(&failures));
}

#[test]
fn leftover_without_bools_and_standalone_file_errors() {
    let dir = cases_dir();
    let leftover = load_case_file(&dir.join("leftover.json"));
    let cases = leftover
        .get("cases")
        .and_then(Json::as_array)
        .expect("leftover cases");

    let mut checked = 0usize;
    for entry in cases {
        let case = entry.as_object().expect("case object");
        let name = case.get("name").and_then(Json::as_str).expect("name");
        let source = case.get("source").and_then(Json::as_str).expect("source");
        match name {
            "AND" => {
                let err = parse_expr(source, &ParseLimits::CRATE).expect_err("AND fails");
                assert_eq!(err.kind, ParseErrorKind::Syntax);
                assert_eq!((err.pos.line, err.pos.column), (1, 19));
                assert_eq!(err.correction, None);
                checked += 1;
            }
            "OR" => {
                let err = parse_expr(source, &ParseLimits::CRATE).expect_err("OR fails");
                assert_eq!(err.kind, ParseErrorKind::Syntax);
                assert_eq!((err.pos.line, err.pos.column), (1, 3));
                assert_eq!(err.correction, None);
                checked += 1;
            }
            "NOT" => {
                let err = parse_expr(source, &ParseLimits::CRATE).expect_err("NOT fails");
                assert_eq!(err.kind, ParseErrorKind::Syntax);
                assert_eq!((err.pos.line, err.pos.column), (1, 5));
                assert_eq!(err.correction, None);
                checked += 1;
            }
            "And" => {
                let err = parse_expr(source, &ParseLimits::CRATE).expect_err("And fails");
                assert_eq!(err.kind, ParseErrorKind::Syntax);
                assert_eq!((err.pos.line, err.pos.column), (1, 8));
                assert_eq!(err.correction.as_deref(), Some("and"));
                checked += 1;
            }
            "IN" => {
                let err = parse_expr(source, &ParseLimits::CRATE).expect_err("IN fails");
                assert_eq!(err.kind, ParseErrorKind::Syntax);
                assert_eq!((err.pos.line, err.pos.column), (1, 6));
                assert_eq!(err.correction.as_deref(), Some("in"));
                checked += 1;
            }
            "AND in a block" => {
                let err = parse_file(source, &ParseLimits::CRATE).expect_err("AND block fails");
                assert_eq!(err.kind, ParseErrorKind::Syntax);
                assert_eq!((err.pos.line, err.pos.column), (2, 26));
                assert_eq!(err.correction.as_deref(), Some("and"));
                checked += 1;
            }
            _ => {}
        }
    }
    assert_eq!(checked, 6);

    for file_name in ["schema.json", "access_rules.json"] {
        let root = load_case_file(&dir.join(file_name));
        let list = root.get("cases").and_then(Json::as_array).expect("cases");
        let mut errs = Vec::new();
        let mut schema_syntax_checked = 0usize;
        for entry in list {
            let case = entry.as_object().expect("case");
            let name = case.get("name").and_then(Json::as_str).expect("name");
            let source = case.get("source").and_then(Json::as_str).expect("source");
            if file_name == "schema.json" && matches!(name, "leftover text" | "not in") {
                let err = parse_expr(source, &ParseLimits::CRATE)
                    .expect_err("schema syntax case must fail");
                assert_eq!(err.kind, ParseErrorKind::Syntax);
                assert_eq!(err.correction, None, "no bools for {name}");
                schema_syntax_checked += 1;
                continue;
            }
            if let Err(err) = parse_expr(source, &ParseLimits::CRATE) {
                errs.push(format!("{name}: {err}"));
            }
        }
        if file_name == "schema.json" {
            assert_eq!(schema_syntax_checked, 2);
        }
        assert!(
            errs.is_empty(),
            "{file_name}: {} standalone parse failure(s): {:?}",
            errs.len(),
            errs
        );
    }

    let bad = parse_expr("a == ", &ParseLimits::CRATE).expect_err("invalid syntax");
    assert_eq!(bad.kind, ParseErrorKind::Syntax);
}
