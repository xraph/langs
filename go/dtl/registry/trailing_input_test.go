package registry

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"reflect"
	"regexp"
	"runtime"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/xraph/langs/go/dtl/executor"
	"github.com/xraph/langs/go/dtl/parser"
)

// Hosts compile standalone expressions as filters and access rules, so an
// expression must never be accepted with part of it missing.
func TestStandaloneExpressionRejectsTrailingInput(t *testing.T) {
	r := New(Config{})
	for _, src := range []string{
		`user.site == site AND active`,
		`site == home garbage here`,
		`role not in blocked`,
		`user.has("admin")`,
	} {
		t.Run(src, func(t *testing.T) {
			if _, err := r.CompileExpr(src); err == nil || !strings.Contains(err.Error(), "parse error: line 1, col ") {
				t.Errorf("CompileExpr error = %v, want a positioned parse error", err)
			}
			if ids, err := r.FreeIdentifiers(src); err == nil {
				t.Errorf("FreeIdentifiers = %v, want a parse error", ids)
			}
		})
	}
}

func TestStandaloneExpressionKeepsEveryOperand(t *testing.T) {
	r := New(Config{})
	vars := map[string]any{"site": "a", "home": "a", "active": false}
	for src, want := range map[string]any{
		"site == home and active\n-- the rule\n": false,
		"site == home and not active\n":          true,
		"not (site in [home])":                   false,
		`"{site}{home}"`:                         "aa",
	} {
		t.Run(src, func(t *testing.T) {
			ce, err := r.CompileExpr(src)
			if err != nil {
				t.Fatal(err)
			}
			got, err := ce.Eval(context.Background(), vars)
			if err != nil {
				t.Fatal(err)
			}
			if got != want {
				t.Errorf("got %v, want %v", got, want)
			}
		})
	}
}

// `c` is a declared parameter, so the compiler had nothing to object to and
// the function answered `a == b`.
func TestFunctionBodyRejectsTrailingInput(t *testing.T) {
	src := "fn allowed(a: any, b: any, c: any) -> bool:\n  return a == b c"
	r := New(Config{})
	if err := r.Register("t::allowed", src); err == nil {
		t.Error("Register accepted a body with trailing input")
	}
	if _, err := r.ExecuteInline(context.Background(), src, nil); err == nil {
		t.Error("ExecuteInline accepted a body with trailing input")
	}
	if res := r.Validate(src); res.Valid {
		t.Error("Validate accepted a body with trailing input")
	}
}

// A stored function can stop parsing when the language gets stricter. Calling
// it "not defined" would send its owner looking for a missing function.
func TestStoredFunctionReportsWhyItDoesNotLoad(t *testing.T) {
	const wantErr = `parse error: line 2, col 12: unexpected "b" after statement`
	sources := map[string]string{
		"app::g":     "fn g(a: any, b: any) -> any:\n  return a b",
		"app::upper": "fn upper(a: any, b: any) -> any:\n  return a b",
		"app::wrong": "fn wrong() -> any => missing_name",
		"app::calls": "fn calls() -> any => g(1, 2)",
	}
	r := New(Config{})
	r.SetLoader(func(_ context.Context, name string) (string, error) {
		switch name {
		case "app::down":
			return "", errors.New("store unavailable")
		default:
			return sources[name], nil // no source: the name is unknown
		}
	})
	ctx := context.Background()

	expectErr := func(t *testing.T, err error, wants ...string) {
		t.Helper()
		for _, want := range wants {
			if err == nil || !strings.Contains(err.Error(), want) {
				t.Errorf("error = %v, want it to contain %q", err, want)
			}
		}
	}

	t.Run("called from an expression", func(t *testing.T) {
		ce, err := r.CompileExpr(`app::g(1, 2)`)
		if err != nil {
			t.Fatal(err)
		}
		_, err = ce.Eval(ctx, nil)
		expectErr(t, err, `"app::g"`, wantErr)
	})
	t.Run("executed by name", func(t *testing.T) {
		_, err := r.Execute(ctx, "app::g", nil)
		expectErr(t, err, `"app::g"`, wantErr)
	})
	t.Run("a compile error", func(t *testing.T) {
		_, err := r.Execute(ctx, "app::wrong", nil)
		expectErr(t, err, `"app::wrong"`, "compile error: ", "missing_name")
	})
	// The pack's own upper is the one meant. Falling through to the builtin
	// would quietly run something else.
	t.Run("reached through use", func(t *testing.T) {
		_, err := r.ExecuteInline(ctx, "fn f() -> any:\n  use app\n  return upper(\"x\")", nil)
		expectErr(t, err, `"app::upper"`, `unexpected "b" after statement`)
	})
	t.Run("called by a sibling without its namespace", func(t *testing.T) {
		_, err := r.Execute(ctx, "app::calls", nil)
		expectErr(t, err, `"app::g"`, wantErr)
	})
	t.Run("GetCompiled still says no", func(t *testing.T) {
		if cf, ok := r.GetCompiled(ctx, "app::g"); ok || cf != nil {
			t.Errorf("got %v, %v", cf, ok)
		}
	})
	for _, name := range []string{"app::nothing", "app::down"} {
		t.Run("unknown "+name, func(t *testing.T) {
			_, err := r.Execute(ctx, name, nil)
			expectErr(t, err, "not found in registry")
		})
	}
	// `use app` also tries app:app::lower and app::lower, which have no source.
	t.Run("an unknown name falls through to the builtin", func(t *testing.T) {
		res, err := r.ExecuteInline(ctx, "fn f() -> any:\n  use app\n  return lower(\"X\")", nil)
		if err != nil || res.Value != "x" {
			t.Errorf("got %v, %v", res, err)
		}
	})
}

// The second half of a rule must not vanish into the comment above it.
func TestStandaloneExpressionAfterBareCRComment(t *testing.T) {
	ce, err := New(Config{}).CompileExpr("site == \"a\" and -- only mine\ractive")
	if err != nil {
		t.Fatal(err)
	}
	got, err := ce.Eval(context.Background(), map[string]any{"site": "a", "active": false})
	if err != nil || got != false {
		t.Errorf("got %v, %v, want false", got, err)
	}
	if _, err := New(Config{}).CompileExpr("site == \"a\" -- only mine\rand active"); err == nil {
		t.Error("a line starting with and was accepted")
	}
}

// Calls that arrive while the function is loading share that load's outcome.
func TestStoredFunctionLoadErrorReachesEveryWaiter(t *testing.T) {
	entered, release := make(chan struct{}, 2), make(chan struct{})
	r := New(Config{})
	r.SetLoader(func(context.Context, string) (string, error) {
		entered <- struct{}{}
		<-release
		return "fn g(a: any, b: any) -> any:\n  return a b", nil
	})
	errs := make(chan error, 2)
	call := func() {
		_, err := r.Execute(context.Background(), "app::g", nil)
		errs <- err
	}
	go call()
	<-entered
	go call()
	time.Sleep(20 * time.Millisecond) // let the second call join the first
	close(release)
	for range 2 {
		if err := <-errs; err == nil || !strings.Contains(err.Error(), "parse error: ") {
			t.Errorf("error = %v, want the parse error", err)
		}
	}
}

// The site check used to be evaluated and ignored, which let through the row
// from the other site.
func TestFilterCannotDropACheckOnTheSameLine(t *testing.T) {
	r := New(Config{})
	if _, err := r.CompileExpr(`rows | filter(fn(x): x.site == site return x.active)`); err == nil {
		t.Error("accepted a filter that ignores its first check")
	}
	ce, err := r.CompileExpr(`rows | filter(fn(x): return (x.site == site) and (x.active)) | count()`)
	if err != nil {
		t.Fatal(err)
	}
	got, err := ce.Eval(context.Background(), map[string]any{"site": "a", "rows": []any{
		map[string]any{"site": "a", "active": true},
		map[string]any{"site": "a", "active": false},
		map[string]any{"site": "b", "active": true},
	}})
	if err != nil {
		t.Fatal(err)
	}
	if got != int64(1) {
		t.Errorf("got %v (%T), want 1", got, got)
	}
}

