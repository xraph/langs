//! Integration tests for `dql-run` RFC 3339 parsing, streaming, walk starts, params, and literals.

// covers: A result too big for memory

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use dql_lang::{ColumnOrigin, DqlError, ErrorKind, Literal, Place, Span};
use dql_run::{
    BoundParams, CheckedRowStream, ColumnSchema, ResolvedWalkStart, Row, RowBatch, RowStream,
    TableSchema, TenantScope, WriteOutcome, literal_to_value, parse_rfc3339,
};
use dtl_lang::{DateTimeValue, DtlType, Value, format_datetime};

fn tenant(id: &str) -> TenantScope {
    TenantScope::new(id).unwrap()
}

fn assert_bad_time(err: &DqlError, expected_place: &Place, canary: &str) {
    assert_eq!(err.kind, ErrorKind::BadTime);
    assert_eq!(err.kind.code(), "LK152");
    assert_eq!(err.at.as_ref(), Some(expected_place));
    assert_eq!(err.step, None);
    assert_eq!(err.step_id, None);
    assert_eq!(err.row, None);
    assert_eq!(err.dtl, None);
    assert_ne!(err.message, "");
    if !canary.is_empty() {
        assert!(!err.message.contains(canary));
        assert!(!err.to_string().contains(canary));
        assert!(!format!("{err:?}").contains(canary));
    }
}

fn assert_static_error(err: &DqlError, expected_kind: ErrorKind, secrets: &[&str]) {
    assert_eq!(err.kind, expected_kind);
    assert_eq!(err.kind.code(), expected_kind.code());
    assert_eq!(err.at, None);
    assert_eq!(err.step, None);
    assert_eq!(err.step_id, None);
    assert_eq!(err.row, None);
    assert_eq!(err.dtl, None);
    assert_ne!(err.message, "");
    let display = err.to_string();
    let debug = format!("{err:?}");
    for secret in secrets {
        assert!(!err.message.contains(secret), "message leaked {secret}");
        assert!(!display.contains(secret), "Display leaked {secret}");
        assert!(!debug.contains(secret), "Debug leaked {secret}");
    }
}

fn test_span() -> Span {
    Span {
        line: 3,
        column: 7,
        length: 20,
        offset: 41,
    }
}

fn sample_batch(scope: TenantScope, col_name: &str, rows: Vec<Row>) -> RowBatch {
    RowBatch {
        tenant: scope,
        columns: vec![ColumnSchema {
            name: String::from(col_name),
            ty: Some(DtlType::Int),
            origin: ColumnOrigin::Raw,
        }],
        rows,
    }
}

struct MockState {
    calls: usize,
    events: Vec<&'static str>,
}

enum ScriptItem {
    Batch {
        batch: RowBatch,
        flip_cancel: Option<Arc<AtomicBool>>,
    },
    Eof,
    Err(DqlError),
}

struct ScriptedStream {
    state: Arc<Mutex<MockState>>,
    dropped: Arc<AtomicBool>,
    script: Vec<ScriptItem>,
}

impl ScriptedStream {
    fn new(
        state: Arc<Mutex<MockState>>,
        dropped: Arc<AtomicBool>,
        script: Vec<ScriptItem>,
    ) -> Self {
        Self {
            state,
            dropped,
            script,
        }
    }
}

impl RowStream for ScriptedStream {
    fn next_batch(&mut self) -> Result<Option<RowBatch>, DqlError> {
        {
            let mut st = self.state.lock().unwrap();
            st.calls += 1;
            st.events.push("inner");
        }
        if self.script.is_empty() {
            Ok(None)
        } else {
            match self.script.remove(0) {
                ScriptItem::Batch { batch, flip_cancel } => {
                    if let Some(flag) = flip_cancel {
                        flag.store(true, Ordering::SeqCst);
                    }
                    Ok(Some(batch))
                }
                ScriptItem::Eof => Ok(None),
                ScriptItem::Err(err) => Err(err),
            }
        }
    }
}

impl Drop for ScriptedStream {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

struct PagedStream {
    scope: TenantScope,
    remaining_batches: usize,
    rows_per_batch: usize,
    calls: Arc<AtomicUsize>,
    live_rows: Arc<AtomicUsize>,
    peak_live_rows: Arc<AtomicUsize>,
    dropped: Arc<AtomicBool>,
}

impl RowStream for PagedStream {
    fn next_batch(&mut self) -> Result<Option<RowBatch>, DqlError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.remaining_batches == 0 {
            return Ok(None);
        }
        let batch_index = 150 - self.remaining_batches;
        self.remaining_batches -= 1;
        let mut rows = Vec::with_capacity(self.rows_per_batch);
        for row_idx in 0..self.rows_per_batch {
            let id = i64::try_from(batch_index * self.rows_per_batch + row_idx).unwrap();
            rows.push(vec![Value::Int(id)]);
            let live = self.live_rows.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = self.peak_live_rows.fetch_max(live, Ordering::SeqCst);
        }
        Ok(Some(sample_batch(self.scope.clone(), "id", rows)))
    }
}

