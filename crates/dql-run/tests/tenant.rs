//! Integration tests for `dql-run` tenant scope validation and character guards.

// covers: Keeping a query inside a tenant, and refusing one with no scope
// covers: No tenant given

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use dql_lang::{DqlError, ErrorKind};
use dql_run::{
    CancelFn, MAX_TENANT_ID_BYTES, TenantScope, has_forbidden_id_char, is_blank_or_invisible,
    is_invisible_or_control, require_scope, require_tenant,
};

const EXTRA_FORBIDDEN_RANGES: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x034F, 0x034F),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    (0x115F, 0x1160),
    (0x17B4, 0x17B5),
    (0x180B, 0x180F),
    (0x200B, 0x200F),
    (0x2028, 0x202F),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0x2800, 0x2800),
    (0x3164, 0x3164),
    (0xFE00, 0xFE0F),
    (0xFEFF, 0xFEFF),
    (0xFFA0, 0xFFA0),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x13441, 0x13442),
    (0x16FE4, 0x16FE4),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
    (0xE0100, 0xE01EF),
];

const CONTROL_RANGES: &[(u32, u32)] = &[(0x0000, 0x001F), (0x007F, 0x009F)];

fn assert_tenant_rejected(err: &DqlError, canary: Option<&str>) {
    assert_eq!(err.kind, ErrorKind::NotAllowed);
    assert_eq!(err.kind.code(), "LK172");
    assert_eq!(err.at, None);
    assert_eq!(err.step, None);
    assert_eq!(err.step_id, None);
    assert_eq!(err.row, None);
    assert_eq!(err.dtl, None);
    assert_ne!(err.message, "");
    if let Some(secret) = canary {
        assert!(
            !err.message.contains(secret),
            "error message leaked rejected tenant canary"
        );
        assert!(
            !err.to_string().contains(secret),
            "Display leaked rejected tenant canary"
        );
        assert!(
            !format!("{err:?}").contains(secret),
            "Debug leaked rejected tenant canary"
        );
        if let Some(suggestion) = err.suggestion.as_deref() {
            assert!(
                !suggestion.contains(secret),
                "suggestion leaked rejected tenant canary"
            );
        }
    }
}

fn is_in_ranges(code: u32, ranges: &[(u32, u32)]) -> bool {
    ranges
        .iter()
        .any(|&(start, end)| (start..=end).contains(&code))
}

#[test]
fn max_tenant_id_bytes_constant() {
    assert_eq!(MAX_TENANT_ID_BYTES, 256);
}

#[test]
fn valid_tenant_ids_and_non_nfc_preservation() {
    let cases = [
        "a",
        "acme",
        "tenant-0123456789",
        "acme corp",
        "tenant/a:1",
        "café",
        "東京",
        "e\u{0301}",
        "\u{00e9}",
    ];
    for id in cases {
        let scope = TenantScope::new(id).unwrap();
        assert_eq!(scope.as_str(), id);
    }

    let exact_ascii = "x".repeat(MAX_TENANT_ID_BYTES);
    let scope_ascii = TenantScope::new(&exact_ascii).unwrap();
    assert_eq!(scope_ascii.as_str().len(), 256);
    assert_eq!(scope_ascii.as_str(), exact_ascii);

    // 128 two-byte characters = 256 UTF-8 bytes.
    let exact_utf8 = "é".repeat(MAX_TENANT_ID_BYTES / 2);
    assert_eq!(exact_utf8.len(), 256);
    let scope_utf8 = TenantScope::new(&exact_utf8).unwrap();
    assert_eq!(scope_utf8.as_str(), exact_utf8);

    // 85 three-byte characters (255 bytes) + 1 ASCII byte = 256 UTF-8 bytes.
    let mut mixed_256 = "東".repeat(85);
    mixed_256.push('a');
    assert_eq!(mixed_256.len(), 256);
    let scope_mixed = TenantScope::new(&mixed_256).unwrap();
    assert_eq!(scope_mixed.as_str(), mixed_256);

    let decomposed = TenantScope::new("e\u{0301}").unwrap();
    let composed = TenantScope::new("\u{00e9}").unwrap();
    assert_eq!(decomposed.as_str(), "e\u{0301}");
    assert_eq!(composed.as_str(), "\u{00e9}");
    assert_ne!(decomposed, composed);
}

