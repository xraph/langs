package parser

import (
	"encoding/json"
	"fmt"
	"os"
	"reflect"
	"regexp"
	"strings"
	"testing"

	"github.com/xraph/langs/go/dtl/ast"
)

// A standalone expression must account for all of its source. Whatever the
// parser cannot use is an error at its position: a host may be compiling a
// permission rule, and keeping only the first half of one widens it.
func TestParseExpression_RejectsTrailingInput(t *testing.T) {
	tests := []struct {
		name, src string
		line, col int
		contains  string
	}{
		{"words", `a == b garbage here`, 1, 8, `"garbage"`},
		{"second value", `a 42`, 1, 3, `"42"`},
		{"string", `a "x"`, 1, 4, "a text string"},
		{"closing paren", `a )`, 1, 3, `")"`},
		{"closing bracket", `a ]`, 1, 3, `"]"`},
		{"closing brace", `a }`, 1, 3, `"}"`},
		{"comma", `a, b`, 1, 2, `","`},
		{"assignment", `a = b`, 1, 3, `"="`},
		{"chained equality", `a == b == c`, 1, 8, `"=="`},
		{"chained comparison", `a < b < c`, 1, 7, `"<"`},
		{"method call", `user.has("x")`, 1, 9, `"("`},
		{"after a block comment", `a {- c -} b`, 1, 11, `"b"`},
		{"on the next line", "a == b\nc", 2, 1, `"c"`},
		{"on an indented next line", "a == b\n  and c", 2, 3, `"and"`},
		{"pipe on the next line", "a\n  | f()", 2, 3, `"|"`},
		{"after comment lines", "a\n-- c\n{- d\n-}\nb", 5, 1, `"b"`},
		{"after a match arm", "match x:\n  when 1 => a b\n  when _ => c", 2, 15, `"b"`},
		{"inside an interpolation", `"{a b}"`, 1, 5, `"b"`},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			_, errs := ParseExpression(tt.src)
			assertSingleError(t, errs, tt.line, tt.col, tt.contains)
		})
	}
}

const (
	lowerCase  = "; DTL's operators are lower case"
	unusedCall = lowerCase + "; the value of this statement is not used" // a check can decide whether the call runs
	unused     = unusedCall + ", so a check in it does not change the result unless it raises"
)

