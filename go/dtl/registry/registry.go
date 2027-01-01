package registry

import (
	"context"
	"fmt"
	"maps"
	"strings"
	"sync"
	"time"

	"github.com/xraph/langs/go/dtl/ast"
	"github.com/xraph/langs/go/dtl/compiler"
	"github.com/xraph/langs/go/dtl/executor"
	"github.com/xraph/langs/go/dtl/parser"

	"github.com/xraph/langs/go/dtl/stdlib"
)

// DefaultMaxCallDepth bounds user-function call depth when Config.MaxCallDepth
// is left at zero.
//
// This default is not a tuning choice, it is a safety one. Exhausting the
// goroutine stack raises `fatal error: stack overflow`, which — unlike a panic
// — cannot be recovered and takes the whole host process down with it. A
// registry built from a zero-value Config is the documented way to embed DTL,
// so that path must not be the unbounded one.
//
// 1000 frames is far below the depth at which the stack is at risk and well
// above any plausible transformation, so legitimate work never meets it.
const DefaultMaxCallDepth = 1000

// Config holds registry configuration.
type Config struct {
	// DefaultTimeout bounds wall-clock time for a single execution.
	// Zero means no timeout; it is not defaulted, because a limit that aborts
	// a legitimately slow transformation is a policy only the host can set.
	DefaultTimeout time.Duration

	// MaxCallDepth bounds nested user-function calls. Zero selects
	// DefaultMaxCallDepth. A negative value disables the limit entirely and
	// re-exposes the host process to an unrecoverable stack overflow — only
	// set it for trusted input you control.
	MaxCallDepth int
}

// resolveMaxDepth maps Config.MaxCallDepth onto the executor's limit, where
// zero selects DefaultMaxDepth and a negative value explicitly opts out.
func resolveMaxDepth(configured int) int {
	switch {
	case configured == 0:
		return DefaultMaxCallDepth
	case configured < 0:
		return -1 // explicit opt-out: executor treats < 0 as unbounded
	default:
		return configured
	}
}

// ExecuteResult holds the execution result along with any debug output.
type ExecuteResult struct {
	Value any                   `json:"result"`
	Logs  []executor.DebugEntry `json:"logs,omitempty"`
}

// GetValue returns the execution result value.
// Implements the DTLExecuteResult interface used by the formula extension.
func (r *ExecuteResult) GetValue() any {
	if r == nil {
		return nil
	}
	return r.Value
}

// FunctionLoader loads a function's source from external storage (e.g. database)
// by its fully-qualified name. The context carries workspace scope.
type FunctionLoader func(ctx context.Context, fullName string) (string, error)

// LoadError says that the loader failed on a function that another one, or an
// expression, calls. Find it with errors.As.
//
// Neither its message nor errors.Is gives access to what the loader returned.
// The message can reach whoever writes the DTL source, and a loader's error may
// name hosts or credentials. And a store that timed out, or a load that ended
// because another caller was cancelled, must not look like this caller's own
// timeout or cancellation, which `try` does not catch. Causes has the originals.
type LoadError struct {
	// Function is the name as it is written in the source.
	Function string

	// causes is a func so that printing the struct, in any format or through
	// reflection, shows an address and not what the loader said.
	causes func() map[string]error
}

func (e *LoadError) Error() string {
	return fmt.Sprintf("loading function %q failed", e.Function)
}

// Causes returns the errors the loader returned, by the full name it was asked
// for. There is more than one name when the function could have come from
// several namespaces. They are meant for the host's own logs.
func (e *LoadError) Causes() map[string]error {
	if e.causes == nil {
		return nil
	}
	return e.causes()
}