// The commit that made the left forms errors tells authors to write the right
// ones. They have to give the result that the left ones look like.
func TestReplacementsGiveTheIntendedResult(t *testing.T) {
	r := New(Config{})
	rows := []any{map[string]any{"site": "s1", "active": true}, map[string]any{"site": "s1", "active": false},
		map[string]any{"site": "s2", "active": true}}
	vars := map[string]any{"a": true, "b": false, "x": 2, "y": []any{1, 3}, "low": 1, "high": 3, "xs": rows, "site": "s1"}
	for _, tt := range []struct {
		old, replacement string
		want             any
	}{
		{`a AND b`, `a and b`, false},
		{`a == NOT b`, `a == (not b)`, true},
		{`x not in y`, `not (x in y)`, true},
		{`low < x < high`, `low < x and x < high`, true},
		{`"x".upper()`, `upper("x")`, "X"},
		{`xs | count() > 3`, `(xs | count()) > 3`, false},
		{"xs\n| count()", "xs |\ncount()", int64(3)},
		{"a\nand b", "a and\nb", false},
		{`xs | filter(fn(x): x.site == site return x.active) | count()`,
			`xs | filter(fn(x): return (x.site == site) and (x.active)) | count()`, int64(1)},
		{`x | (fn(x): let y = x * 2 y + 1)`, `x | (fn(x): let y = x * 2 return y + 1)`, int64(5)},
	} {
		t.Run(tt.old, func(t *testing.T) {
			if _, errs := parser.ParseExpression(tt.old); len(errs) == 0 {
				t.Error("the old form is accepted")
			}
			ce, err := r.CompileExpr(tt.replacement)
			if err != nil {
				t.Fatal(err)
			}
			if got, err := ce.Eval(context.Background(), vars); err != nil || !reflect.DeepEqual(got, tt.want) {
				t.Errorf("%s = %v (%T), %v, want %v", tt.replacement, got, got, err, tt.want)
			}
		})
	}
	// These need a function around them.
	const head = "fn f(a: any, x: any) -> any:\n  "
	for _, tt := range []struct{ old, replacement string }{
		{`raise "x" return a`, `raise "x"`},
		{`use json f(x)`, `use json return f(x)`},
		{`log(x) return x`, "log(x)\n  return x"},
		{`foo(x) bar(x)`, "foo(x)\n  bar(x)"},
		{"foo(x) {- one\n  two -} bar(x)", "foo(x) {- one\n  two -}\n  bar(x)"},
	} {
		if _, errs := parser.Parse(head + tt.old); len(errs) == 0 {
			t.Errorf("%q: the old form is accepted", tt.old)
		}
		if _, errs := parser.Parse(head + tt.replacement); len(errs) > 0 {
			t.Errorf("%q: %v", tt.replacement, errs)
		}
	}
}

// The parser's own tests compare syntax trees. This one looks at results: a rule
// with its one word corrected decides as its author meant, for every input.
func TestFollowedCorrectionKeepsTheMeaning(t *testing.T) {
	r := New(Config{})
	eval := func(t *testing.T, src string, vars map[string]any) any {
		t.Helper()
		ce, err := r.CompileExpr(src)
		if err != nil {
			t.Fatal(err)
		}
		v, err := ce.Eval(context.Background(), vars)
		if err != nil {
			t.Fatalf("%s: %v", src, err)
		}
		return v
	}
	sameResults := func(t *testing.T, got, want string) bool {
		t.Helper()
		for _, role := range []string{"admin", "guest"} {
			for bits := range 4 {
				vars := map[string]any{"role": role, "roles": []any{"admin"}, "ok": bits&1 != 0, "mine": bits&2 != 0}
				if !reflect.DeepEqual(eval(t, got, vars), eval(t, want, vars)) {
					return false
				}
			}
		}
		return true
	}
	for _, tt := range []struct{ src, word, meant string }{
		{`NOT role != "admin"`, "NOT", `role == "admin"`},
		{`ok and NOT role == "guest"`, "NOT", `ok and (role != "guest")`},
		{`NOT role in roles`, "NOT", `not (role in roles)`},
		{`role IN roles`, "IN", `(role in roles)`},
		{`role + "" IN roles`, "IN", `(role + "") in roles`},
		{`ok == (role IN roles)`, "IN", `ok == (role in roles)`},
		{`ok or mine AND role == "admin"`, "AND", `ok or (mine and (role == "admin"))`},
		{`if ok OR mine then 1 else 2`, "OR", `if (ok or mine) then 1 else 2`},
	} {
		t.Run(tt.src, func(t *testing.T) {
			op := strings.ToLower(tt.word)
			_, errs := parser.ParseExpression(tt.src)
			if want := `did you mean "` + op + `" instead of "` + tt.word + `"?`; len(errs) == 0 || !strings.HasSuffix(errs[0].Message, want) {
				t.Fatalf("errors = %v, want %s", errs, want)
			}
			if !sameResults(t, strings.Replace(tt.src, tt.word, op, 1), tt.meant) {
				t.Errorf("the corrected rule does not decide like %s", tt.meant)
			}
		})
	}
	// Each of these parses in lower case and then decides differently from
	// what may have been meant, so there is no correction.
	for _, tt := range []struct{ src, word, meant string }{
		{`if mine then ok else ok OR mine`, "OR", `(if mine then ok else ok) or mine`},
		{`ok ?? true AND mine`, "AND", `(ok ?? true) and mine`},
	} {
		t.Run(tt.src, func(t *testing.T) {
			_, errs := parser.ParseExpression(tt.src)
			if len(errs) == 0 || !strings.HasSuffix(errs[0].Message, "; DTL's operators are lower case") {
				t.Errorf("errors = %v, want the cause and no correction", errs)
			}
			if sameResults(t, strings.Replace(tt.src, tt.word, strings.ToLower(tt.word), 1), tt.meant) {
				t.Error("both readings decide the same, so this case shows nothing")
			}
		})
	}
}

// A correction must not open a rule. The two sides of the word have to decide
// something, and what they decide has to reach the result.
func TestNoCorrectionThatIgnoresACheck(t *testing.T) {
	r := New(Config{})
	vars := map[string]any{"role": "guest", "level": 1, "site": "s1", "xs": []any{
		map[string]any{"site": "s1", "active": true, "blocked": false, "n": 1},
		map[string]any{"site": "s2", "active": true, "blocked": true, "n": 2},
	}}
	for _, tt := range []struct {
		src, word string
		dropped   bool
		opened    any // what the rule gives in lower case
	}{
		{`role == "admin" OR "owner"`, "OR", false, true},
		{`role in ["admin"] OR "owner"`, "OR", false, true},
		{`level == 9 Or 8`, "Or", false, true},
		{`role == "admin" OR role == "owner" or "editor"`, "OR", false, true},
		{`role == "admin" or role == "owner" OR ("editor")`, "OR", false, true},
		{"xs | filter(fn(x):\n  x.site == site AND x.active\n  return x.n > 0\n) | count()", "AND", true, int64(2)},
		{"xs | filter(fn(x):\n  let ok = x.active\n  NOT x.blocked\n  return ok\n) | count()", "NOT", true, int64(2)},
		{"xs | filter(fn(x): x.site == site AND x.active return x.n > 0) | count()", "AND", true, nil},
		{"xs | filter(fn(x):\n  let ok = x.site == site AND x.active\n  return x.n > 0\n) | count()", "AND", true, int64(2)},
	} {
		t.Run(tt.src, func(t *testing.T) {
			_, errs := parser.ParseExpression(tt.src)
			if len(errs) == 0 || strings.Contains(errs[0].Message, "did you mean") ||
				strings.Contains(errs[0].Message, "the value of this statement is not used") != tt.dropped {
				t.Errorf("errors = %v, want no correction, dropped = %v", errs, tt.dropped)
			}
			if tt.opened == nil {
				return // it does not parse in lower case either
			}
			ce, err := r.CompileExpr(strings.Replace(tt.src, tt.word, strings.ToLower(tt.word), 1))
			if err != nil {
				t.Fatal(err)
			}
			if got, err := ce.Eval(context.Background(), vars); err != nil || got != tt.opened {
				t.Errorf("in lower case it gives %v, %v, so this case shows nothing", got, err)
			}
		})
	}
}