// A word operator in upper case is named as the cause. The correction is
// offered only where it cannot mean anything but what the author wrote.
func TestWordOperatorsInUpperCase(t *testing.T) {
	const noNotIn = `; DTL has no "not in" operator`
	instead := func(op, word string) string {
		return lowerCase + `; did you mean "` + op + `" instead of "` + word + `"?`
	}
	and, or, not, in := instead("and", "AND"), instead("or", "OR"), instead("not", "NOT"), instead("in", "IN")
	for _, tt := range []struct {
		src       string
		line, col int
		hint      string
	}{
		{`user.site == site AND active`, 1, 19, and},
		{`a Or b`, 1, 3, instead("or", "Or")},
		{`a or b AND c`, 1, 8, and},
		{`a IN b`, 1, 3, in},
		{`a + b IN c`, 1, 7, in},
		{`not a IN b`, 1, 7, in},
		{`NOT role != "admin"`, 1, 5, not},
		{`a and NOT b == c`, 1, 11, not},
		{`not NOT a`, 1, 9, not},
		{"a AND\nb", 1, 3, and},
		{`(a AND b)`, 1, 4, and},
		{`[b, NOT a]`, 1, 9, not},
		{`{k: a OR b}`, 1, 7, or},
		{`if a AND b then c`, 1, 6, and},
		{`f("{a AND b}")`, 1, 7, and},
		{`xs | f(a OR b) | g()`, 1, 10, or},
		{`xs | filter(x => x.a AND x.b)`, 1, 22, and},
		{`f(x => x.a == b and c IN d)`, 1, 23, in},
		{`map(xs, fn (x) => x.a AND x.b)`, 1, 23, and},
		{`blocked == (not role IN roles)`, 1, 22, in},

		// Lower case does not get any further here, so case is not all that is wrong.
		{`a == b IN c`, 1, 8, ""},
		{`a == NOT b`, 1, 10, ""},
		{`country == IN x`, 1, 15, ""},
		{`blocked == NOT role IN roles`, 1, 16, ""},
		{`blocked == (not role) IN roles`, 1, 23, ""},
		{`xs | count() AND b`, 1, 14, ""},
		{"a\nAND b", 2, 1, ""},
		{"a AND\n  b", 1, 3, ""},
		{`a NOT b`, 1, 3, ""},
		{`a AND`, 1, 3, ""},
		{`(a AND)`, 1, 4, ""},
		{`let v = if a IN b then c else d in v`, 1, 14, ""},
		// The word is a name, and a comma is missing next to it.
		{`{name: a Or: b}`, 1, 10, ""},
		{"{name: a Or\n: b}", 1, 10, ""},
		{`{name: a Not: b}`, 1, 10, ""},
		{`{name: Not b: c}`, 1, 12, ""},
		{`{name: a Or b: c}`, 1, 10, ""},
		{`{a: 1, Not b: 2}`, 1, 12, ""},
		{`{Or b}`, 1, 5, ""},
		{`[a Not, b]`, 1, 4, ""},
		{`[Or b]`, 1, 5, ""},
		{`for x, In xs: x`, 1, 11, ""},
		{`let Not x = 3 in x`, 1, 9, ""},

		{`for x IN xs: x`, 1, 7, lowerCase},
		// More than one word is wrong, and NOT in the third is a name.
		{`a AND b AND c`, 1, 3, lowerCase},
		{`NOT a IN b`, 1, 5, lowerCase},
		{`NOT IN b`, 1, 5, lowerCase},
		// Lower case parses here, but the author may have meant something else.
		{`a ?? false AND b`, 1, 12, lowerCase},
		{`a AND b ?? c`, 1, 3, lowerCase},
		{`x IN xs ?? []`, 1, 3, lowerCase},
		{`NOT a ?? b`, 1, 5, lowerCase},
		{`a AND xs | f()`, 1, 3, lowerCase},
		{`xs | (r => count(r) > 0) AND ok`, 1, 26, lowerCase},
		{`xs | (x) => x.a AND x.b`, 1, 17, lowerCase},
		{`filter(xs, > 0 AND ok)`, 1, 16, lowerCase},
		{`!a IN b`, 1, 4, lowerCase},
		{`filter(xs, > f(a AND b))`, 1, 18, lowerCase},
		// The lambda ends at the second comparison, which is then about the lambda.
		{`a + x => x == b IN c`, 1, 17, lowerCase},
		{`f(x => x.a == b IN c)`, 1, 17, lowerCase},
		{`f(x => a == b == c AND d)`, 1, 20, lowerCase},
		{`raise a AND b`, 1, 9, lowerCase},
		{`try a AND b catch c`, 1, 7, lowerCase},
		{`try a catch b AND c`, 1, 15, lowerCase},
		{`if a then b AND c`, 1, 13, lowerCase},
		{`if a then b else c AND d`, 1, 20, lowerCase},
		{`let v = a IN b in c`, 1, 11, lowerCase},
		{`let v = a IN b`, 1, 11, lowerCase},
		{`let v = a in b AND c`, 1, 16, lowerCase},
		{`let v = f(a AND b) in v`, 1, 13, lowerCase},
		{`let v = a in f(b AND c)`, 1, 18, lowerCase},
		{"if a then b\nAND c", 2, 1, lowerCase},
		{"fn(x):\n  return x\nAND b", 3, 1, lowerCase},
		{"match a:\n  when _ => b\nIN c", 3, 1, lowerCase},
		// What it would join is no check, which only repeats what is true anyway.
		{`role == "admin" OR "owner"`, 1, 17, lowerCase},
		{`a == 1 OR b == 2 OR "x"`, 1, 8, lowerCase},
		{`a == 1 OR b == 2 or "x"`, 1, 8, lowerCase},
		{`a == 1 or "x" OR b`, 1, 15, lowerCase},
		{`a == 1 OR (("x"))`, 1, 8, lowerCase},
		{`(a or 9) AND b`, 1, 10, lowerCase},
		{`c and (a OR (b or [d]))`, 1, 10, lowerCase},
		{`a OR true`, 1, 3, lowerCase},
		{`a OR nil`, 1, 3, lowerCase},
		{`a OR FALSE`, 1, 3, lowerCase},
		{`a OR null`, 1, 3, lowerCase},
		{`a OR {k: b}`, 1, 3, lowerCase},
		{`a OR "{b}"`, 1, 3, lowerCase},
		{`a OR b + 1`, 1, 3, lowerCase},
		{`a OR (x => b)`, 1, 3, lowerCase},
		{`a OR 1 == 1`, 1, 3, lowerCase},
		{`a OR (x => b) == c`, 1, 3, lowerCase},
		{`a OR b == (x => c)`, 1, 3, lowerCase},
		{`a OR "{1}" == "1"`, 1, 3, lowerCase},
		{`a OR {k: 1} == {k: 2}`, 1, 3, lowerCase},
		{`a OR ["x"][b] == "x"`, 1, 3, lowerCase},
		{`a OR (query("x") == 1)`, 1, 3, or},
		{`a OR now()`, 1, 3, lowerCase},
		{`a OR f("x")`, 1, 3, lowerCase},
		{`a OR f(x => x.k)`, 1, 3, lowerCase},
		{`a OR ("x" | f())`, 1, 3, lowerCase},
		{`a OR (b ?? "x")`, 1, 3, lowerCase},
		{`NOT 1`, 1, 5, lowerCase},
		{`a and not "x" OR b`, 1, 15, lowerCase},
		{`role IN "admin"`, 1, 6, lowerCase},
		{`role IN []`, 1, 6, lowerCase},
		{`role IN {}`, 1, 6, lowerCase},
		{`role IN ("x" ?? [])`, 1, 6, lowerCase},
		{`role IN ("x" ?? a)`, 1, 6, lowerCase},
		{`role IN (a ?? "x")`, 1, 6, lowerCase},
		{`role IN (a ?? b)`, 1, 6, in},
		{`"admin" IN ["admin"]`, 1, 9, lowerCase},
		{`(a or b) IN c`, 1, 10, lowerCase},
		{`(x => b) IN c`, 1, 10, lowerCase},
		{`a IN (b or c)`, 1, 3, lowerCase},
		{`role == admin OR owner`, 1, 15, or}, // a parser cannot tell what a name holds
		{`a OR f(b)`, 1, 3, or},
		{`(a ?? false) AND b`, 1, 14, and},
		{`role IN ["admin"]`, 1, 6, in},
		{`"admin" IN roles`, 1, 9, in},
		{`a IN (b ?? [])`, 1, 3, in},
		// Something else than true or false is expected here.
		{`a[b AND c]`, 1, 5, lowerCase},
		{`a?.[b AND c]`, 1, 7, lowerCase},
		{`query(a AND b)`, 1, 9, lowerCase},
		{`(a AND b).c`, 1, 4, lowerCase},
		{`(a AND b) < 3`, 1, 4, lowerCase},
		{`(a AND b) == "x"`, 1, 4, lowerCase},
		{`-(a AND b)`, 1, 5, lowerCase},
		{`(a AND b) + 1`, 1, 4, lowerCase},
		{`[...(a AND b)]`, 1, 8, lowerCase},
		{`{...(a AND b)}`, 1, 8, lowerCase},
		{`raise (a AND b)`, 1, 10, lowerCase},
		{`raise f(a AND b)`, 1, 11, lowerCase}, // a try around it would lose it
		{`(a AND b) | f()`, 1, 4, lowerCase},
		{`xs | (a AND b)`, 1, 9, lowerCase},
		{`for x in a AND b: x`, 1, 12, lowerCase},
		{`for x in (a AND b): x`, 1, 13, lowerCase},
		{`NOT a < (b or c)`, 1, 5, lowerCase},
		{"match (a AND b):\n  when 1 => c\n  when _ => d", 1, 10, lowerCase},
		{`(a AND b) == true`, 1, 4, and},
		{`"x" ++ (a AND b)`, 1, 11, and},
		{`-f(a AND b)`, 1, 6, and},
		// What it gives gets lost.
		{`if true then f(a AND b) else c`, 1, 18, lowerCase},
		{`if c or true then f(a AND b) else c`, 1, 23, lowerCase},
		{`"x" ?? f(a AND b)`, 1, 12, lowerCase},
		{`try 1 catch f(a AND b)`, 1, 17, lowerCase},
		{`[a AND b, c][1]`, 1, 4, lowerCase},
		{`{k: a AND b}.j`, 1, 7, lowerCase},
		{`{k: a AND b, k: c}`, 1, 7, lowerCase},
		{`{...{k: a AND b}, k: c}`, 1, 11, lowerCase},
		{`{k: a AND b, ...{k: c}}`, 1, 7, lowerCase},
		{`if "{a AND b}" then c else d`, 1, 8, lowerCase},
		{`if [a AND b] then c else d`, 1, 7, lowerCase},
		{`if f(a AND b) then c else d`, 1, 8, and},
		{`{k: "x", j: c}.k OR b`, 1, 18, lowerCase},
		{`{k: "x", j: c}["k"] OR b`, 1, 21, lowerCase},
		{`for x in []: f(a AND b)`, 1, 18, lowerCase},
		{`for x in f(a AND b): 1`, 1, 14, lowerCase},
		{`for x in f(a AND b): x`, 1, 14, and},
		{`for x in f(a AND b): [c, x][0]`, 1, 14, lowerCase},
		{`match (a AND b): when 1 => c`, 1, 10, lowerCase},
		{"match c:\n  when 1 => d\n  when 1 => f(a AND b)", 3, 17, lowerCase},
		{"match c:\n  when > 0 => d\n  when 1 => f(a AND b)", 3, 17, lowerCase},
		{"match c:\n  when 2 => d\n  when 1 => f(a AND b)", 3, 17, and},
		{`{...f(a AND b)}`, 1, 9, and},
		{`c in {k: a AND b}`, 1, 12, lowerCase},
		{`[a AND b] == c`, 1, 4, lowerCase},
		{"match c:\n  when _ => d\n  when 1 => f(a AND b)", 3, 17, lowerCase},
		{"match 5:\n  when 1 => f(a AND b)\n  when _ => d", 2, 17, lowerCase},
		{`if c then f(a AND b) else d`, 1, 15, and},
		{`c ?? f(a AND b)`, 1, 10, and},
		{`try c catch f(a AND b)`, 1, 17, and},
		{`{k: a AND b, j: c}`, 1, 7, and},
		{`{k: a AND b, ...c}`, 1, 7, and},
		{"match c:\n  when 1 => d\n  when _ => f(a AND b)", 3, 17, and},

		{`a NOT IN b`, 1, 3, noNotIn},
		{`a not in b`, 1, 3, noNotIn},
		{`a == b not in c`, 1, 8, noNotIn},
		{`f(c, a not in b)`, 1, 8, noNotIn},

		// The case of a word has nothing to do with these.
		{`a android`, 1, 3, ""},
		{`user.In x`, 1, 9, ""},
		{`user?.NOT x`, 1, 11, ""},
		{`math::NOT x`, 1, 11, ""},
		{`a "and" b`, 1, 4, ""},
		{`a "not" in b`, 1, 4, ""},
		{`NOT = b`, 1, 5, ""},
		{`NOT if a then b else c`, 1, 5, ""},
		{"NOT\na", 2, 1, ""},
		{"a\nand b", 2, 1, ""},
		{`xs | count() and b`, 1, 14, ""},
		{`a == b in c`, 1, 8, ""},
	} {
		t.Run(tt.src, func(t *testing.T) {
			_, errs := ParseExpression(tt.src)
			if len(errs) == 0 {
				t.Fatal("accepted")
			}
			assertSingleError(t, errs[:1], tt.line, tt.col, "")
			if _, hint, found := strings.Cut(errs[0].Message, ";"); found != (tt.hint != "") || found && ";"+hint != tt.hint {
				t.Errorf("message = %q, want it to end in %q", errs[0].Message, tt.hint)
			}
			// It is the same mistake in a function.
			for _, head := range []string{"fn f(a: any) -> any => ", "fn f(a: any) -> any:\n  return "} {
				_, inFn := Parse(head + strings.ReplaceAll(tt.src, "\n", "\n  "))
				if len(inFn) == 0 {
					continue // some of the lines are statements of their own there
				}
				if offered := strings.Contains(inFn[0].Message, "did you mean"); offered && !strings.HasSuffix(inFn[0].Message, tt.hint) {
					t.Errorf("in a function: %q", inFn[0].Message)
				}
			}
		})
	}
	// The value of the statement is dropped, or that of the let.
	for _, tt := range []struct{ body, hint string }{
		{"  a AND b\n  return c", unused},
		{"  a AND b return c", unused},
		{"  NOT a\n  c", unused},
		{"  f(a AND b)\n  return c", unusedCall},
		{"  if a AND b then raise c\n  return c", unused},
		{"  match c:\n    when 1 => f(a AND b)\n    when _ => d\n  return c", unusedCall},
		{"  match c:\n    when _ => map(xs, fn(x):\n      x.a AND x.b\n      d\n    )", unused},
		{"  xs | filter(fn(x):\n    x.a AND x.b\n    return x.c\n  )", unused},
		{"  xs | map(fn(x):\n    return x.a AND x.b\n  )\n  return c", unusedCall},
		{"  for x in xs:\n    x.a AND x.b\n    x.c", unused},
		{"  return c\n  a AND b", unused},
		{"  a OR \"x\"\n  return c", unused},
		{"  let v = a AND b\n  return c", unused},
		{"  let v = a AND b return c", unused},
		{"  let v = a AND b", unused},
		{"  let v = a AND b\n  return c.v", unused},
		{"  let v = a AND b\n  return map(xs, v => v)", unused},
		{"  let v = a AND b\n  return for v in xs: v", unused},
		{"  let v = a AND b\n  return let v = c in v", unused},
		{"  let v = (x => x.a AND x.b)\n  return c", unused},
		// Something mentions the let here, but that has no part in the result.
		{"  let v = a AND b\n  let w = v\n  return c", lowerCase},
		{"  let v = a AND b\n  let v = c\n  return v", lowerCase},
		{"  let v = a AND b\n  log(v)\n  return c", lowerCase},
		{"  let v = a AND b\n  return c\n  v", lowerCase},
		{"  let w = (x => v)\n  let v = a AND b\n  return w", lowerCase},
		// A second mistake hides what follows.
		{"  let v = a AND b\n  c d\n  return v", lowerCase},
		{"  a AND b OR c\n  return c", lowerCase},
		{"  let v = match c:\n    when 1 => f(a AND b)\n    d use e _ => c\n  return v", lowerCase},
		// `in v` might be meant to use the let.
		{"  let v = a AND b in c\n  return v", lowerCase},
		{"  let v = NOT a in c return v", lowerCase},
		{"  let v = a AND b\n  let w = v\n  return w", and},
		{"  let v = a AND b\n  let v = v and c\n  return v", and},
		{"  let v = a AND b\n  return map(xs, x => v)", and},
		{"  let v = a AND b\n  return for x in v: x", lowerCase}, // that is an error
		// It has a part in the result, but the place that mentions it loses it.
		{"  let v = a AND b\n  return v or \"x\"", lowerCase},
		{"  let v = a AND b\n  return \"x\" ?? v", lowerCase},
		{"  let v = a AND b\n  return {k: v, k: 1}", lowerCase},
		{"  let v = a AND b\n  return [c, v][0]", lowerCase},
		{"  let v = a AND b\n  return v == 5", lowerCase},
		{"  let v = a AND b\n  return v == true", and},
		{"  let v = a AND b\n  return c[v]", lowerCase},
		{"  let v = a == 1\n  return v IN c", lowerCase},
		{"  let v = a AND b\n  let w = v\n  return w == 5", lowerCase},
		{"  let v = a AND b\n  return v in c", lowerCase},
		{"  let v = a AND b\n  return if v then c else (c ?? v)", and},
		{"  let v = a AND b\n  return if v then c else (1 ?? v)", lowerCase}, // one of two
		{"  let v = [a AND b]\n  return if v then 1 else 2", lowerCase},
		{"  let v = {k: a AND b}\n  return v.j", lowerCase},
		{"  let v = {k: a AND b}\n  return {...v}", lowerCase},
		{"  let v = (x => x.a AND x.b)\n  return v(c) or \"x\"", lowerCase},
		{"  let v = (x => x.a AND x.b)\n  return (c | v()) or \"x\"", lowerCase},
		{"  let v = (x => 1)\n  return v(a AND b)", lowerCase},
		{"  let v = (x => 1)\n  return c | v(a AND b)", lowerCase},
		{"  let v = a AND b\n  return for x in xs: v", and},
		{"  let v = a AND b\n  return for x, v in xs: v", unused},
		{"  let v = a AND b\n  return let w = v in w", and},
		{"  let v = (x => x.a AND x.b)\n  return v(c)", and},
		{"  let v = (x => x.a AND x.b)\n  return c | v()", and},
		{"  c\n  a AND b", and},
	} {
		_, errs := Parse("fn f(a: any, b: any) -> any:\n" + tt.body)
		if len(errs) == 0 || !strings.HasSuffix(errs[0].Message, tt.hint) || strings.Count(errs[0].Message, "; ") != strings.Count(tt.hint, "; ") {
			t.Errorf("%q: errors = %v, want %q at the end", tt.body, errs, tt.hint)
		}
	}
	// A default is no statement.
	if _, errs := Parse("fn f(a: any = g(b AND c)) -> any => a"); len(errs) == 0 || !strings.HasSuffix(errs[0].Message, and) {
		t.Errorf("in a default: errors = %v", errs)
	}
	// It counts as used only where the parameter does. The same goes for a helper.
	for _, src := range []string{
		"fn f(a: any = g(b AND c)) -> any => 1",
		"fn f(a: any = g(b AND c)) -> any => [1] | map(a => a)",
		"fn f(a: any = (b AND c)) -> any => a or \"x\"",
		"fn h(a: any, b: any) -> any => (a AND b)\nfn f(a: any) -> any => 1",
		"fn h(a: any, b: any) -> any => (a AND b)\nfn f(a: any) -> any => \"x\" ?? h(a, a)",
		"fn h(a: any, b: any) -> any => 1\nfn f(a: any, b: any) -> any => h(a AND b, a)",
	} {
		if _, errs := Parse(src); len(errs) == 0 || !strings.HasSuffix(errs[0].Message, lowerCase) {
			t.Errorf("%q: errors = %v, want no correction", src, errs)
		}
	}
	if _, errs := Parse("fn h(a: any, b: any) -> any => (a AND b)\nfn f(a: any) -> any => h(a, a)"); len(errs) == 0 || !strings.HasSuffix(errs[0].Message, and) {
		t.Errorf("in a helper: errors = %v", errs)
	}
	// A very long source gets no correction, because judging one takes a deep stack.
	if _, errs := ParseExpression(strings.Repeat("a and ", 200_000) + "b AND c"); len(errs) == 0 || !strings.HasSuffix(errs[0].Message, lowerCase) {
		t.Errorf("in a long source: errors = %.200v", errs)
	}
	// In a block this is a statement. Elsewhere `in v` would end the value.
	_, errs := Parse("fn f(a: any, b: any) -> any:\n  let v = a AND b in v")
	assertSingleError(t, errs, 2, 13, lowerCase)
	if strings.Contains(errs[0].Message, "did you mean") {
		t.Errorf("message = %q, want no correction", errs[0].Message)
	}
	// In a parameter list the word is a name.
	for _, src := range []string{
		"fn f(In: any Not: any) -> any => 1",
		"fn f(a: any Or: any) -> any => 1",
		"fn f(a: any = 1 Or: any) -> any => 1",
		"fn f(a: any = Not b: any) -> any => 1",
		"fn f(Not x: any) -> any => 1",
		"fn f(a Or b) -> any => 1",
	} {
		if _, errs := Parse(src); len(errs) == 0 || strings.Contains(errs[0].Message, "lower case") {
			t.Errorf("%q: errors = %v, want one that says nothing about case", src, errs)
		}
	}
	// A correction works for a whole function too.
	for _, src := range []string{
		"fn f(a: any, b: any) -> any => a AND b",
		"fn f(a: any, b: any) -> any:\n  let ok = a AND b\n  return ok",
		"fn f(a: any, b: any) -> any:\n  let ok = a AND b return ok",
		"fn f(a: any, b: any) -> any:\n  a AND b",
	} {
		if _, errs := Parse(src); len(errs) == 0 || !strings.HasSuffix(errs[0].Message, and) {
			t.Errorf("%q: errors = %v", src, errs)
		}
	}
}

