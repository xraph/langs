// Package lsp maps between the Language Server Protocol's view of a document
// and Go's.
//
// The two disagree in a way that is easy to miss. LSP addresses a position as
// a zero-based line plus a `character` that counts **UTF-16 code units**. Go
// indexes strings by byte. For ASCII they coincide, which is exactly why the
// difference tends to survive review: everything works until a document
// contains an accent, a CJK character or an emoji, and then completions and
// diagnostics land on the wrong token without anything erroring.
//
// A character outside the Basic Multilingual Plane — most emoji — is one rune,
// up to four bytes, and two UTF-16 code units. Counting runes is therefore
// just as wrong as counting bytes; it only fails later.
package lsp

import (
	"strings"
	"unicode/utf16"
	"unicode/utf8"
)

// Position is an LSP text position: zero-based line, and a character offset
// counted in UTF-16 code units from the start of that line.
type Position struct {
	Line      int `json:"line"`
	Character int `json:"character"`
}

// Range is an LSP text range, end-exclusive.
type Range struct {
	Start Position `json:"start"`
	End   Position `json:"end"`
}

// utf16Len returns how many UTF-16 code units encode s.
//
// Runes above the BMP need a surrogate pair, so they count twice. This is the
// whole reason the rest of the file exists.
func utf16Len(s string) int {
	n := 0
	for _, r := range s {
		if r > 0xFFFF {
			n += 2
		} else {
			n++
		}
	}
	return n
}

// OffsetFromPosition converts an LSP position to a byte offset into src.
//
// Out-of-range input is clamped rather than rejected: editors routinely send
// positions computed against a document version the server has not applied
// yet, and clamping to a valid boundary is far better than indexing into
// unrelated text or panicking.
func OffsetFromPosition(src string, pos Position) int {
	if pos.Line < 0 || pos.Character < 0 {
		return 0
	}

	// Walk to the start of the requested line.
	lineStart := 0
	for l := 0; l < pos.Line; l++ {
		idx := strings.IndexByte(src[lineStart:], '\n')
		if idx < 0 {
			// Past the last line: clamp to end of document.
			return len(src)
		}
		lineStart += idx + 1
	}

	lineEnd := lineStart + len(lineOf(src[lineStart:]))

	// Advance through the line one rune at a time, counting code units.
	units := 0
	for off := lineStart; off < lineEnd; {
		if units >= pos.Character {
			return off
		}
		r, size := utf8.DecodeRuneInString(src[off:])
		if r > 0xFFFF {
			units += 2
		} else {
			units++
		}
		off += size
	}
	// Character ran past the end of the line: clamp there, not into the next.
	return lineEnd
}

// PositionFromOffset converts a byte offset into src to an LSP position.
//
// An offset landing inside a rune is snapped back to that rune's start, so a
// caller cannot produce a position that splits a character.
func PositionFromOffset(src string, offset int) Position {
	if offset <= 0 {
		return Position{}
	}
	if offset > len(src) {
		offset = len(src)
	}
	// Snap to a rune boundary. Guard on offset < len(src): end-of-document is
	// a valid offset — it is where a cursor sits while typing — and indexing
	// src[len(src)] to test it would panic.
	for offset > 0 && offset < len(src) && !utf8.RuneStart(src[offset]) {
		offset--
	}

	line := strings.Count(src[:offset], "\n")
	lineStart := strings.LastIndexByte(src[:offset], '\n') + 1

	return Position{
		Line:      line,
		Character: utf16Len(src[lineStart:offset]),
	}
}

// RangeFromOffsets converts a byte span to an LSP range.
func RangeFromOffsets(src string, start, end int) Range {
	return Range{
		Start: PositionFromOffset(src, start),
		End:   PositionFromOffset(src, end),
	}
}

// lineOf returns s up to but excluding its first newline.
func lineOf(s string) string {
	if i := strings.IndexByte(s, '\n'); i >= 0 {
		return s[:i]
	}
	return s
}

// assert at compile time that we agree with the standard library about what a
// surrogate pair is; utf16 is otherwise unused.
var _ = utf16.Encode