// A name is no check either when the source says that it holds a text, a number
// or a list. Where nothing is offered, the rule in lower case lets a guest in.
func TestNoCorrectionOnANameWithAKnownValue(t *testing.T) {
	const f, g = "fn f(role: string, ", "\nfn f(role: string, a: any) -> any => role == \"admin\" "
	none := []string{
		f + `owner: string) -> bool => role == "admin" OR owner`,
		f + `owner: string) -> bool => role == "admin" OR (owner)`,
		f + `owner: string) -> bool => role == "admin" OR role == "x" or owner`,
		f + `owner: string) -> bool => role == "admin" OR (owner ?? false)`,
		f + `empty: string[]) -> bool => role == "admin" OR empty`,
		f + `n: Int) -> bool => role == "admin" OR n`,
		f + `at: datetime) -> bool => role == "admin" OR at`,
		f + `m: object) -> bool => role == "admin" OR m`,
		f + `m: Unknown) -> bool => role == "admin" OR m`,
		f + `...many: bool) -> bool => role == "admin" OR many`,
		f + `xs: string[]) -> bool => role == "admin" OR xs[0]`,
		f + `xs: string[]) -> any => xs | map(x => role == "admin" OR x)`,
		f + `xs: string[]) -> any => for x in xs: (role == "admin" OR x)`,
		f + `a: any) -> any => for x in ["x"]: (role == "admin" OR x == "x")`,
		f + `a: any) -> any => ["x"] | map(x => role == "admin" OR x == "x")`,
		f + `a: any) -> any => "x" | (x => role == "admin" OR x == "x")`,
		f + `a: any) -> any => [{k: "x", j: a}] | map(x => role == "admin" OR x.k)`,
		f + `empty: any) -> any => for x, n in empty: (role == "admin" OR n)`,
		"type F = bool\n" + f + `xs: F[]) -> bool => role == "admin" OR xs`,
		f + `u: record { name?: string }) -> bool => role == "admin" OR u.name`,
		f + `u: record { name?: string }) -> bool => role == "admin" OR u["name"]`,
		"type U = record { name: string }\n" + f + `u: U) -> bool => role == "admin" OR u.name`,
		"type L = string[]\n" + f + `xs: L) -> bool => role == "admin" OR xs[0]`,
		"type U = record { sub: record { name: string } }\n" + f + `us: U[]) -> bool => role == "admin" OR us[0].sub.name`,
		f + `owner: any = "x") -> bool => role == "admin" OR owner`,
		f + "a: any) -> bool:\n  let owner = \"owner\"\n  return role == \"admin\" OR owner",
		f + "a: any) -> bool:\n  let owner = {k: a}\n  return role == \"admin\" OR owner",
		f + "a: any) -> bool:\n  let owner = {k: \"x\", j: a}\n  return role == \"admin\" OR owner.k",
		f + "a: any) -> bool:\n  let owner = a or \"x\"\n  return role == \"admin\" OR owner",
		f + "a: any) -> bool:\n  let owner = if a then \"x\" else \"y\"\n  return role == \"admin\" OR owner",
		f + "a: any) -> bool:\n  let one = 1\n  return role == \"admin\" OR one == 1",
		f + "a: any) -> bool:\n  let is = (x => x)\n  return role == \"admin\" OR is",
		f + "a: any) -> bool:\n  let is = (x => \"x\")\n  return role == \"admin\" OR is(a)",
		f + "a: any) -> bool:\n  let is = (x => role == \"admin\" OR x)\n  return is(\"x\")",
		f + "a: any) -> bool:\n  let is = fn(x):\n    let y = x\n    return \"x\"\n  return role == \"admin\" OR is(a)",
		f + "owner: string) -> bool:\n  let x = owner\n  let y = x\n  return role == \"admin\" OR y",
		f + "xs: string[]) -> bool:\n  let ys = xs\n  return role == \"admin\" OR ys[0]",
		f + "a: any) -> bool:\n  let is = (x => role == \"admin\" OR x == \"x\")\n  return is(\"x\")",
		f + "a: any) -> bool:\n  let is = (x => \"x\")\n  return role == \"admin\" OR is(a) == \"x\"",
		f + "a: any) -> bool:\n  let is = (x => \"x\")\n  return role == \"admin\" OR (a | is()) == \"x\"",
		f + "a: any) -> bool:\n  let is = (x => \"x\")\n  let same = is\n  return role == \"admin\" OR same(a)",
		f + "a: any) -> bool:\n  let is = (x => role == \"admin\" OR x)\n  let same = is\n  return same(\"x\")",
		f + "a: any) -> bool:\n  let is = (x => role == \"admin\" OR x)\n  let other = fn(z):\n    let is = (y => a)\n    return is(z)\n  return is(\"x\")",
		"fn g(role: any, x: any) -> any => as_bool((role == \"admin\" OR x))\nfn f(role: any) -> any => g(role, \"x\")",
		"fn call(p: any, x: any) -> any => [x] | map(p)\n" + f + "a: any) -> any => call(x => role == \"admin\" OR x, \"x\")",
		"fn g(x: any) -> string => x" + g + "OR g(a)",
		"fn g(x: any) -> any => \"{x}\"" + g + "OR g(a)",
		"fn g(x: any) -> any:\n  return \"{x}\"" + g + "OR (a | g())",
		"fn g(role: any, x: any) -> any => (role == \"admin\" OR x)\nfn f(role: string) -> any => g(role, \"x\")",
		"fn g(role: any, x: any) -> any => (role == \"admin\" OR x)\nfn f(role: string) -> any => role | g(\"x\")",
		// The name is defined again further in, or was further out.
		f + `owner: any) -> any => ["x"] | map(owner => role == "admin" OR owner)`,
		f + `owner: any) -> any => ("x" | (owner => role == "admin" OR owner))`,
		f + "owner: any) -> any:\n  return let owner = \"x\" in (role == \"admin\" OR owner)",
		f + "owner: string) -> any:\n  let get = fn(a):\n    let owner = a\n    return owner\n  return role == \"admin\" OR owner",
		f + "xs: string[]) -> any:\n  let same = (x => role == \"admin\" OR x)\n  return xs | map(same)",
	}
	const h = "fn f(role: any, ok: bool, owner: any, u: any, level: int, roles: string[]) -> any"
	offered := []string{
		h + ` => role == "admin" OR owner`,
		h + ` => role == "admin" OR ok`,
		h + ` => role == "admin" OR level == 9`,
		h + ` => role == "admin" OR u.ok`,
		h + ` => role == "admin" OR u["ok"]`,
		h + ` => role == "admin" OR (owner ?? false)`,
		h + ` => role IN roles`,
		h + ` => ([owner] | map(o => role == "admin" OR u.ok))[0]`,
		h + ":\n  let roles2 = [\"admin\", \"owner\"]\n  return role IN roles2",
		h + ` => [ok] | reduce(0, (n, x) => role == "admin" OR u.ok)`,
		"fn f(role: any, us: any) -> any => us | reduce(0, (n, x) => role == \"admin\" OR x.ok)",
		h + ":\n  let min = 5\n  return role == \"admin\" OR level > min",
		h + ":\n  let good = level > 5\n  return role == \"admin\" OR good",
		h + ":\n  let good = owner\n  return role == \"admin\" OR good",
		"fn g(x: any) -> bool => x\n" + h + ` => role == "admin" OR g(ok)`,
		"type U = record { name: string, ok: bool }\nfn f(role: string, u: U) -> bool => role == \"admin\" OR u.ok",
	}
	guest := map[string]any{"role": "guest", "a": true, "owner": "owner", "n": 5, "at": "2024-01-01", "m": map[string]any{"k": 1},
		"u": map[string]any{"name": "x", "ok": false}, "xs": []any{"x"}, "us": []any{map[string]any{"ok": false, "sub": map[string]any{"name": "x"}}}, "empty": []any{"x", "x"}, "many": []any{false}, "level": 1, "ok": false,
		"roles": []any{"admin"}}
	member := maps.Clone(guest)
	member["role"], member["level"], member["ok"], member["u"] = "admin", 9, true, map[string]any{"name": "x", "ok": true}
	guestWithoutOwner := maps.Clone(guest)
	guestWithoutOwner["owner"] = false

	word := regexp.MustCompile(`\b(OR|IN)\b`)
	run := func(t *testing.T, src string, args map[string]any) any {
		t.Helper()
		r := New(Config{})
		if err := r.Register("t::f", word.ReplaceAllStringFunc(src, strings.ToLower)); err != nil {
			t.Fatalf("%q: %v", src, err)
		}
		tree, errs := parser.Parse(word.ReplaceAllStringFunc(src, strings.ToLower))
		if len(errs) > 0 {
			t.Fatalf("%q: %v", src, errs)
		}
		known := map[string]any{}
		for _, param := range tree.Params {
			known[param.Name] = args[param.Name]
			if param.Default != nil {
				delete(known, param.Name)
			}
		}
		res, err := r.Execute(context.Background(), "t::f", known)
		if err != nil {
			t.Fatalf("%q: %v", src, err)
		}
		if list, ok := res.GetValue().([]any); ok {
			return list[len(list)-1]
		}
		return res.GetValue()
	}
	for _, src := range none {
		if _, errs := parser.Parse(src); len(errs) == 0 || !strings.HasSuffix(errs[0].Message, "lower case") {
			t.Errorf("%q: errors = %v, want no correction", src, errs)
		}
		if got := run(t, src, guest); got != true {
			t.Errorf("%q gives %v for a guest in lower case, so this case shows nothing", src, got)
		}
	}
	for _, src := range offered {
		if _, errs := parser.Parse(src); len(errs) == 0 || !strings.Contains(errs[0].Message, "did you mean") {
			t.Errorf("%q: errors = %v, want a correction", src, errs)
		}
		if in, out := run(t, src, member), run(t, src, guestWithoutOwner); in != true || out != false {
			t.Errorf("%q gives %v for a member and %v for a guest", src, in, out)
		}
	}
	// Nothing is ever found in a text or a number.
	for _, src := range []string{
		f + "owner: string) -> bool => role IN owner",
		f + "owner: String) -> bool => role IN owner",
		f + "u: record { name: string }) -> bool => role IN u.name",
		f + "xs: string[]) -> any => xs | map(x => role IN x)",
		f + "xs: string[]) -> any => role IN xs[0]",
		f + "xs: any) -> any => for x, n in xs: (role IN n)",
		f + "a: any) -> any => [\"x\"] | map(x => role IN x)",
		f + "a: any) -> bool => role IN role.x",
		f + "a: any) -> bool => a OR role.x",
		f + "a: any) -> bool => a OR role[\"x\"]",
		f + "xs: any) -> any => for x, n in xs: (a OR n.x == 1)",
		f + "a: any) -> bool:\n  let owner = \"owner\"\n  return role IN owner",
		f + "a: any) -> bool:\n  let none = []\n  return role IN none",
	} {
		if _, errs := parser.Parse(src); len(errs) == 0 || !strings.HasSuffix(errs[0].Message, "lower case") {
			t.Errorf("%q: errors = %v, want no correction", src, errs)
		}
	}
}