// Registry is the in-memory compiled function cache and execution engine.
// It owns the compiler, executor, and built-in function table.
type Registry struct {
	// builtins is stdlib.Shared: read-only and shared process-wide.
	builtins map[string]*executor.BuiltinFunc

	// overrides holds host-registered builtins for this registry alone, and is
	// nil until RegisterBuiltin is called.
	overrides map[string]*executor.BuiltinFunc

	compiled map[string]*executor.CompiledFunction
	mu       sync.RWMutex
	loadMu   sync.Mutex
	loading  map[string]*inFlightLoad
	executor *executor.Executor
	config   Config
	loader   FunctionLoader // optional: loads functions from DB on cache miss
}

type inFlightLoad struct {
	done chan struct{}
	cf   *executor.CompiledFunction
	err  error
}

// functionLookup is how the executor sees a Registry. LoadCompiled lives here
// and not on Registry so that a host type embedding *Registry and overriding
// GetCompiled does not also expose a method that goes around the override.
type functionLookup struct{ *Registry }

func (l functionLookup) LoadCompiled(ctx context.Context, name string) (*executor.CompiledFunction, error) {
	return l.loadCompiled(ctx, name)
}

// New creates a registry with stdlib loaded and ready for function registration.
func New(config Config) *Registry {
	// The standard library is process-wide and immutable, so this costs a map
	// read rather than rebuilding several hundred BuiltinFunc values. Anything
	// the host registers goes into r.overrides, never into the shared table.
	builtins := stdlib.Shared()

	r := &Registry{
		builtins: builtins,
		compiled: make(map[string]*executor.CompiledFunction),
		config:   config,
	}

	// Create the executor with the registry as function lookup
	r.executor = executor.New(builtins, functionLookup{r}, executor.ExecConfig{
		Timeout:  config.DefaultTimeout,
		MaxDepth: resolveMaxDepth(config.MaxCallDepth),
	})

	return r
}

// --- compiler.FunctionResolver implementation ---

// ResolveFunction checks if a function name is known (built-in or user-defined).
func (r *Registry) ResolveFunction(name string) (int, bool) {
	minA, _, ok := r.ResolveFunctionArity(name)
	return minA, ok
}

// ResolveFunctionArity returns exact (minArgs, maxArgs, exists) bounds for
// compile-time arity validation.
func (r *Registry) ResolveFunctionArity(name string) (int, int, bool) {
	// Check builtins — host registrations shadow the shared standard library.
	if bf, ok := r.lookupBuiltin(name); ok {
		return bf.MinArgs, bf.MaxArgs, true
	}
	// Check compiled user functions
	r.mu.RLock()
	defer r.mu.RUnlock()
	if cf, ok := r.compiled[name]; ok {
		minA, maxA := compiler.ParamArity(cf.AST.Params)
		return minA, maxA, true
	}
	return 0, 0, false
}

// ListFunctionNames returns all known function names (built-in and user-defined).
// Implements compiler.FunctionLister for "did you mean?" suggestions.
func (r *Registry) ListFunctionNames() []string {
	names := make([]string, 0, len(r.builtins)+len(r.overrides))
	for name := range r.builtins {
		if _, shadowed := r.overrides[name]; !shadowed {
			names = append(names, name)
		}
	}
	for name := range r.overrides {
		names = append(names, name)
	}
	r.mu.RLock()
	for name := range r.compiled {
		names = append(names, name)
	}
	r.mu.RUnlock()
	return names
}

// SetLoader sets an optional function loader that is called when GetCompiled
// misses the in-memory cache. The loader typically queries the database.
func (r *Registry) SetLoader(loader FunctionLoader) {
	r.loader = loader
}

// --- executor.FunctionLookup implementation ---

// GetCompiled returns a compiled user-defined function by full name.
// If not found in the in-memory cache, it falls back to the loader (if set)
// to fetch and register the function from the database.
//
// It waits for a load of the same function that another caller started, also
// when ctx is done: it cannot return the error of ctx, and "not found" would
// send the caller on to a builtin of that name.
func (r *Registry) GetCompiled(ctx context.Context, name string) (*executor.CompiledFunction, bool) {
	cf, err := r.loadShared(ctx, name, false)
	return cf, err == nil && cf != nil
}