impl Drop for PagedStream {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

#[test]
fn parse_rfc3339_preserves_place_and_redacts_canary() {
    let canary = "2026-13-01T00:00:00Z-SECRET";
    let text_place = Place::Text(test_span());
    let err_text = parse_rfc3339(canary, text_place.clone()).unwrap_err();
    assert_bad_time(&err_text, &text_place, canary);

    let ptr_place = Place::Pointer(String::from("/steps/0/at"));
    let err_ptr = parse_rfc3339(canary, ptr_place.clone()).unwrap_err();
    assert_bad_time(&err_ptr, &ptr_place, canary);
}

fn dt(epoch_secs: i64, nanos: u32, offset_secs: i32, utc: bool) -> DateTimeValue {
    DateTimeValue {
        epoch_secs,
        nanos,
        offset_secs,
        zone: utc.then(|| Arc::from("UTC")),
    }
}

#[test]
fn parse_rfc3339_separators_and_offsets() {
    let place = Place::Text(test_span());
    let cases = [
        ("1970-01-01T00:00:00Z", dt(0, 0, 0, true)),
        ("1970-01-01t00:00:00z", dt(0, 0, 0, true)),
        ("1969-12-31T23:59:59Z", dt(-1, 0, 0, true)),
        ("2026-01-01T00:00:00+00:00", dt(1_767_225_600, 0, 0, false)),
        ("2026-01-01T00:00:00-00:00", dt(1_767_225_600, 0, 0, false)),
        (
            "2026-01-01T00:00:00+02:00",
            dt(1_767_218_400, 0, 7_200, false),
        ),
        ("2025-12-31T22:00:00Z", dt(1_767_218_400, 0, 0, true)),
        (
            "2026-01-01T00:00:00-05:30",
            dt(1_767_245_400, 0, -19_800, false),
        ),
        (
            "2026-01-01T12:00:00+23:59",
            dt(1_767_182_460, 0, 86_340, false),
        ),
        (
            "2026-01-01T12:00:00-23:59",
            dt(1_767_355_140, 0, -86_340, false),
        ),
    ];

    for (input, expected) in cases {
        let actual = parse_rfc3339(input, place.clone()).unwrap();
        assert_eq!(actual, expected, "mismatch for {input}");
    }

    let plus_two = parse_rfc3339("2026-01-01T00:00:00+02:00", place.clone()).unwrap();
    let utc_match = parse_rfc3339("2025-12-31T22:00:00Z", place).unwrap();
    assert_eq!(plus_two.epoch_secs, utc_match.epoch_secs);
}

#[test]
fn parse_rfc3339_fractions() {
    let place = Place::Text(test_span());
    let utc = Some(Arc::from("UTC"));

    let neg_frac = parse_rfc3339("1969-12-31T23:59:59.5-01:00", place.clone()).unwrap();
    assert_eq!(
        neg_frac,
        DateTimeValue {
            epoch_secs: 3_599,
            nanos: 500_000_000,
            offset_secs: -3_600,
            zone: None,
        }
    );

    let frac_samples = [
        ("1", 100_000_000_u32),
        ("12", 120_000_000),
        ("123", 123_000_000),
        ("1234", 123_400_000),
        ("12345", 123_450_000),
        ("123456", 123_456_000),
        ("1234567", 123_456_700),
        ("12345678", 123_456_780),
        ("000000001", 1),
        ("123456789", 123_456_789),
    ];
    for (digits, expected_nanos) in frac_samples {
        let input = format!("2026-01-01T00:00:00.{digits}Z");
        let dt = parse_rfc3339(&input, place.clone()).unwrap();
        assert_eq!(
            dt,
            DateTimeValue {
                epoch_secs: 1_767_225_600,
                nanos: expected_nanos,
                offset_secs: 0,
                zone: utc.clone(),
            },
            "fraction {digits}"
        );
    }
}

#[test]
fn parse_rfc3339_leap_years_and_month_lengths() {
    let place = Place::Text(test_span());
    for ok in [
        "1600-02-29T00:00:00Z",
        "2000-02-29T00:00:00Z",
        "2024-02-29T00:00:00Z",
    ] {
        assert!(
            parse_rfc3339(ok, place.clone()).is_ok(),
            "expected ok: {ok}"
        );
    }
    for bad in [
        "1900-02-29T00:00:00Z",
        "2025-02-29T00:00:00Z",
        "2100-02-29T00:00:00Z",
        "2024-02-30T00:00:00Z",
    ] {
        let err = parse_rfc3339(bad, place.clone()).unwrap_err();
        assert_bad_time(&err, &place, bad);
    }

    let month_days = [31_u32, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    for (idx, &max_day) in month_days.iter().enumerate() {
        let month = idx + 1;
        let ok_first = format!("2025-{month:02}-01T00:00:00Z");
        let ok_last = format!("2025-{month:02}-{max_day:02}T23:59:59Z");
        let bad_zero = format!("2025-{month:02}-00T00:00:00Z");
        let bad_over = format!("2025-{month:02}-{:02}T00:00:00Z", max_day + 1);
        assert!(parse_rfc3339(&ok_first, place.clone()).is_ok());
        assert!(parse_rfc3339(&ok_last, place.clone()).is_ok());
        assert_bad_time(
            &parse_rfc3339(&bad_zero, place.clone()).unwrap_err(),
            &place,
            &bad_zero,
        );
        assert_bad_time(
            &parse_rfc3339(&bad_over, place.clone()).unwrap_err(),
            &place,
            &bad_over,
        );
    }

    let feb28 = parse_rfc3339("2024-02-28T00:00:00Z", place.clone()).unwrap();
    let feb29 = parse_rfc3339("2024-02-29T00:00:00Z", place.clone()).unwrap();
    let mar01 = parse_rfc3339("2024-03-01T00:00:00Z", place.clone()).unwrap();
    assert_eq!(feb29.epoch_secs - feb28.epoch_secs, 86_400);
    assert_eq!(mar01.epoch_secs - feb29.epoch_secs, 86_400);
}

#[test]
fn parse_rfc3339_year_boundaries_and_format_round_trip() {
    let place = Place::Text(test_span());
    let min_dt = parse_rfc3339("0001-01-01T00:00:00Z", place.clone()).unwrap();
    assert_eq!(min_dt.epoch_secs, -62_135_596_800);
    let min_minus = parse_rfc3339("0001-01-01T00:00:00-00:01", place.clone()).unwrap();
    assert_eq!(min_minus.epoch_secs, -62_135_596_740);
    let min_plus5 = parse_rfc3339("0001-01-01T05:00:00+05:00", place.clone()).unwrap();
    assert_eq!(min_plus5.epoch_secs, -62_135_596_800);
    assert!(parse_rfc3339("0001-01-01T00:00:00.000000001Z", place.clone()).is_ok());

    let max_dt = parse_rfc3339("9999-12-31T23:59:59Z", place.clone()).unwrap();
    assert_eq!(max_dt.epoch_secs, 253_402_300_799);
    let max_plus = parse_rfc3339("9999-12-31T23:59:59+00:01", place.clone()).unwrap();
    assert_eq!(max_plus.epoch_secs, 253_402_300_739);
    let max_minus5 = parse_rfc3339("9999-12-31T18:59:59-05:00", place.clone()).unwrap();
    assert_eq!(max_minus5.epoch_secs, 253_402_300_799);
    assert!(parse_rfc3339("9999-12-31T23:59:59.999999999Z", place.clone()).is_ok());

    for bad in [
        "0001-01-01T00:00:00+00:01",
        "0001-01-01T04:59:59+05:00",
        "0000-12-31T23:59:59-05:00",
        "9999-12-31T23:59:59-00:01",
        "9999-12-31T19:00:00-05:00",
        "10000-01-01T00:00:00Z",
    ] {
        assert_bad_time(&parse_rfc3339(bad, place.clone()).unwrap_err(), &place, bad);
    }

    let round_trips = [
        ("2026-01-01T00:00:00Z", "2026-01-01 00:00:00 +0000 UTC"),
        (
            "2026-01-01T00:00:00+00:00",
            "2026-01-01 00:00:00 +0000 +0000",
        ),
        (
            "2026-01-01T00:00:00-00:00",
            "2026-01-01 00:00:00 +0000 +0000",
        ),
        (
            "2026-01-01T00:00:00+02:00",
            "2026-01-01 00:00:00 +0200 +0200",
        ),
        (
            "2026-01-01T00:00:00-05:30",
            "2026-01-01 00:00:00 -0530 -0530",
        ),
        (
            "0001-01-01T00:00:00.000000001Z",
            "0001-01-01 00:00:00.000000001 +0000 UTC",
        ),
        (
            "9999-12-31T23:59:59.999999999Z",
            "9999-12-31 23:59:59.999999999 +0000 UTC",
        ),
        (
            "0001-01-01T00:00:00-00:01",
            "0001-01-01 00:00:00 -0001 -0001",
        ),
        (
            "9999-12-31T23:59:59+00:01",
            "9999-12-31 23:59:59 +0001 +0001",
        ),
    ];
    for (input, expected_fmt) in round_trips {
        let dt = parse_rfc3339(input, place.clone()).unwrap();
        assert_eq!(format_datetime(&dt, 128).unwrap(), expected_fmt);
    }
}

#[test]
fn parse_rfc3339_rejects_invalid_formats() {
    let place = Place::Pointer(String::from("/at"));
    let invalids = [
        "",
        "2026-01-01 00:00:00Z",
        "2026-01-01",
        "2026/01/01T00:00:00Z",
        "2026/01-01T00:00:00Z",
        "2026-01/01T00:00:00Z",
        "2026-01-01T00-00:00Z",
        "2026-01-01T00:00-00Z",
        "٢٠٢٦-01-01T00:00:00Z",
        "2026-٠١-01T00:00:00Z",
        "2026-01-٠١T00:00:00Z",
        "2026-01-01T٠٠:00:00Z",
        "2026-01-01T00:٠٠:00Z",
        "2026-01-01T00:00:٠٠Z",
        "2026-01-01T00:00:00+٠١:00",
        "2026-01-01T00:00:00+01:٠٠",
        "2026-01-01T00:00:00.١Z",
        "2026-1-01T00:00:00Z",
        "2026-01-1T00:00:00Z",
        "2026-01-01T0:00:00Z",
        "2026-01-01T00:0:00Z",
        "2026-01-01T00:00:0Z",
        "2026-00-01T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-01-01T24:00:00Z",
        "2026-01-01T00:60:00Z",
        "2026-01-01T00:00:60Z",
        "2026-01-01T23:59:60Z",
        "2026-01-01T00:00:00.Z",
        "2026-01-01T00:00:00.123",
        "2026-01-01T00:00:00.1234567890Z",
        "2026-01-01T00:00:00",
        "2026-01-01T00:00:00+24:00",
        "2026-01-01T00:00:00-24:00",
        "2026-01-01T00:00:00+00:60",
        "2026-01-01T00:00:00-00:60",
        "2026-01-01T00:00:00+0100",
        "2026-01-01T00:00:00+01",
        "2026-01-01T00:00:00z+00:00",
        "2026-01-01T00:00:00~00:00",
        "2026-01-01T00:00:00×00:00",
        "2026-01-01T00:00:00=00:00",
        "2026-01-01T00:00:00Z-extra",
        " 2026-01-01T00:00:00Z",
        "2026-01-01T00:00:00Z ",
        "2026-01-01T00:00:00Z\n",
        "-001-01-01T00:00:00Z",
        "+2026-01-01T00:00:00Z",
        "2026-01-01T00:00:00+02:00:00",
        "東京",
    ];
    for raw in invalids {
        let err = parse_rfc3339(raw, place.clone()).unwrap_err();
        assert_bad_time(&err, &place, raw);
    }
}

#[test]
fn schema_batch_and_write_outcome_basics() {
    let col_raw = ColumnSchema {
        name: String::from("id"),
        ty: Some(DtlType::Int),
        origin: ColumnOrigin::Raw,
    };
    let col_comp = ColumnSchema {
        name: String::from("score"),
        ty: None,
        origin: ColumnOrigin::Computed,
    };
    let col_agg = ColumnSchema {
        name: String::from("total"),
        ty: Some(DtlType::Float),
        origin: ColumnOrigin::Aggregate,
    };
    let schema = TableSchema {
        columns: vec![col_raw.clone(), col_comp, col_agg],
    };
    assert_eq!(schema.clone(), schema);
    assert_ne!(format!("{schema:?}"), "");

    let batch = RowBatch {
        tenant: tenant("acme"),
        columns: vec![col_raw],
        rows: vec![vec![Value::Int(1)]],
    };
    let batch_clone = batch.clone();
    assert_eq!(batch_clone.rows.len(), 1);
    assert_ne!(format!("{batch:?}"), "");

    let out = WriteOutcome { changed: 42 };
    let out_copy = out;
    assert_eq!(out, out_copy);
    assert_eq!(out.changed, 42);
    assert_ne!(format!("{out:?}"), "");
}

#[test]
fn checked_row_stream_streams_150k_rows_without_buffering() {
    let expected = tenant("stream-acme");
    let calls = Arc::new(AtomicUsize::new(0));
    let live_rows = Arc::new(AtomicUsize::new(0));
    let peak_live_rows = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicBool::new(false));
    let cancel_calls = AtomicUsize::new(0);
    let cancel = || {
        cancel_calls.fetch_add(1, Ordering::SeqCst);
        false
    };

    let inner = PagedStream {
        scope: expected.clone(),
        remaining_batches: 150,
        rows_per_batch: 1_000,
        calls: Arc::clone(&calls),
        live_rows: Arc::clone(&live_rows),
        peak_live_rows: Arc::clone(&peak_live_rows),
        dropped: Arc::clone(&dropped),
    };
    let mut stream = CheckedRowStream::new(Box::new(inner), expected.clone(), Some(&cancel));

    let mut total_rows = 0_usize;
    let mut batches = 0_usize;
    while let Some(batch) = stream.next_batch().unwrap() {
        assert_eq!(batch.tenant, expected);
        let count = batch.rows.len();
        total_rows += count;
        batches += 1;
        drop(batch);
        live_rows.fetch_sub(count, Ordering::SeqCst);
    }

    assert_eq!(batches, 150);
    assert_eq!(total_rows, 150_000);
    assert!(peak_live_rows.load(Ordering::SeqCst) <= 1_000);
    assert_eq!(calls.load(Ordering::SeqCst), 151);
    assert_eq!(cancel_calls.load(Ordering::SeqCst), 301);
    assert!(dropped.load(Ordering::SeqCst));

    assert!(stream.next_batch().unwrap().is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 151);
    assert_eq!(cancel_calls.load(Ordering::SeqCst), 301);
}

#[test]
fn checked_row_stream_pre_fetch_cancel_and_eof_and_inner_error() {
    // Pre-fetch cancel true: inner never called, dropped, fused.
    let state1 = Arc::new(Mutex::new(MockState {
        calls: 0,
        events: Vec::new(),
    }));
    let dropped1 = Arc::new(AtomicBool::new(false));
    let state1_c = Arc::clone(&state1);
    let cancel1 = || {
        state1_c.lock().unwrap().events.push("cancel");
        true
    };
    let mut s1 = CheckedRowStream::new(
        Box::new(ScriptedStream::new(
            Arc::clone(&state1),
            Arc::clone(&dropped1),
            vec![],
        )),
        tenant("acme"),
        Some(&cancel1),
    );
    assert_static_error(
        &s1.next_batch().unwrap_err(),
        ErrorKind::Cancelled,
        &["acme"],
    );
    assert!(dropped1.load(Ordering::SeqCst));
    assert!(s1.next_batch().unwrap().is_none());
    {
        let st = state1.lock().unwrap();
        assert_eq!(st.calls, 0);
        assert_eq!(st.events, vec!["cancel"]);
    }

    // Inner error returned verbatim, post-fetch cancel skipped, dropped, fused.
    let state2 = Arc::new(Mutex::new(MockState {
        calls: 0,
        events: Vec::new(),
    }));
    let dropped2 = Arc::new(AtomicBool::new(false));
    let state2_c = Arc::clone(&state2);
    let cancel2 = || {
        state2_c.lock().unwrap().events.push("cancel");
        false
    };
    let expected_err = DqlError {
        kind: ErrorKind::HostFailed,
        at: None,
        step: Some(2),
        step_id: Some(String::from("scan")),
        row: Some(9),
        message: String::from("backend unavailable"),
        suggestion: None,
        dtl: None,
    };
    let err_clone = expected_err.clone();
    let mut s2 = CheckedRowStream::new(
        Box::new(ScriptedStream::new(
            Arc::clone(&state2),
            Arc::clone(&dropped2),
            vec![ScriptItem::Err(err_clone)],
        )),
        tenant("acme"),
        Some(&cancel2),
    );
    assert_eq!(s2.next_batch().unwrap_err(), expected_err);
    assert!(dropped2.load(Ordering::SeqCst));
    assert!(s2.next_batch().unwrap().is_none());
    {
        let st = state2.lock().unwrap();
        assert_eq!(st.calls, 1);
        assert_eq!(st.events, vec!["cancel", "inner"]);
    }

    // Inner EOF skips post-fetch cancel, drops inner, fuses.
    let state3 = Arc::new(Mutex::new(MockState {
        calls: 0,
        events: Vec::new(),
    }));
    let dropped3 = Arc::new(AtomicBool::new(false));
    let state3_c = Arc::clone(&state3);
    let cancel3 = || {
        state3_c.lock().unwrap().events.push("cancel");
        false
    };
    let mut s3 = CheckedRowStream::new(
        Box::new(ScriptedStream::new(
            Arc::clone(&state3),
            Arc::clone(&dropped3),
            vec![ScriptItem::Eof],
        )),
        tenant("acme"),
        Some(&cancel3),
    );
    assert!(s3.next_batch().unwrap().is_none());
    assert!(dropped3.load(Ordering::SeqCst));
    assert!(s3.next_batch().unwrap().is_none());
    {
        let st = state3.lock().unwrap();
        assert_eq!(st.calls, 1);
        assert_eq!(st.events, vec!["cancel", "inner"]);
    }
}

#[test]
fn checked_row_stream_tenant_mismatch_non_empty_and_empty() {
    let expected = tenant("expected-tenant-secret");
    let wrong = tenant("wrong-tenant-secret");
    let col_canary = "canary-column-secret";

    for rows in [vec![vec![Value::Int(1)]], vec![]] {
        let state = Arc::new(Mutex::new(MockState {
            calls: 0,
            events: Vec::new(),
        }));
        let dropped = Arc::new(AtomicBool::new(false));
        let state_c = Arc::clone(&state);
        let cancel = || {
            state_c.lock().unwrap().events.push("cancel");
            false
        };
        let mut stream = CheckedRowStream::new(
            Box::new(ScriptedStream::new(
                Arc::clone(&state),
                Arc::clone(&dropped),
                vec![ScriptItem::Batch {
                    batch: sample_batch(wrong.clone(), col_canary, rows),
                    flip_cancel: None,
                }],
            )),
            expected.clone(),
            Some(&cancel),
        );
        assert_static_error(
            &stream.next_batch().unwrap_err(),
            ErrorKind::NotAllowed,
            &[expected.as_str(), wrong.as_str(), col_canary],
        );
        assert!(dropped.load(Ordering::SeqCst));
        assert!(stream.next_batch().unwrap().is_none());
        assert_eq!(state.lock().unwrap().events, vec!["cancel", "inner"]);
    }
}

#[test]
fn checked_row_stream_mismatch_checked_before_post_fetch_cancel() {
    let expected = tenant("expected-tenant-secret");
    let wrong = tenant("wrong-tenant-secret");
    let col_canary = "canary-column-secret";

    for rows in [vec![vec![Value::Int(7)]], vec![]] {
        let state = Arc::new(Mutex::new(MockState {
            calls: 0,
            events: Vec::new(),
        }));
        let dropped = Arc::new(AtomicBool::new(false));
        let flag = Arc::new(AtomicBool::new(false));
        let flag_c = Arc::clone(&flag);
        let state_c = Arc::clone(&state);
        let cancel = || {
            state_c.lock().unwrap().events.push("cancel");
            flag_c.load(Ordering::SeqCst)
        };
        let mut stream = CheckedRowStream::new(
            Box::new(ScriptedStream::new(
                Arc::clone(&state),
                Arc::clone(&dropped),
                vec![ScriptItem::Batch {
                    batch: sample_batch(wrong.clone(), col_canary, rows),
                    flip_cancel: Some(Arc::clone(&flag)),
                }],
            )),
            expected.clone(),
            Some(&cancel),
        );
        assert_static_error(
            &stream.next_batch().unwrap_err(),
            ErrorKind::NotAllowed,
            &[expected.as_str(), wrong.as_str(), col_canary],
        );
        assert!(dropped.load(Ordering::SeqCst));
        assert!(stream.next_batch().unwrap().is_none());
        assert_eq!(state.lock().unwrap().events, vec!["cancel", "inner"]);
    }
}

#[test]
fn checked_row_stream_post_fetch_cancel() {
    let expected = tenant("acme-secret");
    let row_canary = "row-value-secret";
    let state1 = Arc::new(Mutex::new(MockState {
        calls: 0,
        events: Vec::new(),
    }));
    let dropped1 = Arc::new(AtomicBool::new(false));
    let flag1 = Arc::new(AtomicBool::new(false));
    let flag1_c = Arc::clone(&flag1);
    let state1_c = Arc::clone(&state1);
    let cancel1 = || {
        state1_c.lock().unwrap().events.push("cancel");
        flag1_c.load(Ordering::SeqCst)
    };
    let mut s1 = CheckedRowStream::new(
        Box::new(ScriptedStream::new(
            Arc::clone(&state1),
            Arc::clone(&dropped1),
            vec![ScriptItem::Batch {
                batch: sample_batch(
                    expected.clone(),
                    "col",
                    vec![vec![Value::String(Arc::from(row_canary))]],
                ),
                flip_cancel: Some(Arc::clone(&flag1)),
            }],
        )),
        expected.clone(),
        Some(&cancel1),
    );
    assert_static_error(
        &s1.next_batch().unwrap_err(),
        ErrorKind::Cancelled,
        &[expected.as_str(), row_canary],
    );
    assert!(dropped1.load(Ordering::SeqCst));
    assert!(s1.next_batch().unwrap().is_none());
    assert_eq!(
        state1.lock().unwrap().events,
        vec!["cancel", "inner", "cancel"]
    );
}

#[test]
fn checked_row_stream_happy_paths() {
    let expected = tenant("acme-secret");
    let state2 = Arc::new(Mutex::new(MockState {
        calls: 0,
        events: Vec::new(),
    }));
    let dropped2 = Arc::new(AtomicBool::new(false));
    let state2_c = Arc::clone(&state2);
    let cancel2 = || {
        state2_c.lock().unwrap().events.push("cancel");
        false
    };
    let mut s2 = CheckedRowStream::new(
        Box::new(ScriptedStream::new(
            Arc::clone(&state2),
            Arc::clone(&dropped2),
            vec![
                ScriptItem::Batch {
                    batch: sample_batch(expected.clone(), "id", vec![vec![Value::Int(42)]]),
                    flip_cancel: None,
                },
                ScriptItem::Eof,
            ],
        )),
        expected.clone(),
        Some(&cancel2),
    );
    let batch = s2.next_batch().unwrap().unwrap();
    assert_eq!(batch.tenant, expected);
    assert_eq!(batch.rows.len(), 1);
    assert!(matches!(batch.rows[0][0], Value::Int(42)));
    assert_eq!(
        state2.lock().unwrap().events,
        vec!["cancel", "inner", "cancel"]
    );
    assert!(s2.next_batch().unwrap().is_none());
    assert!(dropped2.load(Ordering::SeqCst));

    let state3 = Arc::new(Mutex::new(MockState {
        calls: 0,
        events: Vec::new(),
    }));
    let dropped3 = Arc::new(AtomicBool::new(false));
    let mut s3 = CheckedRowStream::new(
        Box::new(ScriptedStream::new(
            Arc::clone(&state3),
            Arc::clone(&dropped3),
            vec![
                ScriptItem::Batch {
                    batch: sample_batch(expected.clone(), "id", vec![vec![Value::Int(7)]]),
                    flip_cancel: None,
                },
                ScriptItem::Eof,
            ],
        )),
        expected.clone(),
        None,
    );
    let batch3 = s3.next_batch().unwrap().unwrap();
    assert_eq!(batch3.tenant, expected);
    assert!(matches!(batch3.rows[0][0], Value::Int(7)));
    assert!(s3.next_batch().unwrap().is_none());
    assert!(dropped3.load(Ordering::SeqCst));
    assert!(s3.next_batch().unwrap().is_none());
    assert_eq!(state3.lock().unwrap().calls, 2);
}

#[test]
fn resolved_walk_start_accessors_clone_and_redacted_debug() {
    let canary = "CANARY-WALK-ID-99";
    let start = ResolvedWalkStart::new(
        "orders",
        vec![Value::String(Arc::from(canary)), Value::Int(47)],
    );
    assert_eq!(start.table(), "orders");
    assert_eq!(start.ids().len(), 2);

    let cloned = start.clone();
    assert_eq!(cloned.table(), "orders");
    assert_eq!(cloned.ids().len(), 2);
    assert!(matches!(cloned.ids()[1], Value::Int(47)));

    let debug_text = format!("{start:?}");
    assert!(debug_text.contains("orders"), "debug: {debug_text}");
    assert!(debug_text.contains('2'), "debug: {debug_text}");
    assert!(!debug_text.contains(canary), "debug leaked canary ID");
    assert!(!debug_text.contains("47"), "debug leaked integer ID");
}

#[test]
fn bound_params_default_empty_from_map_get_iter_and_traits() {
    let def = BoundParams::default();
    assert_eq!(def.iter().count(), 0);
    assert!(def.get("k").is_none());

    let empty = BoundParams::empty();
    assert_eq!(empty.iter().count(), 0);

    let mut map = BTreeMap::new();
    map.insert(String::from("z"), Value::Int(3));
    map.insert(String::from("a"), Value::Bool(true));
    map.insert(String::from("$k"), Value::Int(99));
    map.insert(String::from("m"), Value::String(Arc::from("mid")));
    map.insert(String::from("plain"), Value::Int(5));

    let params = BoundParams::from_map(map);
    assert!(matches!(params.get("a"), Some(Value::Bool(true))));
    assert!(matches!(params.get("z"), Some(Value::Int(3))));
    assert!(matches!(params.get("plain"), Some(Value::Int(5))));
    assert!(params.get("missing").is_none());
    assert!(params.get("k").is_none());
    assert!(params.get("$plain").is_none());

    let keys: Vec<&str> = params.iter().map(|(k, _)| k).collect();
    assert_eq!(keys, vec!["$k", "a", "m", "plain", "z"]);

    let cloned = params.clone();
    assert_eq!(cloned.iter().count(), 5);
    assert_ne!(format!("{params:?}"), "");
}

#[test]
fn literal_to_value_converts_all_variants_exactly() {
    assert!(matches!(literal_to_value(&Literal::Null), Value::Null));
    assert!(matches!(
        literal_to_value(&Literal::Bool(true)),
        Value::Bool(true)
    ));
    assert!(matches!(
        literal_to_value(&Literal::Bool(false)),
        Value::Bool(false)
    ));

    for n in [i64::MIN, -1, 0, 1, (1_i64 << 53) + 1, i64::MAX] {
        match literal_to_value(&Literal::Int(n)) {
            Value::Int(actual) => assert_eq!(actual, n),
            other => panic!(
                "expected Value::Int({n}), got {}",
                other.type_name().unwrap_or("unknown")
            ),
        }
    }

    for f in [
        1.5_f64,
        -0.0_f64,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        match literal_to_value(&Literal::Float(f)) {
            Value::Float(actual) => assert_eq!(actual.to_bits(), f.to_bits()),
            other => panic!(
                "expected Value::Float({f}), got {}",
                other.type_name().unwrap_or("unknown")
            ),
        }
    }

    match &literal_to_value(&Literal::Text(String::from("hello 東京"))) {
        Value::String(s) => assert_eq!(s.as_ref(), "hello 東京"),
        _ => panic!("expected Value::String"),
    }

    match &literal_to_value(&Literal::List(vec![Literal::Int(1), Literal::Null])) {
        Value::Array(items) => {
            assert_eq!(items.len(), 2);
            assert!(matches!(items[0], Value::Int(1)));
            assert!(matches!(items[1], Value::Null));
        }
        _ => panic!("expected Value::Array"),
    }

    let mut obj = BTreeMap::new();
    obj.insert(String::from("b"), Literal::Bool(true));
    obj.insert(String::from("a"), Literal::Int((1_i64 << 53) + 1));
    match &literal_to_value(&Literal::Object(obj)) {
        Value::Object(map) => {
            let keys: Vec<&str> = map.keys().map(AsRef::as_ref).collect();
            assert_eq!(keys, vec!["a", "b"]);
            assert!(matches!(map.get("a"), Some(Value::Int(n)) if *n == (1_i64 << 53) + 1));
            assert!(matches!(map.get("b"), Some(Value::Bool(true))));
        }
        _ => panic!("expected Value::Object"),
    }
}

fn drain_literal_iteratively(mut root: Literal) {
    let mut stack = Vec::new();
    loop {
        match root {
            Literal::List(mut items) => stack.append(&mut items),
            Literal::Object(map) => {
                for (_, v) in map {
                    stack.push(v);
                }
            }
            Literal::Null
            | Literal::Bool(_)
            | Literal::Int(_)
            | Literal::Float(_)
            | Literal::Text(_) => {}
        }
        let Some(next) = stack.pop() else {
            break;
        };
        root = next;
    }
}

#[test]
fn literal_to_value_is_stack_safe_on_one_mib_thread() {
    const DEPTH: usize = 2_000;

    let outer = thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            let mut cur = Literal::Int(i64::MAX);
            for level in 0..DEPTH {
                if level % 2 == 0 {
                    cur = Literal::List(vec![cur]);
                } else {
                    let mut map = BTreeMap::new();
                    map.insert(String::from("k"), cur);
                    cur = Literal::Object(map);
                }
            }
            let shared = Arc::new(cur);
            let worker_in = Arc::clone(&shared);

            let worker = thread::Builder::new()
                .stack_size(1024 * 1024)
                .spawn(move || {
                    let value = literal_to_value(&worker_in);
                    let mut depth = 0_usize;
                    let mut node = &value;
                    loop {
                        match node {
                            Value::Array(items) => {
                                assert_eq!(items.len(), 1);
                                node = &items[0];
                                depth += 1;
                            }
                            Value::Object(map) => {
                                assert_eq!(map.len(), 1);
                                node = map.get("k").unwrap();
                                depth += 1;
                            }
                            Value::Int(n) => {
                                assert_eq!(*n, i64::MAX);
                                break;
                            }
                            other => panic!(
                                "unexpected node at depth {depth}: {}",
                                other.type_name().unwrap_or("unknown")
                            ),
                        }
                    }
                    assert_eq!(depth, DEPTH);
                    drop(value);
                })
                .unwrap();

            worker.join().unwrap();
            if let Ok(owned) = Arc::try_unwrap(shared) {
                drain_literal_iteratively(owned);
            }
        })
        .unwrap();

    outer.join().unwrap();
}