// Judging a correction must not take much longer than parsing. The work shows in
// the allocations, which do not depend on the machine as the time does.
func TestJudgingACorrectionIsLimited(t *testing.T) {
	const fn = "fn f(a: any, b: any) -> any:\n  let v = a AND b"
	offers := func(src string) bool {
		parse := func(src string) []ParseError { _, errs := ParseExpression(src); return errs }
		if strings.Contains(src, "fn f(") {
			parse = func(src string) []ParseError { _, errs := Parse(src); return errs }
		}
		errs := parse(src)
		return len(errs) > 0 && strings.Contains(errs[0].Message, "did you mean")
	}

	// Twice the source takes twice the work.
	for _, tt := range []struct{ before, repeated, after string }{
		{"f(a AND b)", ".x", ""},
		{"f(a AND b)", "[0]", ""},
		{"f(a AND b)", " | g()", ""},
		{"f(a AND b)", " + c", ""},
		{"(a AND b)", " ?? c", ""},
		{"a AND b", " and c", ""},
		{"f(a AND b", ", c", ")"},
		{"if a AND b then c else [", "c, ", "c]"},
	} {
		var work [2]float64
		for i, n := range []int{1500, 3000} {
			src := tt.before + strings.Repeat(tt.repeated, n) + tt.after
			if !offers(src) {
				t.Errorf("%d times %q after %q: no correction", n, tt.repeated, tt.before)
			}
			work[i] = testing.AllocsPerRun(1, func() { _, _ = ParseExpression(src) })
		}
		if work[1] > 2.5*work[0] {
			t.Errorf("%q: %v allocations, want them to grow with the source", tt.repeated, work)
		}
	}

	// The limits themselves: 20,000 tokens, and 200,000 nodes looked at. Lets
	// that mention each other are looked at again for each.
	ands := strings.Repeat("a and ", 9_998) + "b AND c" // and the end is a token too
	if !offers(ands) || offers("not "+ands) {
		t.Error("the limit on tokens has moved")
	}
	lets := func(n int) string { return fn + strings.Repeat("\n  let v = v and a", n) + "\n  return v" }
	if !offers(lets(100)) || offers(lets(500)) {
		t.Error("the limit on the work has moved")
	}
	if allocs := testing.AllocsPerRun(1, func() { offers(lets(2_500)) }); allocs > 2_000_000 {
		t.Errorf("%v allocations after the limit on the work", allocs)
	}
	// What the names stand for takes too long to find out here.
	names := "fn f(a: any) -> any:\n"
	for i := range 700 {
		names += fmt.Sprintf("  let v%d = v%d\n", i, i+1)
	}
	if src := names + "  let v700 = \"x\"\n  return a OR v0"; offers(src) {
		t.Error("offered without knowing what a name stands for")
	}
	if offers(names + "  let v700 = [" + strings.Repeat("1, ", 5_000) + "1]\n  return a OR v0") {
		t.Error("offered without knowing what a name stands for, beside a long list")
	}
	// A function may have nothing in it.
	if !offers("fn f(a: any, b: any) -> any:\n  let g = (fn(x): )\n  return a AND b") {
		t.Error("no correction beside an empty function")
	}
	// A type can have itself in it.
	if !offers("type U = record { ok: bool, u: U, us: U[] }\nfn f(u: U, v: U) -> any => u.u.ok OR v.ok") {
		t.Error("no correction beside a type that has itself in it")
	}
	// Two functions with one name are both remembered.
	if !offers("fn f(a: any) -> any:\n  let is = (x => a OR x)\n  let other = fn(z):\n    let is = (y => z)\n    return is(z)\n  return [is(a), other(a)]") {
		t.Error("no correction beside two functions that have the same name")
	}
	// The same limits hold for the message about a value that is not used.
	for _, n := range []int{10, 200_000} {
		_, errs := Parse("fn f(a: any) -> any:\n  " + strings.Repeat("a and ", n) + "a return a")
		if len(errs) == 0 || strings.HasSuffix(errs[0].Message, "raises") != (n == 10) {
			t.Errorf("after %d times and: errors = %.200v", n, errs)
		}
	}
	// Going into both mentions each time would double the work with every line.
	if !offers(fn + strings.Repeat("\n  let v = v and v", 40) + "\n  return v") {
		t.Error("a let is judged more than once")
	}
}