// loadCompiled is GetCompiled with the reason. It returns nil and nil when the
// function is unknown, which includes a loader that fails or has no source for
// it, and an error when its source was found but does not parse or compile.
//
// When there is no function and ctx is done, the error is that of ctx, and it
// does not wait for the load of another caller. Loads are shared, so what a
// load ended with says nothing about this caller.
func (r *Registry) loadCompiled(ctx context.Context, name string) (*executor.CompiledFunction, error) {
	cf, err := r.loadShared(ctx, name, true)
	if cf == nil && ctx != nil && ctx.Err() != nil {
		return nil, ctx.Err()
	}
	return cf, err
}

// loadShared finds or loads a function, together with others who ask for it.
// With stopWhenDone it returns nil and nil once ctx is done while it waits for
// another caller's load.
func (r *Registry) loadShared(ctx context.Context, name string, stopWhenDone bool) (*executor.CompiledFunction, error) {
	if ctx == nil {
		ctx = context.Background()
	}
	r.mu.RLock()
	cf, ok := r.compiled[name]
	r.mu.RUnlock()
	if ok {
		return cf, nil
	}

	// Fall back to loader (e.g. database) if available, deduplicating
	// concurrent misses for the same function name while preserving ctx.
	if r.loader != nil {
		r.loadMu.Lock()
		r.mu.RLock()
		cf, ok = r.compiled[name]
		r.mu.RUnlock()
		if ok {
			r.loadMu.Unlock()
			return cf, nil
		}
		if r.loading == nil {
			r.loading = make(map[string]*inFlightLoad)
		}
		if flight, inFlight := r.loading[name]; inFlight {
			r.loadMu.Unlock()
			if stopWhenDone {
				ctxDone, release := doneOf(ctx)
				defer release()
				select {
				case <-flight.done:
				case <-ctxDone:
					return nil, nil
				}
			}
			<-flight.done
			return flight.cf, flight.err
		}
		flight := &inFlightLoad{done: make(chan struct{})}
		r.loading[name] = flight
		r.loadMu.Unlock()

		defer func() {
			r.loadMu.Lock()
			delete(r.loading, name)
			r.loadMu.Unlock()
			close(flight.done)
		}()

		source, err := r.loader(ctx, name)
		if err != nil || source == "" {
			return nil, nil
		}
		// The result of register is used as it is. Reading it back from the
		// cache would miss it when Invalidate runs in between, and the name
		// would then resolve to something else.
		flight.cf, err = r.register(ctx, name, source)
		if err != nil {
			flight.err = fmt.Errorf("function %q cannot be used: %w", name, err)
		}
		return flight.cf, flight.err
	}

	return nil, nil
}

// doneOf is ctx.Done for a wait that ends with a call to release. The context
// a lambda runs under joins two others and would keep a hold on both of them
// after a plain Done.
func doneOf(ctx context.Context) (done <-chan struct{}, release func()) {
	joined, ok := ctx.(interface{ AfterFunc(func()) func() bool })
	if !ok {
		return ctx.Done(), func() {}
	}
	ended := make(chan struct{})
	stop := joined.AfterFunc(func() { close(ended) })
	return ended, func() { stop() }
}

// --- Registration ---

// Register parses, compiles, and caches a function from its source.
func (r *Registry) Register(fullName, source string) error {
	return r.RegisterWithContext(context.Background(), fullName, source)
}

// RegisterWithContext parses, compiles, and caches a function from its source,
// preserving ctx when resolving cross-function dependencies via the loader.
func (r *Registry) RegisterWithContext(ctx context.Context, fullName, source string) error {
	_, err := r.register(ctx, fullName, source)
	return err
}