// What a message says about a dropped check has to be true also where the check
// decides whether something is called.
func TestDroppedCheckThatDecidesACall(t *testing.T) {
	const head, says = "fn f(a: any, b: any) -> any:\n  ", "does not change the result unless it raises"
	calls := 0
	r := New(Config{})
	r.RegisterBuiltin("audit", &executor.BuiltinFunc{Name: "audit", MinArgs: 1, MaxArgs: 1,
		Fn: func([]any) (any, error) { calls++; return calls, nil }})
	if err := r.Register("t::f", head+"if a and b then audit(1) else null\n  return audit(1)"); err != nil {
		t.Fatal(err)
	}
	for i, want := range []int{1, 3} { // two calls more when b holds
		if res, err := r.Execute(context.Background(), "t::f", map[string]any{"a": true, "b": i == 1}); err != nil || res.GetValue() != want {
			t.Errorf("result = %v, %v, want %d: here the check does change it", res.GetValue(), err, want)
		}
	}
	for _, tt := range []struct {
		body string
		says bool
	}{
		{"if a AND b then audit(1) else null\n  return 1", false},
		{"if a AND b then (1 | audit()) else null\n  return 1", false},
		{"let x = audit(a AND b)\n  return 1", false},
		{"if a then audit(1) else null return 1", false},
		{"1 | audit() return 1", false},
		{"query(\"x\") return 1", false},
		{"if a AND b then 1 else null\n  return 1", true},
		{"if a AND b then raise \"x\" else null\n  return 1", true},
		{"let x = a AND b\n  return 1", true},
		{"a == b return 1", true},
	} {
		_, errs := parser.Parse(head + tt.body)
		if len(errs) == 0 || !strings.Contains(errs[0].Message, "is not used") || strings.Contains(errs[0].Message, says) != tt.says {
			t.Errorf("%q: errors = %v, want %q = %v", tt.body, errs, says, tt.says)
		}
	}
}

// Rules are put together here from checks, flags and constants, and each has one
// word in upper case. Whatever correction is offered is followed, and the rule
// then has to decide like one in which every side is a check on something of its
// own. A constant side cannot, and neither can a rule whose value is dropped.
func TestFollowedCorrectionsUseEveryCheck(t *testing.T) {
	// Side i is true when bit i is set. The constants do not follow theirs.
	checks := []string{`s# == "x"`, `n# < 5`, `s# in roles`, `a#`, `m.a#`, `is(a#)`, `(a# ?? false)`, `(a# | is())`}
	constants := []string{
		`"x"`, `""`, `1`, `0`, `-1`, `1 + 2`, `true`, `false`, `null`, `nil`, `TRUE`, `[]`, `["x"]`, `{}`, `{k: 1}`, `("x")`, `(("x"))`,
		`"{s0}t"`, `[s0]`, `(v => v)`, `is(true)`, `1 == 1`, `"x" in ["x"]`, `"x" ?? a0`, `[true][0]`, `(true | is())`,
		`s0 in "x"`, `s0 in 5`, `s0 in []`, `(a0 or a1) in roles`, `(a0 or a1) == 5`, `(v => v) == a0`,
	}
	type rule struct {
		src  string // A, B and C are the sides
		want func(a, b, c bool) bool
	}
	rules := []rule{
		{`A and B`, func(a, b, _ bool) bool { return a && b }},
		{`A or B`, func(a, b, _ bool) bool { return a || b }},
		{`not A`, func(a, _, _ bool) bool { return !a }},
		{`A and not B`, func(a, b, _ bool) bool { return a && !b }},
		{`A and (not B)`, func(a, b, _ bool) bool { return a && !b }},
		{`not A or B`, func(a, b, _ bool) bool { return !a || b }},
		{`A or B or C`, func(a, b, c bool) bool { return a || b || c }},
		{`A and B or C`, func(a, b, c bool) bool { return a && b || c }},
		{`A or B and C`, func(a, b, c bool) bool { return a || b && c }},
		{`(A or B) and C`, func(a, b, c bool) bool { return (a || b) && c }},
		{`A and ((B or C))`, func(a, b, c bool) bool { return a && (b || c) }},
		{`(A and B) == (C)`, func(a, b, c bool) bool { return (a && b) == c }},
	}
	// Every other wrapper loses what the rule gives, or part of it.
	wrappers := []struct {
		src  string
		used bool
	}{
		{`%`, true},
		{`is(%)`, true},
		{`{k: %}`, true},
		{`if % then 1 else 2`, true},
		{`xs | filter(x => %) | count()`, true},
		{"xs | filter(fn(x): return %) | count()", true},
		{"xs | filter(fn(x):\n  let ok = %\n  return ok\n) | count()", true},
		{"xs | filter(fn(x):\n  let ok = %\n  let v = ok\n  v\n) | count()", true},
		{"xs | filter(fn(x):\n  %\n  return x\n) | count()", false},
		{"xs | filter(fn(x):\n  let ok = %\n  return x\n) | count()", false},
		{"xs | filter(fn(x):\n  let ok = %\n  let v = ok\n  return x\n) | count()", false},
		{"xs | filter(fn(x):\n  let ok = %\n  let ok = x\n  return ok\n) | count()", false},
		{"xs | filter(fn(x):\n  let ok = %\n  return [x] | (ok => ok)\n) | count()", false},
		{"xs | filter(fn(x):\n  is(%)\n  return x\n) | count()", false},
		{"xs | filter(fn(x):\n  return x\n  %\n) | count()", false},
		{"xs | filter(fn(x):\n  xs | map(fn(y):\n    return %\n  )\n  return x\n) | count()", false},
		{"xs | filter(fn(x):\n  match x:\n    when true => is(%)\n    when _ => x\n  return x\n) | count()", false},
		{"match 5:\n  when 1 => is(%)\n  when _ => 2", false},
		{"match a0:\n  when _ => 1\n  when true => is(%)", false},
		{`if true then 1 else is(%)`, false},
		{`"x" ?? is(%)`, false},
		{`[1, %][0]`, false},
		{`{k: %, k: 1}`, false},
		{`{k: %, j: 1}.j`, false},
		{`(%) == 5`, false},
		{`(%) in roles`, false},
		{`"k" in {k: %}`, false},
		{`{k: %, ...{k: 1}}`, false},
		{`if "{%}" then 1 else 2`, false},
		{`for x in xs: is(%)`, true},
		{`for x in []: is(%)`, false},
		{`for x in [is(%)]: 1`, false},
		{"xs | filter(fn(x):\n  let ok = %\n  return if ok then x else false\n) | count()", true},
		{"xs | filter(fn(x):\n  let ok = %\n  return ok or \"x\"\n) | count()", false},
		{"xs | filter(fn(x):\n  let ok = %\n  return \"x\" ?? ok\n) | count()", false},
		{"xs | map(fn(x):\n  let ok = %\n  return {k: ok, k: 1}\n)", false},
		{"xs | map(fn(x):\n  let ok = %\n  return ok == 5\n)", false},
	}

	// All of it takes minutes. Prime steps take an even sample, with more of
	// the rules that have only checks.
	const step, checksStep = 499, 13

	sources := map[string]string{"is": "fn is(v: any) -> any => v"}
	r := New(Config{})
	r.SetLoader(sourceLoader(sources, nil))
	var envs [8]map[string]any
	for bits := range envs {
		vars := map[string]any{"roles": []any{"x"}, "xs": []any{true}}
		flags := map[string]any{}
		for i := range 3 {
			side, on := fmt.Sprint(i), bits>>i&1 != 0
			vars["a"+side], flags["a"+side] = on, on
			vars["s"+side], vars["n"+side] = "y", 9
			if on {
				vars["s"+side], vars["n"+side] = "x", 1
			}
		}
		vars["m"] = flags
		envs[bits] = vars
	}
	results := func(t *testing.T, src string) (out [8]string) {
		t.Helper()
		ce, err := r.CompileExpr(src)
		if err != nil {
			t.Fatalf("%q: %v", src, err)
		}
		for bits, vars := range envs {
			v, err := ce.Eval(context.Background(), vars)
			out[bits] = fmt.Sprintf("%v, %v", v, err)
		}
		return out
	}

	word := regexp.MustCompile(`\b(and|or|not|in)\b`)
	sides := append(slices.Clone(checks), constants...)
	n, offered, refused := 0, 0, 0
	for _, w := range wrappers {
		t.Run(w.src, func(t *testing.T) {
			before, after, _ := strings.Cut(w.src, "%")
			for _, rule := range rules {
				used := 1 + strings.Count(rule.src, "B") + strings.Count(rule.src, "C")
				total := 1
				for range used {
					total *= len(sides)
				}
				for pick := range total {
					n++
					onlyChecks := pick%len(sides) < len(checks) && pick/len(sides)%len(sides) < len(checks) && pick/len(sides)/len(sides) < len(checks)
					if n%step != 0 && (!onlyChecks || n%checksStep != 0) {
						continue
					}
					src := rule.src
					for i, name := range []string{"A", "B", "C"}[:used] {
						side := sides[pick%len(sides)]
						pick /= len(sides)
						src = strings.Replace(src, name, strings.ReplaceAll(side, "#", fmt.Sprint(i)), 1)
					}
					if strings.HasSuffix(src, "== (true)") || strings.HasSuffix(src, "== (false)") {
						continue // a comparison like any other
					}
					for _, at := range word.FindAllStringIndex(src, -1) {
						miscased := before + src[:at[0]] + strings.ToUpper(src[at[0]:at[1]]) + src[at[1]:] + after
						_, errs := parser.ParseExpression(miscased)
						if len(errs) == 0 {
							continue // NOT (a) is a call
						}
						if !strings.Contains(errs[0].Message, "did you mean") {
							refused++
							inLet := strings.Contains(before, "let") && strings.Contains(src, " in ")
							if w.used && onlyChecks && !inLet { // there `in` could end the let
								t.Errorf("%q: %s, want a correction", miscased, errs[0].Message)
							}
							continue
						}
						offered++
						got := results(t, before+src+after)
						lit := [2][8]string{results(t, before+"false"+after), results(t, before+"true"+after)}
						for bits := range envs {
							value := 0
							if rule.want(bits&1 != 0, bits&2 != 0, bits&4 != 0) {
								value = 1
							}
							if want := lit[value][bits]; got[bits] != want {
								t.Fatalf("%q: corrected it gives %s, want %s", miscased, got[bits], want)
							}
						}
						for i := range used {
							if !slices.ContainsFunc([]int{0, 1, 2, 3, 4, 5, 6, 7}, func(bits int) bool { return got[bits] != got[bits^1<<i] }) {
								t.Fatalf("%q: corrected it never depends on side %d", miscased, i+1)
							}
						}
					}
				}
			}
		})
	}
	t.Logf("%d corrections offered and followed, %d not offered", offered, refused)
	if offered < 2000 {
		t.Errorf("only %d corrections offered", offered)
	}
}