// removedAdvice is what messages used to recommend: rewrites and moves that
// did not work everywhere, or changed what the source meant.
var removedAdvice = regexp.MustCompile(`(?i)\(x|\(y|\(not|x in y|parenthes|\bwrite\b|\bput\b|\bmove|\bline\b|did you mean "[a-z]+"[^ ]|did you mean \(`)

var correction = regexp.MustCompile(`did you mean "(and|or|not|in)" instead of "(\w+)"\?$`)

// Every offer is taken up here, by replacing that one word. The result has to
// parse and equal each reading of the source in parentheses. Where there are
// two readings that differ, nothing may be offered.
func TestCorrectionsKeepTheMeaning(t *testing.T) {
	// The operator and what it joins stand in place of the %. In open wrappers
	// the operator could also apply to all of it.
	type wrapper struct {
		before, after string
		open          bool
	}
	wrappers := []wrapper{
		{"", "", false}, {"f(", ")", false}, {"g(c, ", ", d)", false}, {"[c ?? d, ", "]", false}, {"{k: ", "}", false},
		{"a[", "]", false}, {"xs | filter(x => ", ") | count()", false}, {"\"{", "}\"", false}, {"query(", ")", false},
		{"if ", " then c", false}, {"c and (", ")", false}, {"c ?? (", ")", false}, {"x => ", "", false},
		{"map(xs, fn (x) => ", ")", false}, {"filter(xs, fn(x):\n  let y = x\n  ", "\n)", false},
		{"for x, i in xs: ", "", false}, {"fn(x): return ", "", false},
		{"fn(x): let ok = ", " return ok", false}, {"fn(x):\n  let ok = ", "\n  return ok", false},
		{"f(\n  ", "\n)", false}, {"let v = f(", ") in v", false},
		{"c ?? ", "", true}, {"raise ", "", true}, {"try ", "", true}, {"try c catch ", "", true}, {"if c then ", "", true},
		{"if c then d else ", "", true}, {"xs | (x) => ", "", true}, {"xs | fn (x) => ", "", true}, {"let v = c in ", "", true}, {"f(> ", ")", true},
		{"", " ?? c", true}, {"", " | f()", true}, {"", " | (x) => x", true}, {"match c: when 1 => ", "", true},
		{"!", "", true},
	}
	operands := []string{"a", "1", "x.y", "f(a)", "(a or b)", `"s"`, "a + b", "-a", "[a, b]", "u?.v", `"{a}t"`, "m::g(b)", "a?.[0]"}
	tests := []string{"%", "% == b", "% < b + 1", "% in b", "not %", "not % == b", "not % in b"}
	var conditions []string
	for _, test := range tests {
		for _, operand := range operands {
			conditions = append(conditions, strings.Replace(test, "%", operand, 1))
		}
	}

	// All pairs of conditions take half a minute. A prime step takes an even
	// sample in which every condition still stands on both sides.
	const step = 61

	// None of these is a check, with or without a not before it.
	noCheck := map[string]bool{}
	for _, operand := range []string{"1", `"s"`, "a + b", "-a", "[a, b]", `"{a}t"`} {
		noCheck[operand], noCheck["not "+operand] = true, true
	}

	corrections := map[string][]string{} // by message, of which there are few
	offered, refused := 0, 0
	check := func(t *testing.T, w wrapper, left, word, right string) {
		t.Helper()
		op := strings.ToLower(word)
		src := w.before + left + word + right + w.after
		_, errs := ParseExpression(src)
		if len(errs) == 0 {
			t.Fatalf("%q accepted", src)
		}
		message := errs[0].Message
		m, seen := corrections[message]
		if !seen {
			if found := removedAdvice.FindString(message); found != "" {
				t.Fatalf("%q: message %q contains %q", src, message, found)
			}
			m = correction.FindStringSubmatch(message)
			corrections[message] = m
		}
		if m == nil {
			refused++
			if strings.Contains(message, "did you mean") || !strings.Contains(message, "DTL") {
				t.Fatalf("%q: message %q", src, message)
			}
			return
		}
		offered++
		if m[1] != op || m[2] != word {
			t.Fatalf("%q: message %q", src, message)
		}
		followed, ok := meaning(w.before + left + op + right + w.after)
		if !ok {
			t.Fatalf("%q: following %q does not parse", src, message)
		}
		if op != "in" && (noCheck[strings.TrimSpace(left)] || noCheck[strings.TrimSpace(right)]) {
			t.Errorf("%q: offered %q next to something that is no check", src, m[1])
		}
		if w.open {
			t.Errorf("%q: offered %q where the operator might not belong inside", src, m[1])
		}
		if want, ok := meaning(w.before + "(" + left + op + right + ")" + w.after); !ok || followed != want {
			t.Errorf("%q: following %q gives something else", src, message)
		}
		// Each side in parentheses: nothing but its neighbours is joined.
		sides := "(" + left + ")" + op + "(" + right + ")"
		if op == "not" {
			sides = "not (" + right + ")"
		}
		if want, ok := meaning(w.before + sides + w.after); !ok || followed != want {
			t.Errorf("%q: following %q does not give %s", src, message, sides)
		}
	}
	for _, w := range wrappers {
		t.Run(w.before+"%"+w.after, func(t *testing.T) {
			for i, left := range conditions {
				for j, right := range conditions {
					if (i+j)%step != 0 {
						continue
					}
					for _, word := range []string{"AND", "Or"} {
						check(t, w, left+" ", word, " "+right)
					}
				}
			}
			for _, left := range operands {
				check(t, w, "", "NOT", " a == "+left)
				check(t, w, "", "Not", " a in "+left)
				for _, right := range operands {
					check(t, w, left+" ", "IN", " "+right)
				}
			}
		})
	}
	t.Logf("%d corrections offered and followed, %d not offered", offered, refused)
	if offered < 4000 {
		t.Errorf("only %d corrections offered", offered)
	}
}