// register is RegisterWithContext returning the function it cached.
func (r *Registry) register(ctx context.Context, fullName, source string) (*executor.CompiledFunction, error) {
	fnAST, parseErrs := parser.Parse(source)
	if len(parseErrs) > 0 {
		return nil, fmt.Errorf("parse error: %s", parseErrs[0].Error())
	}

	// In a multi-function file, select the function whose name matches fullName's
	// entry name when present, regardless of declaration order.
	shortName := fullName
	if idx := strings.LastIndex(fullName, "::"); idx >= 0 {
		shortName = fullName[idx+2:]
	}
	if len(fnAST.Helpers) > 0 && fnAST.Name != shortName {
		for i, h := range fnAST.Helpers {
			if h.Name == shortName {
				others := make([]*ast.FnAST, 0, len(fnAST.Helpers))
				others = append(others, fnAST.Helpers[:i]...)
				others = append(others, fnAST.Helpers[i+1:]...)
				prevPrimary := fnAST
				prevPrimary.Helpers = nil
				others = append(others, prevPrimary)
				h.Helpers = others
				h.TypeDefs = prevPrimary.TypeDefs
				fnAST = h
				break
			}
		}
	}

	resolver := &registerResolver{registry: r, ctx: ctx, failures: map[string]error{}}
	result := compiler.New(resolver.orRegistry()).CompileWithName(fnAST, fullName)
	if result.HasErrors() {
		return nil, resolver.explain(result.Errors[0])
	}

	cf := &executor.CompiledFunction{
		Name:   fullName,
		AST:    fnAST,
		Deps:   result.Dependencies,
		Source: source,
	}

	r.mu.Lock()
	r.compiled[fullName] = cf
	r.mu.Unlock()

	return cf, nil
}

// registerResolver wraps the registry and falls back to the loader
// during registration/compilation to resolve functions in the database.
type registerResolver struct {
	registry *Registry
	ctx      context.Context
	failures map[string]error // the loader's errors, by the name it was asked for
}

// orRegistry returns the resolver to compile with. Without a loader that is
// the registry itself, which can also suggest similar names.
func (rr *registerResolver) orRegistry() compiler.FunctionResolver {
	if rr.registry.loader == nil {
		return rr.registry
	}
	return rr
}

// explain turns a compile error into the error to return. When the loader
// failed on the function the error is about, that is added: the store may have
// been down, and then nothing is wrong with the source being compiled.
func (rr *registerResolver) explain(ce compiler.CompileError) error {
	causes := map[string]error{}
	failure := &LoadError{causes: func() map[string]error { return maps.Clone(causes) }}
	for name, err := range rr.failures {
		if written, ok := writtenAs(ce, name); ok {
			failure.Function = written
			causes[name] = err
		}
	}
	if len(causes) == 0 {
		return fmt.Errorf("compile error: %s", ce.Error())
	}
	return fmt.Errorf("compile error: %s; %w", ce.Error(), failure)
}

// writtenAs returns the name in the source of the call that tried fullName, if
// that is the call the compile error is about. The error has the name as the
// author wrote it, and the compiler puts each namespace in scope before that.
func writtenAs(ce compiler.CompileError, fullName string) (string, bool) {
	for written, more := fullName, true; more; _, written, more = strings.Cut(written, "::") {
		if strings.HasPrefix(ce.Message, fmt.Sprintf("function %q ", written)) {
			return written, true
		}
	}
	return "", false
}

func (rr *registerResolver) ResolveFunction(name string) (int, bool) {
	minA, _, ok := rr.ResolveFunctionArity(name)
	return minA, ok
}