#[test]
fn tenant_scope_traits_and_redacted_debug() {
    let canary = "secret-tenant-canary-987";
    let scope = TenantScope::new(canary).unwrap();
    let cloned = scope.clone();
    let other = TenantScope::new("other-tenant").unwrap();

    assert_eq!(scope, cloned);
    assert_ne!(scope, other);

    let mut set = HashSet::new();
    assert!(set.insert(scope.clone()));
    assert!(!set.insert(cloned));
    assert!(set.insert(other));
    assert_eq!(set.len(), 2);

    let debug_text = format!("{scope:?}");
    assert_eq!(debug_text, "TenantScope(<redacted>)");
    assert!(!debug_text.contains(canary));
}

#[test]
fn require_tenant_and_require_scope() {
    let from_str = require_tenant(Some("acme")).unwrap();
    assert_eq!(from_str.as_str(), "acme");

    let err_none_str = require_tenant(None).unwrap_err();
    assert_tenant_rejected(&err_none_str, None);

    let canary = "req-secret-canary";
    let err_bad_str = require_tenant(Some(&format!(" {canary}"))).unwrap_err();
    assert_tenant_rejected(&err_bad_str, Some(canary));

    let from_scope = require_scope(Some(from_str.clone())).unwrap();
    assert_eq!(from_scope, from_str);

    let err_none_scope = require_scope(None).unwrap_err();
    assert_tenant_rejected(&err_none_scope, None);
}

#[test]
fn rejects_blank_whitespace_edge_and_overlong_ids() {
    let blank_cases = [
        "", " ", "   ", "\t\n\r", "\u{00a0}", "\u{2000}", "\u{3000}", "\u{0085}",
    ];
    for raw in blank_cases {
        let err = TenantScope::new(raw).unwrap_err();
        assert_tenant_rejected(&err, None);
    }

    let canary = "edge-canary-42";
    let edge_cases = [
        format!(" {canary}"),
        format!("{canary} "),
        format!("\u{00a0}{canary}"),
        format!("{canary}\u{3000}"),
        format!("\t{canary}"),
        format!("{canary}\n"),
        format!("\u{2000}{canary}"),
        format!("{canary}\r"),
    ];
    for raw in &edge_cases {
        let err = TenantScope::new(raw).unwrap_err();
        assert_tenant_rejected(&err, Some(canary));
    }

    let overlong_ascii = format!("{}Z", "a".repeat(MAX_TENANT_ID_BYTES));
    assert_eq!(overlong_ascii.len(), 257);
    assert_tenant_rejected(
        &TenantScope::new(&overlong_ascii).unwrap_err(),
        Some(&overlong_ascii),
    );

    let overlong_utf8 = "é".repeat((MAX_TENANT_ID_BYTES / 2) + 1);
    assert_eq!(overlong_utf8.len(), 258);
    assert_tenant_rejected(
        &TenantScope::new(&overlong_utf8).unwrap_err(),
        Some(&overlong_utf8),
    );
}

#[test]
fn rejects_all_cc_control_characters() {
    let mut count = 0usize;
    for &(start, end) in CONTROL_RANGES {
        for code in start..=end {
            let ch = char::from_u32(code).unwrap();
            assert!(ch.is_control(), "expected U+{code:04X} to be Cc control");
            assert!(
                is_invisible_or_control(ch),
                "expected U+{code:04X} to be flagged by is_invisible_or_control"
            );

            let alone = ch.to_string();
            assert_tenant_rejected(&TenantScope::new(&alone).unwrap_err(), None);

            let embedded = format!("canary987{ch}tail");
            assert!(
                has_forbidden_id_char(&embedded),
                "expected has_forbidden_id_char for U+{code:04X}"
            );
            assert_tenant_rejected(&TenantScope::new(&embedded).unwrap_err(), Some("canary987"));
            count += 1;
        }
    }
    assert_eq!(count, 65);
    assert!(is_invisible_or_control('\u{0085}'));
    assert!(is_invisible_or_control('\u{009B}'));
}