// meaning returns the syntax tree without its positions.
func meaning(src string) (string, bool) {
	expr, errs := ParseExpression(src)
	if len(errs) > 0 {
		return "", false
	}
	tree, err := json.Marshal(expr)
	parts := strings.Split(string(tree), `"Pos":{`)
	for i := 1; i < len(parts); i++ {
		_, parts[i], _ = strings.Cut(parts[i], "}")
	}
	return strings.Join(parts, ""), err == nil
}

// Newlines, blank lines and comments after the expression carry no meaning.
func TestParseExpression_AllowsTrailingLayout(t *testing.T) {
	want, errs := ParseExpression(`a == b`)
	assertNoErrors(t, errs)

	for _, tail := range []string{
		" ", "\t", "\n", "\r\n", "\n\n\n", "\n  ", "\n\t\n",
		" -- note", " -- note\n", "\n-- note", "\n  -- note\n",
		" {- note -}", "\n{- note -}\n", "\n  {- note -}", "\n  {- a\nb -}\n  {- c -}\n",
		" -- AND c", " {- AND c -}",
	} {
		t.Run(tail, func(t *testing.T) {
			got, errs := ParseExpression(`a == b` + tail)
			assertNoErrors(t, errs)
			if !reflect.DeepEqual(got, want) {
				t.Errorf("tail %q changed the expression", tail)
			}
		})
	}

	for _, src := range []string{
		"match x:\n  when 1 => a\n  when _ => b\n",
		"if a then b\n\n",
		"if a then b\nelse c\n",
		"for x in xs:\n  x * 2\n",
		"{\n  a: 1,\n  b: 2\n}\n",
		"[\n  1,\n  2\n]\n-- done",
		"xs | map(fn(x):\n  let y = x\n  return y\n)\n",
		"fn(x):\n  let y = x\n  y\n",
	} {
		t.Run(src, func(t *testing.T) {
			_, errs := ParseExpression(src)
			assertNoErrors(t, errs)
		})
	}
}