// sourceLoader loads from sources. A name in down fails, and an unknown name
// has an error of its own, as in a store that reports missing rows that way.
func sourceLoader(sources map[string]string, down map[string]error) FunctionLoader {
	return func(_ context.Context, name string) (string, error) {
		if err := down[name]; err != nil {
			return "", err
		}
		if src, ok := sources[name]; ok {
			return src, nil
		}
		return "", errors.New("no such function")
	}
}

// Hosts are told to look for the code parse_error when they check their stored
// functions before an upgrade. Validate knows neither the loader nor the
// function's namespace, so its other errors do not mean anything there.
func TestValidateSeparatesParseErrorsFromUnresolvedCalls(t *testing.T) {
	works := map[string]string{
		"a::g":       "fn g(x: any) -> any => x",
		"a::calls":   "fn calls() -> any => a::g(1)",
		"a::sibling": "fn sibling() -> any => g(1)",
		"b::uses":    "fn uses() -> any:\n  use a\n  return g(1)",
	}
	r := New(Config{})
	r.SetLoader(sourceLoader(works, nil))
	parseError := func(source string) bool {
		for _, e := range r.Validate(source).Errors {
			if e.Code == "parse_error" {
				return true
			}
		}
		return false
	}
	for name, src := range works {
		var args map[string]any
		if name == "a::g" {
			args = map[string]any{"x": 1}
		}
		if parseError(src) {
			t.Errorf("%s reported as not parsing", name)
		}
		if _, err := r.Execute(context.Background(), name, args); err != nil {
			t.Errorf("%s does not run: %v", name, err)
		}
	}
	for _, src := range []string{
		"fn f(a: any, b: any) -> any => a AND b",
		"fn f() -> any => a::g(1) AND g(2)",
		"fn f(a: any, b: any) -> any:\n  a == b return a::g(1)",
	} {
		if !parseError(src) {
			t.Errorf("%q not reported", src)
		}
	}
	// For expressions the check is FreeIdentifiers, which resolves no calls.
	if _, err := r.FreeIdentifiers("a::g(x) == nothing::here(y)"); err != nil {
		t.Errorf("FreeIdentifiers: %v", err)
	}
}

// Invalidate between loading a function and using it made the function look
// unknown, and the call went on to the builtin of the same name.
func TestInvalidateDuringLoadKeepsTheFunction(t *testing.T) {
	r := New(Config{})
	r.SetLoader(sourceLoader(map[string]string{
		"m::main":  "fn main() -> any:\n  use a\n  return upper(\"x\")",
		"a::upper": "fn upper(a: any) -> any => \"pack\"",
	}, nil))
	ctx := context.Background()
	stop := make(chan struct{})
	var invalidating, calling sync.WaitGroup
	invalidating.Go(func() {
		for {
			select {
			case <-stop:
				return
			default:
				r.Invalidate("a::upper")
			}
		}
	})
	for range 8 {
		calling.Go(func() {
			for range 5000 {
				if res, err := r.Execute(ctx, "m::main", nil); err != nil || res.Value != "pack" {
					t.Errorf("got %v, %v", res.GetValue(), err)
					return
				}
				if _, err := r.Execute(ctx, "a::upper", map[string]any{"a": 1}); err != nil {
					t.Error(err)
					return
				}
			}
		})
	}
	calling.Wait()
	close(stop)
	invalidating.Wait()
}