func (rr *registerResolver) ResolveFunctionArity(name string) (int, int, bool) {
	if minA, maxA, ok := rr.registry.ResolveFunctionArity(name); ok {
		return minA, maxA, true
	}
	if rr.registry.loader != nil {
		c := rr.ctx
		if c == nil {
			c = context.Background()
		}
		source, err := rr.registry.loader(c, name)
		if err != nil {
			rr.failures[name] = err
		} else if source != "" {
			fnAST, parseErrs := parser.Parse(source)
			if len(parseErrs) == 0 && fnAST != nil {
				minA, maxA := compiler.ParamArity(fnAST.Params)
				return minA, maxA, true
			}
			return 0, -1, true
		}
	}
	return 0, 0, false
}

// RegisterBuiltin adds a Go-implemented function, visible to this registry
// only. A name already in the standard library is shadowed rather than
// replaced, so other registries in the process are unaffected.
//
// Not safe against concurrent execution: call it during setup, before the
// registry is used. That was already the contract when this wrote straight
// into the builtin map.
func (r *Registry) RegisterBuiltin(name string, bf *executor.BuiltinFunc) {
	if r.overrides == nil {
		r.overrides = make(map[string]*executor.BuiltinFunc, 8)
	}
	r.overrides[name] = bf
	// The executor resolves builtins itself, so it needs the same registration.
	r.executor.RegisterBuiltin(name, bf)
}

// Invalidate removes a compiled function from the cache.
func (r *Registry) Invalidate(fullName string) {
	r.mu.Lock()
	delete(r.compiled, fullName)
	r.mu.Unlock()
}

// --- Execution ---

// Execute runs a named function with the given argument map.
func (r *Registry) Execute(ctx context.Context, fullName string, args map[string]any) (*ExecuteResult, error) {
	cf, err := r.loadCompiled(ctx, fullName)
	if err != nil {
		return nil, err
	}
	if cf == nil {
		return nil, fmt.Errorf("function %q not found in registry", fullName)
	}

	args = r.injectGlobalVars(ctx, args)

	// The result is allocated up front so the executor can append debug output
	// straight into it. That address is the only sink the run needs, which is
	// what keeps its per-call state off the heap.
	res := &ExecuteResult{}
	value, err := r.executor.ExecuteInto(ctx, cf, args, &res.Logs)
	if err != nil {
		return res, err
	}
	res.Value = value

	return res, nil
}

// ExecuteInline parses, compiles, and executes a DTL source string without caching.
func (r *Registry) ExecuteInline(ctx context.Context, source string, args map[string]any) (*ExecuteResult, error) {
	fnAST, parseErrs := parser.Parse(source)
	if len(parseErrs) > 0 {
		return nil, fmt.Errorf("parse error: %s", parseErrs[0].Error())
	}

	comp := compiler.New(r)
	compResult := comp.Compile(fnAST)
	if compResult.HasErrors() {
		return nil, fmt.Errorf("compile error: %s", compResult.Errors[0].Error())
	}

	cf := &executor.CompiledFunction{
		Name:   "_inline",
		AST:    fnAST,
		Deps:   compResult.Dependencies,
		Source: source,
	}

	args = r.injectGlobalVars(ctx, args)

	res := &ExecuteResult{}
	value, err := r.executor.ExecuteInto(ctx, cf, args, &res.Logs)
	if err != nil {
		return res, err
	}
	res.Value = value

	return res, nil
}

// injectGlobalVars returns an argument map carrying the "global" object from
// ctx without mutating the caller's map.
func (r *Registry) injectGlobalVars(ctx context.Context, args map[string]any) map[string]any {
	gv := stdlib.GlobalVarsFrom(ctx)
	if gv == nil {
		return args
	}
	if args != nil {
		if _, exists := args["global"]; exists {
			return args
		}
	}
	cloned := make(map[string]any, len(args)+1)
	for k, v := range args {
		cloned[k] = v
	}
	cloned["global"] = gv
	return cloned
}

// --- Validation ---

// ValidateResult contains the result of source validation.
type ValidateResult struct {
	Valid  bool                    `json:"valid"`
	Errors []compiler.CompileError `json:"errors,omitempty"`
	AST    *ast.FnAST              `json:"-"`
}