// One mistake is reported once, not again as trailing input.
func TestParseExpression_TrailingCheckDoesNotCascade(t *testing.T) {
	_, errs := ParseExpression(`f(a b`)
	assertSingleError(t, errs, 1, 5, "expected ')'")
}

// Block bodies are lists of statements, so text left over from one statement
// used to become the next one: `return a == b c` parsed as a return followed
// by an unreachable `c`.
func TestBlock_RejectsTextLeftOnTheLine(t *testing.T) {
	tests := []struct {
		name, body string
		col        int
		contains   string
	}{
		{"after return", `return a == b c`, 17, `"c"`},
		{"after return, upper case and", `return a == b AND c`, 17, `did you mean "and" instead of "AND"?`},
		{"after return, a call on a field", `return a.has(b)`, 15, `"("`},
		{"after return, another statement", `return a let d = b`, 12, `"let"`},
		{"after let", `let d = a b`, 13, `"b"`},
		{"after an expression", `a b`, 5, `"b"`},
		{"after use", `use json b`, 12, `"b"`},
		{"after let, a value", `let d = a * 2 d + 1`, 17, `"d"`},
		{"after a call", `f(a) g(b)`, 8, `"g"`},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			for _, sep := range []string{":", " =>"} {
				_, errs := Parse("fn f(a: any, b: any, c: any) -> any" + sep + "\n  " + tt.body + "\n")
				assertSingleError(t, errs, 2, tt.col, tt.contains)
			}
		})
	}

	t.Run("lambda block in a standalone expression", func(t *testing.T) {
		_, errs := ParseExpression(`xs | filter(fn(x): return x.site == site AND x.active)`)
		assertSingleError(t, errs, 1, 42, `did you mean "and" instead of "AND"?`)
	})
}