// When the store fails on a dependency, nothing is wrong with the function
// that needs it, so the error has to say so. What the store said stays out of
// the message, which may be shown to whoever wrote the source.
func TestDependencyLoadFailureIsReported(t *testing.T) {
	const secret = "postgres://app:TESTPW@db.internal/x"
	down := fmt.Errorf("dial %s: refused", secret)
	r := New(Config{})
	r.SetLoader(sourceLoader(map[string]string{
		"a::f":       "fn f() -> any => a::h(1) + a::h(2)",
		"a::sibling": "fn sibling() -> any => h(1)",
		"b::uses":    "fn uses() -> any:\n  use a\n  use c\n  return h(1)",
		"b::arity":   "fn arity() -> any:\n  use a\n  return upper(1, 2)",
		"a::other":   "fn other() -> any:\n  let x = zz(1)\n  return a::h(x)",
	}, map[string]error{"a::h": down, "a::upper": down}))
	ctx := context.Background()
	execute := func(name string) func() error {
		return func() error { _, err := r.Execute(ctx, name, nil); return err }
	}
	for _, tt := range []struct {
		name, function, failed string
		run                    func() error
	}{
		{"a qualified call", "a::h", "a::h", execute("a::f")},
		{"a sibling", "h", "a::h", execute("a::sibling")},
		{"a name from use", "h", "a::h", execute("b::uses")},
		// The builtin upper answers for the function that could not be loaded.
		{"wrong arity", "upper", "a::upper", execute("b::arity")},
		{"Register", "a::h", "a::h", func() error { return r.Register("t::f", "fn f() -> any => a::h(1)") }},
		{"CompileExpr", "a::h", "a::h", func() error { _, err := r.CompileExpr(`a::h(1)`); return err }},
	} {
		t.Run(tt.name, func(t *testing.T) {
			err := tt.run()
			var failure *LoadError
			if !errors.As(err, &failure) {
				t.Fatalf("error = %v, want a LoadError in it", err)
			}
			if failure.Function != tt.function || !errors.Is(failure.Causes()[tt.failed], down) {
				t.Errorf("Function = %q, Causes = %v", failure.Function, failure.Causes())
			}
			if want := `loading function "` + tt.function + `" failed`; strings.Count(err.Error(), want) != 1 {
				t.Errorf("message = %q, want %q in it once", err, want)
			}
			if msg := fmt.Sprintf("%v %+v %#v %s %q", err, err, err, err, err); strings.Contains(msg, "TESTPW") || strings.Contains(msg, "db.internal") {
				t.Errorf("shows what the loader said: %s", msg)
			}
			if errors.Is(err, down) {
				t.Error("errors.Is reaches the loader's error, which try would then act on")
			}
			// The map is a copy.
			failure.Causes()[tt.failed] = nil
			if failure.Causes()[tt.failed] == nil {
				t.Error("Causes can be changed from outside")
			}
		})
	}
	// The error is about zz, so the failure on another function stays out.
	var failure *LoadError
	if err := execute("a::other")(); !errors.As(err, &failure) || failure.Function != "zz" || failure.Causes()["a::h"] != nil {
		t.Errorf("error = %v, want it to be about zz alone", err)
	}
	// Without a failed load there is nothing to add.
	r.SetLoader(func(context.Context, string) (string, error) { return "", nil })
	if _, err := r.CompileExpr(`a::h(1)`); err == nil || errors.As(err, &failure) || strings.Contains(err.Error(), "loading") {
		t.Errorf("error = %v, want no mention of the loader", err)
	}

	// Nothing is remembered: once the store is back the function works.
	r.SetLoader(sourceLoader(map[string]string{
		"a::f": "fn f() -> any => a::h(1) + a::h(2)",
		"a::h": "fn h(x: any) -> any => x",
	}, nil))
	if res, err := r.Execute(ctx, "a::f", nil); err != nil || res.Value != int64(3) {
		t.Errorf("after recovery: %v, %v", res.GetValue(), err)
	}
}

// loaderText is an error whose text is its value, so %#v shows it anywhere.
type loaderText string

func (e loaderText) Error() string { return string(e) }

// A host may well log the LoadError it finds, by pointer or by value.
func TestLoadErrorNeverShowsWhatTheLoaderSaid(t *testing.T) {
	r := New(Config{})
	r.SetLoader(func(context.Context, string) (string, error) { return "", loaderText("TESTPW") })
	_, err := r.CompileExpr("zz(1)")
	var failure *LoadError
	if !errors.As(err, &failure) || failure.Causes()["zz"] != loaderText("TESTPW") {
		t.Fatalf("error = %v, want a LoadError with the cause", err)
	}
	for _, v := range []any{failure, *failure, []any{failure}, struct{ E any }{*failure}} {
		for _, format := range []string{"%v", "%+v", "%#v", "%s", "%q", "%x", "%X", "%d"} {
			msg := fmt.Sprintf(format, v)
			if strings.Contains(msg, "TESTPW") || strings.Contains(strings.ToLower(msg), "544553545057") {
				t.Errorf("%s of %T: %s", format, v, msg)
			}
		}
		if data, err := json.Marshal(v); err != nil || strings.Contains(string(data), "TESTPW") {
			t.Errorf("JSON of %T: %s, %v", v, data, err)
		}
	}
	if causes := (&LoadError{}).Causes(); len(causes) != 0 {
		t.Errorf("Causes of an empty LoadError = %v", causes)
	}
}

// quotaError is a control error that try must not catch, were it the caller's.
type quotaError struct{}

func (quotaError) Error() string      { return "quota" }
func (quotaError) NonCatchable() bool { return true }

// storeFailures are errors that try does not catch when they are the caller's
// own. Out of a loader they are the store's, and try has always caught those.
var storeFailures = map[string]error{
	"canceled":         context.Canceled,
	"deadline":         context.DeadlineExceeded,
	"wrapped canceled": fmt.Errorf("store: %w", context.Canceled),
	"wrapped deadline": fmt.Errorf("store: %w", context.DeadlineExceeded),
	"non-catchable":    quotaError{},
	"wrapped quota":    fmt.Errorf("store: %w", quotaError{}),
	"timeout":          executor.ErrTimeout,
	"plain":            errors.New("store down"),
}

// tryLoader has functions that try one that cannot be loaded, reached directly,
// as a dependency, through use, and as a sibling.
func tryLoader(load func(ctx context.Context, name string) (string, error)) FunctionLoader {
	sources := map[string]string{
		"m::dependency": "fn dependency() -> any => try p::f() catch \"fallback\"",
		"m::uses":       "fn uses() -> any:\n  use p\n  return try f() catch \"fallback\"",
		"p::sibling":    "fn sibling() -> any => try f() catch \"fallback\"",
		"m::nested":     "fn nested() -> any => try m::through() catch \"fallback\"",
		"m::through":    "fn through() -> any => p::f()",
		"p::f":          "fn f() -> any => p::h()",
	}
	return func(ctx context.Context, name string) (string, error) {
		if name == "p::h" {
			return load(ctx, name)
		}
		return sources[name], nil
	}
}

var tryFunctions = []string{"m::dependency", "m::uses", "p::sibling", "m::nested"}

func TestTryCatchesAFailedLoad(t *testing.T) {
	for kind, failure := range storeFailures {
		t.Run(kind, func(t *testing.T) {
			r := New(Config{})
			r.SetLoader(tryLoader(func(context.Context, string) (string, error) { return "", failure }))
			for _, name := range tryFunctions {
				if res, err := r.Execute(context.Background(), name, nil); err != nil || res.Value != "fallback" {
					t.Errorf("%s: got %v, %v", name, res.GetValue(), err)
				}
			}
			ce, err := r.CompileExpr(`try p::f() catch "fallback"`)
			if err != nil {
				t.Fatal(err)
			}
			if v, err := ce.Eval(context.Background(), nil); err != nil || v != "fallback" {
				t.Errorf("expression: got %v, %v", v, err)
			}
		})
	}
}

// Whether to stop is up to the caller's own context, not to what the loader
// made of it, and try does not get in the way.
func TestCancelledCallerStopsDuringALoad(t *testing.T) {
	for kind, failure := range storeFailures {
		t.Run(kind, func(t *testing.T) {
			for _, name := range append([]string{"p::f"}, tryFunctions...) {
				ctx, cancel := context.WithCancel(context.Background())
				r := New(Config{})
				r.SetLoader(tryLoader(func(context.Context, string) (string, error) {
					cancel()
					return "", failure
				}))
				if res, err := r.Execute(ctx, name, nil); !errors.Is(err, context.Canceled) {
					t.Errorf("%s: got %v, %v, want its own cancellation", name, res.GetValue(), err)
				}
			}
		})
	}
	t.Run("its deadline", func(t *testing.T) {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Millisecond)
		defer cancel()
		r := New(Config{})
		r.SetLoader(tryLoader(func(ctx context.Context, _ string) (string, error) {
			<-ctx.Done()
			return "", errors.New("gave up")
		}))
		if res, err := r.Execute(ctx, "m::dependency", nil); !errors.Is(err, context.DeadlineExceeded) {
			t.Errorf("got %v, %v", res.GetValue(), err)
		}
	})
	t.Run("on the function itself", func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		r := New(Config{})
		if err := r.Register("m::main", "fn main() -> any => \"x\""); err != nil {
			t.Fatal(err)
		}
		r.SetLoader(func(context.Context, string) (string, error) { cancel(); return "", context.Canceled })
		if _, err := r.Execute(ctx, "p::none", nil); !errors.Is(err, context.Canceled) {
			t.Errorf("error = %v", err)
		}
		// A function that is there needs no load; the executor stops it.
		if _, err := r.Execute(ctx, "m::main", nil); !errors.Is(err, context.Canceled) {
			t.Errorf("error = %v", err)
		}
	})
}

