package lsp

import (
	"strings"
	"testing"
	"unicode/utf16"
	"unicode/utf8"
)

// LSP addresses a position as {line, character} where character counts UTF-16
// code units. Go addresses text by byte offset. Every character outside the
// Basic Multilingual Plane occupies two UTF-16 code units and up to four
// bytes, so the two disagree the moment a document contains an emoji — and
// they disagree silently, putting completions and diagnostics on the wrong
// token rather than failing.
//
// These tests come before the implementation deliberately.

func TestOffsetFromPosition_asciiIsTheEasyCase(t *testing.T) {
	src := "fn add(a, b)\nlet x = 1\n"

	for _, tc := range []struct {
		line, char int
		want       int
	}{
		{0, 0, 0},
		{0, 3, 3},
		{1, 0, 13},
		{1, 4, 17},
	} {
		if got := OffsetFromPosition(src, Position{Line: tc.line, Character: tc.char}); got != tc.want {
			t.Errorf("Position{%d,%d} = %d, want %d", tc.line, tc.char, got, tc.want)
		}
	}
}

func TestOffsetFromPosition_multiByteBMP(t *testing.T) {
	// "é" is one UTF-16 unit but two bytes. A naive implementation that treats
	// character as a byte index lands mid-rune.
	src := "let é = 1"

	// Units: l=0 e=1 t=2 space=3 é=4 space=5 '='=6. The accent is one unit but
	// two bytes, so character 6 is byte 7 — the point of the test.
	got := OffsetFromPosition(src, Position{Line: 0, Character: 6})
	want := strings.Index(src, "=")
	if got != want {
		t.Errorf("offset = %d, want %d (the '=' sign)", got, want)
	}
	if !utf8.ValidString(src[got:]) {
		t.Error("offset landed inside a rune")
	}
}

func TestOffsetFromPosition_surrogatePair(t *testing.T) {
	// "🌍" is ONE rune, FOUR bytes, and TWO UTF-16 code units. This is the case
	// that breaks implementations which count runes instead of code units.
	src := "let x = \"🌍\" // end"

	// 9 units reach the opening quote, the emoji is 2 more, so character 11 is
	// the closing quote — at byte 13, because the emoji is four bytes wide.
	got := OffsetFromPosition(src, Position{Line: 0, Character: 11})
	want := strings.Index(src, `" //`)
	if got != want {
		t.Errorf("offset = %d, want %d — a surrogate pair must count as two units", got, want)
	}
}

func TestPositionFromOffset_roundTripsThroughEveryRuneBoundary(t *testing.T) {
	// The strongest available check: for every rune boundary in a document
	// mixing ASCII, accents, CJK and emoji, converting offset -> position ->
	// offset must be the identity.
	src := "fn f() -> string:\n  let s = \"héllo 世界 🌍👋\"\n  return s\n"

	// Note the <= : ranging a string stops one short of the end, and the end is
	// exactly where an editor's cursor usually is.
	for offset := 0; offset <= len(src); offset++ {
		if offset < len(src) && !utf8.RuneStart(src[offset]) {
			continue
		}
		pos := PositionFromOffset(src, offset)
		back := OffsetFromPosition(src, pos)
		if back != offset {
			t.Fatalf("offset %d -> %+v -> %d: round trip is not the identity", offset, pos, back)
		}
	}
}

// End-of-document is where a cursor spends most of its life, and it is the one
// offset `for i := range src` never produces — which is how it was missed.
func TestPositionFromOffset_endOfDocumentIsValid(t *testing.T) {
	for _, src := range []string{"", "abc", "a\nbc", "🌍", "let x = \"🌍\" ret"} {
		pos := PositionFromOffset(src, len(src))
		if back := OffsetFromPosition(src, pos); back != len(src) {
			t.Errorf("%q: end offset %d -> %+v -> %d", src, len(src), pos, back)
		}
	}
}

func TestPositionFromOffset_countsCodeUnitsNotRunes(t *testing.T) {
	src := "🌍x"

	// The 'x' is at byte 4, one rune in, but TWO UTF-16 code units in.
	pos := PositionFromOffset(src, 4)
	if pos.Character != 2 {
		t.Errorf("character = %d, want 2 — the emoji is a surrogate pair", pos.Character)
	}
}

func TestOffsetFromPosition_clampsOutOfRange(t *testing.T) {
	src := "abc\ndef"

	// A character beyond the line end clamps to the line end rather than
	// running into the next line; an editor sending a stale position must not
	// produce an offset pointing at unrelated text.
	if got, want := OffsetFromPosition(src, Position{Line: 0, Character: 99}), 3; got != want {
		t.Errorf("over-long character = %d, want %d (end of line 0)", got, want)
	}
	if got, want := OffsetFromPosition(src, Position{Line: 99, Character: 0}), len(src); got != want {
		t.Errorf("line past end = %d, want %d", got, want)
	}
	if got := OffsetFromPosition(src, Position{Line: -1, Character: -1}); got != 0 {
		t.Errorf("negative position = %d, want 0", got)
	}
}

// A guard against the implementation being rewritten in terms of runes: this
// asserts the unit count the LSP spec requires, independent of our code.
func TestUTF16Assumption_holds(t *testing.T) {
	for _, s := range []string{"a", "é", "世", "🌍", "👋🏽"} {
		want := len(utf16.Encode([]rune(s)))
		if got := utf16Len(s); got != want {
			t.Errorf("utf16Len(%q) = %d, want %d", s, got, want)
		}
	}
}