func TestBlock_AllowsStatementsThatCannotBeMisread(t *testing.T) {
	for _, src := range []string{
		// `let` and `return` only ever start a statement.
		"fn f(a: any) -> any:\n  let b = a let c = b return c",
		"fn f(a: any) -> any:\n  use json let b = a\n  return b",
		"fn f(a: any) -> any:\n  let b = a use json\n  return b",
		"fn f(xs: any) -> any => map(xs, fn(x): let y = x return y)",
		// These end by consuming the line break themselves.
		"fn f(a: any) -> any:\n  let b = if a then 1\n  return b",
		"fn f(a: any) -> any:\n  match a:\n    when 1 => 2\n    when _ => 3\n  return a",
		"fn f(xs: any) -> any:\n  for x in xs:\n    x\n  return xs",
		"fn f(a: any) -> any:\n  let b = if a then 1\n  b",
		"fn f(a: any) -> any:\n  match a:\n    when 1 => 2\n  a",
		"fn f(xs: any) -> any:\n  for x in xs:\n    x\n  xs",
		"fn f(xs: any) -> any:\n  let ys = map(xs, fn(x):\n    let y = x\n    return y\n  )\n  return ys",
		"fn f(a: any) -> any:\n  let o = {\n    a: 1\n  }\n  return o -- done\n",
		"fn f(a: any) -> any:\n  let b = a {- one -}\n  {- two -}\n  return b",
	} {
		t.Run(src, func(t *testing.T) {
			_, errs := Parse(src)
			assertNoErrors(t, errs)
		})
	}
}

// Adjacent interpolations lost everything after the first one, which only
// went unnoticed because the remainder was dropped as trailing input.
func TestParseExpression_AdjacentInterpolations(t *testing.T) {
	tests := []struct {
		src  string
		want []string
	}{
		{`"{a}{b}"`, []string{"a", "b"}},
		{`"x{a}{b}y"`, []string{"'x'", "a", "b", "'y'"}},
		{`"{a}{b}{c}"`, []string{"a", "b", "c"}},
		{`"{a}-{b}"`, []string{"a", "'-'", "b"}},
		{"\"{a\n}z\"", []string{"a", "'z'"}},
	}
	for _, tt := range tests {
		t.Run(tt.src, func(t *testing.T) {
			expr, errs := ParseExpression(tt.src)
			assertNoErrors(t, errs)
			interp, ok := expr.(*ast.InterpolatedStringExpr)
			if !ok {
				t.Fatalf("got %T, want InterpolatedStringExpr", expr)
			}
			var got []string
			for _, part := range interp.Parts {
				switch p := part.(type) {
				case *ast.IdentExpr:
					got = append(got, p.Name)
				case *ast.LiteralExpr:
					s, _ := p.Value.(string)
					got = append(got, "'"+s+"'")
				default:
					t.Fatalf("unexpected part %T", part)
				}
			}
			if !reflect.DeepEqual(got, tt.want) {
				t.Errorf("parts = %v, want %v", got, tt.want)
			}
		})
	}
}

func assertSingleError(t *testing.T, errs []ParseError, line, col int, contains string) {
	t.Helper()
	if len(errs) != 1 {
		t.Fatalf("errors = %v, want exactly one", errs)
	}
	if errs[0].Pos.Line != line || errs[0].Pos.Column != col {
		t.Errorf("position = %d:%d, want %d:%d (%s)", errs[0].Pos.Line, errs[0].Pos.Column, line, col, errs[0].Message)
	}
	if !strings.Contains(errs[0].Message, contains) {
		t.Errorf("message = %q, want it to contain %q", errs[0].Message, contains)
	}
}

// spec/dtl-go.md documents this layout for a pipeline split over several lines.
func TestParseExpression_ContinuesAfterATrailingOperator(t *testing.T) {
	src := "query(\"r\") |\nfilter(r => r.at > $start && r.id == \"s1\") |\nhead(100)\n"
	expr, errs := ParseExpression(src)
	assertNoErrors(t, errs)
	last, ok := expr.(*ast.PipeExpr)
	if !ok || last.Function != "head" {
		t.Fatalf("got %T, want the pipeline to end in head", expr)
	}
	if filter, ok := last.Input.(*ast.PipeExpr); !ok || filter.Function != "filter" {
		t.Errorf("the filter stage was lost: %T", last.Input)
	}
}

// These forms end by taking the line break, so an operator on the next line
// still joins them. spec/dtl-go.md names them as the exceptions.
func TestParseExpression_LeadingOperatorAfterIfMatchForAndBlocks(t *testing.T) {
	for _, src := range []string{
		"for x in xs:\n  x\nand c",
		"for x in xs:\n  x\n| f()",
		"fn(x):\n  return x\nand c",
		"fn(x):\n  return x\n| f()",
		"if a then b\nand c",
		"if a then b\n| f()",
		"match a:\n  when _ => b\nand c",
	} {
		t.Run(src, func(t *testing.T) {
			_, errs := ParseExpression(src)
			assertNoErrors(t, errs)
		})
	}
	t.Run("not after an if with an else", func(t *testing.T) {
		_, errs := ParseExpression("if a then b else c\nand d")
		assertSingleError(t, errs, 2, 1, `"and"`)
	})
	t.Run("not after a for on one line", func(t *testing.T) {
		_, errs := ParseExpression("for x in xs: x\nand d")
		assertSingleError(t, errs, 2, 1, `"and"`)
	})
}

// Lines below a return are unreachable but allowed, as spec/dtl-go.md says.
func TestBlock_AllowsLinesAfterReturn(t *testing.T) {
	_, errs := Parse("fn f(a: any, b: any) -> any:\n  return a\n  b")
	assertNoErrors(t, errs)
	expr, errs := ParseExpression("fn(x): return x\ny")
	assertNoErrors(t, errs)
	lambda, ok := expr.(*ast.LambdaExpr)
	if !ok {
		t.Fatalf("got %T, want a lambda", expr)
	}
	if body, ok := lambda.Body.(*ast.BlockExpr); !ok || len(body.Stmts) != 2 {
		t.Errorf("body = %#v, want both lines inside the lambda", lambda.Body)
	}
	// An indented body ends with its indentation instead.
	_, errs = ParseExpression("fn(x):\n  return x\ny")
	assertSingleError(t, errs, 3, 1, `"y"`)
}