// Callers that wait for the same load each stop for their own reasons only.
func TestSharedLoadKeepsCancellationsApart(t *testing.T) {
	// The load of p::h waits for release and then ends with what outcome gives.
	setup := func(t *testing.T, outcome func() (string, error)) (r *Registry, inLoad func(), release func()) {
		t.Helper()
		entered, goOn := make(chan struct{}), make(chan struct{})
		var once sync.Once
		r = New(Config{})
		r.SetLoader(tryLoader(func(context.Context, string) (string, error) {
			once.Do(func() { close(entered) })
			<-goOn
			return outcome()
		}))
		inLoad = func() {
			t.Helper()
			select {
			case <-entered:
			case <-time.After(10 * time.Second):
				t.Fatal("p::h is never loaded")
			}
		}
		return r, inLoad, func() { close(goOn) }
	}
	type result struct {
		value any
		err   error
	}
	run := func(ctx context.Context, r *Registry, name string) <-chan result {
		c := make(chan result, 1)
		go func() {
			res, err := r.Execute(ctx, name, nil)
			c <- result{res.GetValue(), err}
		}()
		return c
	}

	t.Run("the first caller is cancelled", func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		// The load ends with the first caller's cancellation for everyone, so
		// the result is the same for a call that comes too late to share it.
		r, inLoad, release := setup(t, func() (string, error) { return "", ctx.Err() })
		first := run(ctx, r, "p::f")
		inLoad()
		direct, tried := run(context.Background(), r, "p::f"), run(context.Background(), r, "m::dependency")
		time.Sleep(20 * time.Millisecond) // long enough, as a rule, to join the first
		cancel()
		release()
		if got := <-first; !errors.Is(got.err, context.Canceled) {
			t.Errorf("the cancelled caller got %v, %v", got.value, got.err)
		}
		if got := <-direct; got.err == nil || errors.Is(got.err, context.Canceled) {
			t.Errorf("a caller that was not cancelled got %v, %v", got.value, got.err)
		}
		if got := <-tried; got.err != nil || got.value != "fallback" {
			t.Errorf("try got %v, %v", got.value, got.err)
		}
	})
	t.Run("a waiting caller is cancelled", func(t *testing.T) {
		r, inLoad, release := setup(t, func() (string, error) { return "fn h() -> any => 1", nil })
		first := run(context.Background(), r, "p::f")
		inLoad()
		ctx, cancel := context.WithCancel(context.Background())
		waiting := run(ctx, r, "m::dependency")
		time.Sleep(20 * time.Millisecond)
		cancel()
		select {
		case got := <-waiting:
			if !errors.Is(got.err, context.Canceled) {
				t.Errorf("got %v, %v", got.value, got.err)
			}
		case <-time.After(5 * time.Second):
			t.Error("still waiting for a load that belongs to another caller")
		}
		release()
		if got := <-first; got.err != nil || got.value != int64(1) {
			t.Errorf("the first caller got %v, %v", got.value, got.err)
		}
	})
}

// plainHost is a FunctionLookup of the host's own on top of a Registry. It has
// no way to say why a function is missing.
type plainHost struct{ r *Registry }

func (h plainHost) GetCompiled(ctx context.Context, name string) (*executor.CompiledFunction, bool) {
	return h.r.GetCompiled(ctx, name)
}

// loadInProgress returns a registry in which another caller is loading p::upper,
// and a func that lets that load end. Every other function is there already.
func loadInProgress(t *testing.T, sources map[string]string) (r *Registry, release func()) {
	t.Helper()
	r = New(Config{})
	entered, goOn := make(chan struct{}), make(chan struct{})
	r.SetLoader(sourceLoader(sources, nil))
	for name := range sources {
		if _, ok := r.GetCompiled(context.Background(), name); !ok {
			t.Fatalf("%s does not load", name)
		}
	}
	r.Invalidate("p::upper")
	var once sync.Once
	r.SetLoader(func(_ context.Context, name string) (string, error) {
		if name == "p::upper" {
			once.Do(func() { close(entered) })
			<-goOn
		}
		return sources[name], nil
	})
	var other sync.WaitGroup
	other.Go(func() { r.GetCompiled(context.Background(), "p::upper") })
	<-entered
	release = sync.OnceFunc(func() { close(goOn); other.Wait() })
	t.Cleanup(release)
	return r, release
}

// GetCompiled cannot say that its caller was cancelled, and "not found" sends
// the caller on to the builtin upper or to the catch value. So it waits.
func TestHostLookupWaitsForASharedLoad(t *testing.T) {
	sources := map[string]string{
		"m::shadow": "fn shadow() -> any:\n  use p\n  return upper(\"x\")",
		"m::tried":  "fn tried() -> any => try p::upper(\"x\") catch \"fallback\"",
		"m::lambda": "fn lambda() -> any => [1] | map(x => p::upper(x))",
		"p::upper":  "fn upper(s: any) -> any => \"from p\"",
	}
	for _, name := range []string{"m::shadow", "m::tried", "m::lambda"} {
		for _, end := range []error{context.Canceled, context.DeadlineExceeded} {
			for _, own := range []bool{true, false} {
				t.Run(fmt.Sprintf("%s/%v/own lookup %v", name, end, own), func(t *testing.T) {
					r, release := loadInProgress(t, sources)
					main, _ := r.GetCompiled(context.Background(), name)
					ex := r.executor
					if own {
						ex = executor.New(r.GetBuiltins(), plainHost{r}, executor.ExecConfig{MaxDepth: 10})
					}
					ctx, cancel := context.WithCancel(context.Background())
					if end == context.DeadlineExceeded {
						ctx, cancel = context.WithTimeout(context.Background(), 20*time.Millisecond)
					}
					defer cancel()
					var value any
					var err error
					done := make(chan struct{})
					go func() { value, err = ex.Execute(ctx, main, nil); close(done) }()
					time.Sleep(20 * time.Millisecond)
					if end == context.Canceled {
						cancel()
					}
					<-ctx.Done()
					if own {
						select {
						case <-done:
							t.Error("did not wait for the load")
						case <-time.After(20 * time.Millisecond):
						}
						release()
					}
					select {
					case <-done:
					case <-time.After(10 * time.Second):
						t.Fatal("does not return")
					}
					if !errors.Is(err, end) {
						t.Errorf("got %v, %v, want %v", value, err, end)
					}
				})
			}
		}
	}
	t.Run("GetCompiled", func(t *testing.T) {
		r, release := loadInProgress(t, sources)
		ctx, cancel := context.WithCancel(context.Background())
		cancel()
		time.AfterFunc(20*time.Millisecond, release)
		if cf, ok := r.GetCompiled(ctx, "p::upper"); !ok || cf == nil {
			t.Error("not found, although the load succeeds")
		}
	})
}

// foreignCtx is a context of the host's own. The context package needs a
// goroutine to watch one, and ends it only when told to stop.
type foreignCtx struct{ context.Context }

func (foreignCtx) Value(any) any { return nil }