#[test]
fn rejects_all_444_extra_forbidden_unicode_code_points() {
    let mut count = 0usize;
    for &(start, end) in EXTRA_FORBIDDEN_RANGES {
        for code in start..=end {
            let ch = char::from_u32(code).unwrap();
            assert!(
                !ch.is_control(),
                "expected U+{code:04X} to be outside char::is_control()"
            );
            assert!(
                is_invisible_or_control(ch),
                "expected U+{code:04X} to be flagged by is_invisible_or_control"
            );

            let alone = ch.to_string();
            assert_tenant_rejected(&TenantScope::new(&alone).unwrap_err(), None);

            let embedded = format!("canary987{ch}tail");
            assert!(
                has_forbidden_id_char(&embedded),
                "expected has_forbidden_id_char for U+{code:04X}"
            );
            assert_tenant_rejected(&TenantScope::new(&embedded).unwrap_err(), Some("canary987"));
            count += 1;
        }
    }
    assert_eq!(count, 444);
}

#[test]
fn range_neighbors_are_not_invisible_or_control() {
    for ranges in [CONTROL_RANGES, EXTRA_FORBIDDEN_RANGES] {
        for &(start, end) in ranges {
            let neighbors = [start.checked_sub(1), end.checked_add(1)];
            for code in neighbors.into_iter().flatten() {
                let Some(ch) = char::from_u32(code) else {
                    continue;
                };
                if is_in_ranges(code, CONTROL_RANGES) || is_in_ranges(code, EXTRA_FORBIDDEN_RANGES)
                {
                    continue;
                }
                assert!(
                    !is_invisible_or_control(ch),
                    "neighbor U+{code:04X} must not be forbidden"
                );
                let embedded = format!("a{ch}b");
                assert!(
                    !has_forbidden_id_char(&embedded),
                    "neighbor U+{code:04X} must not trigger has_forbidden_id_char"
                );
                let scope = TenantScope::new(&embedded).unwrap();
                assert_eq!(scope.as_str(), embedded);
            }
        }
    }

    for explicit in [
        '\u{0020}',
        '\u{00A0}',
        '\u{13440}',
        '\u{E0000}',
        '\u{E0002}',
        '\u{E001F}',
        '\u{E0080}',
        '\u{E00FF}',
        '\u{E01F0}',
    ] {
        assert!(
            !is_invisible_or_control(explicit),
            "explicit neighbor U+{:04X} must not be forbidden",
            u32::from(explicit)
        );
    }
}

#[test]
fn blank_or_invisible_and_forbidden_id_char_helpers() {
    let blank_true = [
        "",
        " ",
        "\t\n\r",
        "\u{00a0}",
        "\u{2000}",
        "\u{3000}",
        "\u{0085}",
        "\u{200b}",
        "\u{feff}",
        "\u{180b}",
        "\u{13441}",
        "\u{16fe4}",
        "\u{0000}",
        " \t\u{200b}\u{3000}\u{feff}\u{13442}\n",
    ];
    for s in blank_true {
        assert!(is_blank_or_invisible(s), "expected blank/invisible: {s:?}");
    }

    let blank_false = ["a", " \u{200b}a ", "a\u{200b}", "\u{feff}z"];
    for s in blank_false {
        assert!(
            !is_blank_or_invisible(s),
            "expected non-blank/visible: {s:?}"
        );
    }

    let clean_ids = ["", "acme", " acme ", "a\u{00a0}b", "a\u{200a}b", "café"];
    for s in clean_ids {
        assert!(
            !has_forbidden_id_char(s),
            "expected no forbidden char: {s:?}"
        );
    }

    let dirty_ids = [
        "a\u{200b}b",
        "\u{0000}",
        "\u{180f}",
        "\u{13442}",
        "\u{16fe4}",
        "\n",
    ];
    for s in dirty_ids {
        assert!(has_forbidden_id_char(s), "expected forbidden char: {s:?}");
    }
}

#[test]
fn cancel_fn_accepts_sync_closures() {
    let always_false = || false;
    let c1: CancelFn<'_> = &always_false;
    assert!(!c1());

    let flag = AtomicBool::new(false);
    let check_flag = || flag.load(Ordering::SeqCst);
    let c2: CancelFn<'_> = &check_flag;
    assert!(!c2());
    flag.store(true, Ordering::SeqCst);
    assert!(c2());
}
