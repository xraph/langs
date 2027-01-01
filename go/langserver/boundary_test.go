package langserver_test

import (
	"os/exec"
	"strings"
	"testing"
)

// This adapter must stay language-agnostic and dependency-light, and neither
// property is visible at a call site — a stray import would compile fine and
// only show up as a heavier dependency graph for every consumer.

// The base and lsp packages are what a language module imports to ship an LSP
// binary. They must pull in nothing but the standard library, so that doing so
// costs a caller nothing. WebSocket support is quarantined in ./ws.
func TestCorePackages_haveNoThirdPartyDependencies(t *testing.T) {
	out, err := exec.Command("go", "list", "-deps", ".", "./lsp", "./stdio").Output()
	if err != nil {
		t.Fatalf("go list -deps: %v", err)
	}
	for _, dep := range strings.Split(string(out), "\n") {
		dep = strings.TrimSpace(dep)
		if dep == "" || strings.HasPrefix(dep, "github.com/xraph/langs/go/langserver") {
			continue
		}
		// Standard library packages have no dot before the first slash.
		first, _, _ := strings.Cut(dep, "/")
		if strings.Contains(first, ".") {
			t.Errorf("core packages must be standard-library only, found %s", dep)
		}
	}
}

// The adapter maps protocol methods onto functions the caller supplies. The
// moment it imports a language it stops being an adapter.
func TestModule_knowsNoLanguage(t *testing.T) {
	out, err := exec.Command("go", "list", "-deps", "./...").Output()
	if err != nil {
		t.Fatalf("go list -deps: %v", err)
	}
	for _, dep := range strings.Split(string(out), "\n") {
		dep = strings.TrimSpace(dep)
		for _, lang := range []string{"github.com/xraph/langs/go/dtl", "github.com/xraph/langs/go/dql"} {
			if dep == lang || strings.HasPrefix(dep, lang+"/") {
				t.Errorf("langserver must not depend on %s", dep)
			}
		}
	}
}