// Section 14 of spec/dtl-go.md shows how to write each form and what is an error.
// Its examples are run as they stand; a blank line separates longer ones.
func TestSpecExamplesOnWhereAnExpressionEnds(t *testing.T) {
	spec, err := os.ReadFile("../../../spec/dtl-go.md")
	if err != nil {
		t.Fatal(err)
	}
	specText := strings.ReplaceAll(string(spec), "\r\n", "\n")
	_, section, found := strings.Cut(specText, "\n### 14. ")
	if !found {
		t.Fatal("section 14 is gone")
	}
	section, _, _ = strings.Cut(section, "\n---\n")
	parses, fails := 0, 0
	for i, block := range strings.Split(section, "\n```\n") {
		if i%2 == 0 {
			continue // text
		}
		separator := "\n"
		if strings.Contains(block, "\n\n") {
			separator = "\n\n"
		}
		for _, example := range strings.Split(block, separator) {
			_, errs := ParseExpression(example)
			if wantError := strings.Contains(example, "-- error"); wantError != (len(errs) > 0) {
				t.Errorf("%q: errors = %v", example, errs)
			}
			if len(errs) > 0 {
				fails++
			} else {
				parses++
			}
		}
	}
	if parses < 4 || fails < 5 {
		t.Errorf("found %d examples that parse and %d errors", parses, fails)
	}
	// The forms the text gives in passing.
	for _, src := range []string{`not (role in blocked)`, `(rows | count()) > 3`, "if a then b\nand c"} {
		_, errs := ParseExpression(src)
		assertNoErrors(t, errs)
		if !strings.Contains(strings.ReplaceAll(section, "`, a new line and `", "\n"), src) {
			t.Errorf("%q is no longer in the section", src)
		}
	}
}

// Source that stops short takes the parser past its last token. Looking back
// from there for a suggestion must not run off the end.
func TestParse_TruncatedSourceDoesNotPanic(t *testing.T) {
	for _, src := range []string{`f(`, `f(-`, `f(a, `, `(`, `(a and`, `[`, `[a,`, `a[`, `a?.[`, `if`, `if a and`, `query(`, `xs | f(`, `NOT`, `(NOT`,
		`f(if`, `(if`, `[if`, `a[if`, `query(if`, `xs | f(if`, `if if`} {
		_, errs := ParseExpression(src)
		if src != "NOT" && len(errs) == 0 {
			t.Errorf("%q accepted", src)
		}
		if _, errs = Parse("fn f() -> any => " + src); src != "NOT" && len(errs) == 0 {
			t.Errorf("%q accepted in a function", src)
		}
	}
}

// Only let and use may share their line with a later statement. After any
// other one the value was computed and thrown away, so a check written on the
// same line as the return did nothing: `x.site == site return x.active`.
//
// The message must not say to start a new line: the check would still do
// nothing, and there would be no error left to say so.
func TestBlock_RejectsAStatementWhoseResultIsDropped(t *testing.T) {
	const (
		unusedCall = "; the value before it is not used"
		unused     = unusedCall + ", so a check there does not change the result unless it raises"
	)
	for _, tt := range []struct {
		name, body string
		line, col  int
		token      string
		hint       string
	}{
		{"a check", `a == b return c`, 2, 10, "return", unused},
		{"a pipeline", `a | f() return b`, 2, 11, "return", unusedCall},
		{"a call", `log(a) return a`, 2, 10, "return", unusedCall},
		{"an if", `if a then b return c`, 2, 15, "return", unused},
		{"a check that raises", `if a then raise "x" return c`, 2, 23, "return", unused},
		{"a match arm", "match a:\n    when 1 => b return c\n    when _ => c", 3, 17, "return", unused},
		{"a one-line for", `for x in a: x return b`, 2, 17, "return", unused},
		{"after a let on its own line", "let d = a\n  d == b return c", 3, 10, "return", unused},
		{"a raise", `raise "x" return a`, 2, 13, "return", unused},
		{"followed by let", `a == b let d = c`, 2, 10, "let", unused},
		{"followed by use", `f(a) use json`, 2, 8, "use", unusedCall},
		{"after a comment that ends on the line", "a == b {- one\n  two -} return c", 3, 10, "return", unused},
		{"after a let", `let d = a d == b return c`, 2, 13, "d", ""},
		{"no second statement", `a b`, 2, 5, "b", ""},
		{"a second return", `return a return b`, 2, 12, "return", ""},
	} {
		t.Run(tt.name, func(t *testing.T) {
			_, errs := Parse("fn f(a: any, b: any, c: any) -> any:\n  " + tt.body + "\n")
			if len(errs) == 0 {
				t.Fatal("accepted")
			}
			assertSingleError(t, errs[:1], tt.line, tt.col, "") // what is left of a match is an error too
			if want := `unexpected "` + tt.token + `" after statement` + tt.hint; errs[0].Message != want {
				t.Errorf("message = %q, want %q", errs[0].Message, want)
			}
			if found := removedAdvice.FindString(errs[0].Message); found != "" {
				t.Errorf("message = %q, want no advice such as %q", errs[0].Message, found)
			}
		})
	}
}

func TestLambdaBlock_RejectsAStatementWhoseResultIsDropped(t *testing.T) {
	for _, tt := range []struct {
		src       string
		line, col int
	}{
		{`filter(xs, fn(x): x.site == site return x.active)`, 1, 34},
		{`xs | filter(fn(x): x.site == site return x.active)`, 1, 35},
		{`xs | filter(fn(x): x.site == site return x.active) | head(1)`, 1, 35},
		{`fn(x): x.site == site return x.active`, 1, 23},
		{`map(xs, fn(x): let y = x let z = y f(z) return z)`, 1, 36},
		{"filter(xs, fn(x): x.site == site {- a\nb -} return x.active)", 2, 6},
		{"filter(xs, fn(x):\n  x.site == site return x.active\n)", 2, 18},
		{"filter(xs, fn(x) =>\n  let ok = x.a\n  ok return x.b\n)", 3, 6},
	} {
		t.Run(tt.src, func(t *testing.T) {
			_, errs := ParseExpression(tt.src)
			if len(errs) == 0 {
				t.Fatal("accepted")
			}
			assertSingleError(t, errs[:1], tt.line, tt.col, "after statement")

			wrapped := "fn f(xs: any, site: any) -> any:\n  return "
			if _, errs = Parse(wrapped + tt.src); len(errs) == 0 {
				t.Error("accepted inside a function")
			}
		})
	}
	for _, src := range []string{
		"filter(xs, fn(x): x.site == site\nreturn x.active)",
		`filter(xs, fn(x): return (x.site == site) and (x.active))`,
		`fn(x): let y = x * 2 return y + 1`,
		`fn(x): use json return f(x)`,
		`fn(x): use json let y = f(x) use text return g(y)`,
		"fn(x): let y = x {- a\nb -} return y",
		"fn(x): return x\ny",
	} {
		t.Run(src, func(t *testing.T) {
			_, errs := ParseExpression(src)
			assertNoErrors(t, errs)
		})
	}
}