// The context of a lambda joins the one it was written under and the one it is
// called under. A wait must not leave a goroutine that watches both.
func TestWaitInALambdaLeavesNoGoroutine(t *testing.T) {
	sources := map[string]string{
		"m::write": "fn write() -> any => (y => (x => p::upper(x)))",
		"p::upper": "fn upper(s: any) -> any => s",
	}
	type closure interface {
		Call(context.Context, []any, time.Time, int) (any, error)
	}
	test := func(how string, wrap func(context.Context) context.Context) func(*testing.T) {
		return func(t *testing.T) {
			r, release := loadInProgress(t, sources)
			written, cancelWritten := context.WithCancel(context.Background())
			defer cancelWritten()
			called, cancelCalled := context.WithCancel(context.Background())
			defer cancelCalled()
			between, cancelBetween := context.WithCancel(context.Background())
			defer cancelBetween()
			// The other contexts stay alive, or they would end the goroutine too.
			var want error
			end := release
			switch how {
			case "the call is cancelled":
				end, want = cancelCalled, context.Canceled
			case "the writer is cancelled":
				end, want = cancelWritten, context.Canceled
			case "the call times out":
				var cancel context.CancelFunc
				called, cancel = context.WithTimeout(context.Background(), 50*time.Millisecond)
				defer cancel()
				end, want = func() {}, context.DeadlineExceeded
			}
			before := runtime.NumGoroutine()
			var calls sync.WaitGroup
			for range 50 {
				res, err := r.Execute(wrap(written), "m::write", nil)
				if err != nil {
					t.Fatal(err)
				}
				// The inner lambda is written under a joined context itself.
				inner, err := res.Value.(closure).Call(wrap(between), []any{nil}, time.Now(), 0)
				if err != nil {
					t.Fatal(err)
				}
				calls.Go(func() {
					if v, err := inner.(closure).Call(wrap(called), []any{"x"}, time.Now(), 0); !errors.Is(err, want) || want == nil && v != "x" {
						t.Errorf("got %v, %v, want error %v", v, err, want)
					}
				})
			}
			time.Sleep(20 * time.Millisecond)
			end()
			calls.Wait()
			for deadline := time.Now().Add(5 * time.Second); runtime.NumGoroutine() > before; time.Sleep(time.Millisecond) {
				if time.Now().After(deadline) {
					t.Fatalf("%d goroutines before, %d after", before, runtime.NumGoroutine())
				}
			}
		}
	}
	for _, how := range []string{"the load ends", "the call is cancelled", "the writer is cancelled", "the call times out"} {
		t.Run(how, test(how, func(ctx context.Context) context.Context { return ctx }))
		t.Run(how+", foreign contexts", test(how, func(ctx context.Context) context.Context { return foreignCtx{ctx} }))
	}
}

func TestLookupWithoutAUsableContext(t *testing.T) {
	r := New(Config{})
	sources := map[string]string{"a::f": "fn f() -> any => 1", "a::g": "fn g() -> any => 1"}
	r.SetLoader(func(ctx context.Context, name string) (string, error) {
		_ = ctx.Err() // a loader may count on a context
		return sources[name], nil
	})
	var none context.Context
	cancelled, cancel := context.WithCancel(context.Background())
	cancel()
	lookup := functionLookup{r}
	if cf, err := lookup.LoadCompiled(none, "a::unknown"); cf != nil || err != nil {
		t.Errorf("no context: got %v, %v", cf, err)
	}
	if _, ok := r.GetCompiled(none, "a::unknown"); ok {
		t.Error("no context: an unknown name is found")
	}
	if cf, err := lookup.LoadCompiled(cancelled, "a::unknown"); cf != nil || !errors.Is(err, context.Canceled) {
		t.Errorf("cancelled: got %v, %v", cf, err)
	}
	// The loader did return these, whatever became of the caller.
	if cf, err := lookup.LoadCompiled(cancelled, "a::f"); cf == nil || err != nil {
		t.Errorf("cancelled: a function that loads: got %v, %v", cf, err)
	}
	if _, ok := r.GetCompiled(cancelled, "a::g"); !ok {
		t.Error("cancelled: a function that loads is not found")
	}
}

// Without a loader the registry knows every name there is, so it can say which
// one a misspelled call may have meant.
func TestMisspelledCallGetsASuggestionWithoutALoader(t *testing.T) {
	r := New(Config{})
	const want = `did you mean "upper"?`
	if err := r.Register("a::f", "fn f(x: any) -> any => uper(x)"); err == nil || !strings.Contains(err.Error(), want) {
		t.Errorf("Register error = %v, want %s in it", err, want)
	}
	if _, err := r.CompileExpr("uper(x)"); err == nil || !strings.Contains(err.Error(), want) {
		t.Errorf("CompileExpr error = %v, want %s in it", err, want)
	}
}

// Every place where a call goes on to another function of the same short name.
// Each used to be reached past a stored function that does not parse.
func TestResolutionStopsAtABrokenFunction(t *testing.T) {
	const broken = "fn f(a: any, b: any) -> any => a b"
	const next = "fn f() -> any => \"next\""
	for _, tt := range []struct{ name, broken, next, main, body string }{
		{"the other spelling of a use", "app:p::f", "p::f", "m::main", "use p\n  return f()"},
		{"the next use", "p::f", "q::f", "m::main", "use p\n  use q\n  return f()"},
		{"a bare name after a use", "p::f", "f", "m::main", "use p\n  return f()"},
		{"the function's own pack after a use", "p::f", "m::f", "m::main", "use p\n  return f()"},
		{"the function's own pack after a bare name", "f", "m::f", "m::main", "return f()"},
		{"the other spelling of the own pack", "app:m::f", "m::f", "m::main", "return f()"},
	} {
		t.Run(tt.name, func(t *testing.T) {
			sources := map[string]string{tt.next: next, tt.main: "fn main() -> any:\n  " + tt.body}
			r := New(Config{})
			r.SetLoader(sourceLoader(sources, nil))
			if res, err := r.Execute(context.Background(), tt.main, nil); err != nil || res.Value != "next" {
				t.Fatalf("without the broken function: %v, %v", res.GetValue(), err)
			}
			sources[tt.broken] = broken
			if res, err := r.Execute(context.Background(), tt.main, nil); err == nil || !strings.Contains(err.Error(), `function "`+tt.broken+`" cannot be used: parse error`) {
				t.Errorf("got %v, %v", res.GetValue(), err)
			}
		})
	}
}

// hidingHost overrides GetCompiled the way a host that scopes functions would.
type hidingHost struct {
	*Registry
	ok bool
}

func (h hidingHost) GetCompiled(context.Context, string) (*executor.CompiledFunction, bool) {
	return nil, h.ok
}

func TestHostLookupDecidesWhatExists(t *testing.T) {
	r := New(Config{})
	if err := r.Register("a::f", "fn f() -> any => 1"); err != nil {
		t.Fatal(err)
	}
	if err := r.Register("a::main", "fn main() -> any => a::f()"); err != nil {
		t.Fatal(err)
	}
	main, _ := r.GetCompiled(context.Background(), "a::main")
	// Embedding *Registry must not bring in a second lookup that goes around
	// the override. One that answers nil and true is read as unknown.
	for _, ok := range []bool{false, true} {
		ex := executor.New(r.GetBuiltins(), hidingHost{r, ok}, executor.ExecConfig{MaxDepth: 10})
		if v, err := ex.Execute(context.Background(), main, nil); err == nil || !strings.Contains(err.Error(), "is not defined") {
			t.Errorf("GetCompiled returning nil, %v: got %v, %v", ok, v, err)
		}
	}
}

// The other check hosts are told to run finds the functions that resolution
// used to skip, and passes the ones that work.
func TestRegisterWithContextFindsBrokenStoredFunctions(t *testing.T) {
	sources := map[string]string{
		"a::g":       "fn g(x: any) -> any => x",
		"a::sibling": "fn sibling() -> any => g(1)",
		"b::uses":    "fn uses() -> any:\n  use a\n  return g(1)",
		"a::parse":   "fn parse(a: any, b: any) -> any => a b",
		"a::compile": "fn compile() -> any => missing_name",
	}
	r := New(Config{})
	r.SetLoader(sourceLoader(sources, nil))
	for name, src := range sources {
		err := r.RegisterWithContext(context.Background(), name, src)
		if wantErr := name == "a::parse" || name == "a::compile"; (err != nil) != wantErr {
			t.Errorf("%s: error = %v", name, err)
		}
	}

	// The check caches what it compiles, which is why hosts are told to run it
	// on a registry of its own.
	live := New(Config{})
	if err := live.Register("a::g", "fn g(x: any) -> any => \"in code\""); err != nil {
		t.Fatal(err)
	}
	if res, err := live.Execute(context.Background(), "a::g", map[string]any{"x": 1}); err != nil || res.Value != "in code" {
		t.Errorf("the check changed another registry: %v, %v", res.GetValue(), err)
	}
	if err := live.RegisterWithContext(context.Background(), "a::g", sources["a::g"]); err != nil {
		t.Fatal(err)
	}
	if res, err := live.Execute(context.Background(), "a::g", map[string]any{"x": 1}); err != nil || res.Value == "in code" {
		t.Errorf("RegisterWithContext no longer replaces: %v, %v; the upgrade advice can be simpler", res.GetValue(), err)
	}
}