// dbBackedResolver wraps the registry and falls back to a lookup function
// for functions not yet compiled in the in-memory cache.
type dbBackedResolver struct {
	registry   *Registry
	lookupFunc func(fullName string) (int, bool)
}

func (d *dbBackedResolver) ResolveFunction(name string) (int, bool) {
	if arity, ok := d.registry.ResolveFunction(name); ok {
		return arity, true
	}
	if d.lookupFunc != nil {
		return d.lookupFunc(name)
	}
	return 0, false
}

func (d *dbBackedResolver) ResolveFunctionArity(name string) (int, int, bool) {
	if minA, maxA, ok := d.registry.ResolveFunctionArity(name); ok {
		return minA, maxA, true
	}
	if d.lookupFunc != nil {
		if arity, ok := d.lookupFunc(name); ok {
			return arity, -1, true
		}
	}
	return 0, 0, false
}

// Validate parses and compiles source, returning validation errors.
func (r *Registry) Validate(source string) *ValidateResult {
	return r.ValidateWithLookup(source, nil)
}

// ValidateWithLookup parses and compiles source, using an optional lookup function
// to resolve functions not found in the in-memory registry (e.g. from the database).
func (r *Registry) ValidateWithLookup(source string, lookup func(string) (int, bool)) *ValidateResult {
	fnAST, parseErrs := parser.Parse(source)

	result := &ValidateResult{Valid: true}

	// Convert parse errors to compile errors
	for _, pe := range parseErrs {
		result.Errors = append(result.Errors, compiler.CompileError{
			Line:    pe.Pos.Line,
			Column:  pe.Pos.Column,
			Code:    "parse_error",
			Message: pe.Message,
		})
	}

	if fnAST == nil {
		result.Valid = false
		return result
	}

	// Build resolver — use DB-backed resolver if lookup provided, otherwise registry only
	var resolver compiler.FunctionResolver
	if lookup != nil {
		resolver = &dbBackedResolver{registry: r, lookupFunc: lookup}
	} else {
		resolver = r
	}

	// Run compiler validation
	comp := compiler.New(resolver)
	compResult := comp.Compile(fnAST)
	result.Errors = append(result.Errors, compResult.Errors...)
	result.AST = fnAST
	result.Valid = len(result.Errors) == 0

	return result
}

// --- Accessors ---

// GetBuiltins returns the built-in function table (read-only use).
//
// The result is a fresh map combining the shared standard library with this
// registry's own registrations, so mutating it affects nothing. It is built
// per call — this is an introspection accessor, not an execution path; the
// executor resolves builtins without materialising a combined table.
func (r *Registry) GetBuiltins() map[string]*executor.BuiltinFunc {
	if len(r.overrides) == 0 {
		// Still a copy: the shared table must not escape somewhere it could be
		// written to.
		out := make(map[string]*executor.BuiltinFunc, len(r.builtins))
		for name, bf := range r.builtins {
			out[name] = bf
		}
		return out
	}
	out := make(map[string]*executor.BuiltinFunc, len(r.builtins)+len(r.overrides))
	for name, bf := range r.builtins {
		out[name] = bf
	}
	for name, bf := range r.overrides {
		out[name] = bf
	}
	return out
}

// lookupBuiltin resolves against this registry's own registrations first, then
// the shared standard library.
func (r *Registry) lookupBuiltin(name string) (*executor.BuiltinFunc, bool) {
	if r.overrides != nil {
		if bf, ok := r.overrides[name]; ok {
			return bf, true
		}
	}
	bf, ok := r.builtins[name]
	return bf, ok
}

// ListCompiled returns all currently compiled function names.
func (r *Registry) ListCompiled() []string {
	r.mu.RLock()
	defer r.mu.RUnlock()
	names := make([]string, 0, len(r.compiled))
	for name := range r.compiled {
		names = append(names, name)
	}
	return names
}
