package parser

import (
	"fmt"
	"maps"
	"reflect"
	"slices"
	"strconv"
	"strings"

	"github.com/xraph/langs/go/dtl/ast"
	"github.com/xraph/langs/go/dtl/lexer"
)

// ParseError records a parser error with source position.
type ParseError struct {
	Pos     ast.Position `json:"pos"`
	Message string       `json:"message"`
}

func (e *ParseError) Error() string {
	return fmt.Sprintf("line %d, col %d: %s", e.Pos.Line, e.Pos.Column, e.Message)
}

// Parser converts a token stream into an AST.
type Parser struct {
	tokens  []lexer.Token
	pos     int
	errors  []ParseError
	current lexer.Token
	// inPattern suppresses bare-lambda detection. A match arm is written
	// `when <pattern> => <result>`, and patterns are parsed through
	// parsePrimary, so `when FOO => x` would otherwise read FOO's trailing
	// arrow as a lambda and swallow the arm's result as its body.
	inPattern    bool
	suppressInOp bool
	depth        int
	errorAt      int // index of the token at the first error

	// For the second parse in explainOperator.
	correctedAt int  // index of the token that was replaced
	unclear     bool // replacing it may give something else than was meant
}

const maxParseDepth = 256

// Parse tokenizes source and parses a function definition.
func Parse(source string) (*ast.FnAST, []ParseError) {
	tokens, lexErrs := lexer.Tokenize(source)

	p := &Parser{tokens: tokens}
	// Convert lex errors to parse errors
	for _, le := range lexErrs {
		p.errors = append(p.errors, ParseError{Pos: le.Pos, Message: le.Message})
	}

	if len(tokens) == 0 {
		p.errors = append(p.errors, ParseError{
			Pos:     ast.Position{Line: 1, Column: 1},
			Message: "empty source",
		})
		return nil, p.errors
	}
	p.current = tokens[0]

	fn := p.parseSource()
	if len(p.errors) > 0 {
		p.explainOperator(func(p *Parser) any { return p.parseSource() })
		return fn, p.errors
	}
	return fn, nil
}

// parseSource parses functions and type definitions up to the end of input.
func (p *Parser) parseSource() *ast.FnAST {
	fn := p.parseFunction()
	allFns := []*ast.FnAST{fn}
	allTypes := append([]ast.TypeDefStmt(nil), fn.TypeDefs...)

	p.skipLayout()
	for len(p.errors) == 0 && (p.current.Type == lexer.TokenFn || p.current.Type == lexer.TokenTypeKw) {
		nextFn := p.parseFunction()
		allTypes = append(allTypes, nextFn.TypeDefs...)
		allFns = append(allFns, nextFn)
		p.skipLayout()
	}

	if len(allFns) > 1 {
		primary := allFns[len(allFns)-1]
		primary.TypeDefs = allTypes
		primary.Helpers = allFns[:len(allFns)-1]
		for _, h := range primary.Helpers {
			h.TypeDefs = allTypes
		}
		fn = primary
	}

	if len(p.errors) == 0 && p.current.Type != lexer.TokenEOF {
		p.addError(fmt.Sprintf("unexpected token after function body: %s", friendlyTokenName(p.current.Type)))
	}
	return fn
}

// ParseExpression parses a standalone expression (for inline execute). The
// expression must span the whole source: only newlines and comments may follow
// it, and anything else is an error.
func ParseExpression(source string) (ast.ExprNode, []ParseError) {
	tokens, lexErrs := lexer.Tokenize(source)
	p := &Parser{tokens: tokens}
	for _, le := range lexErrs {
		p.errors = append(p.errors, ParseError{Pos: le.Pos, Message: le.Message})
	}
	if len(tokens) == 0 {
		p.errors = append(p.errors, ParseError{
			Pos:     ast.Position{Line: 1, Column: 1},
			Message: "empty expression",
		})
		return nil, p.errors
	}
	p.current = tokens[0]
	expr := p.parseWholeExpr()
	if len(p.errors) > 0 {
		p.explainOperator(func(p *Parser) any { return p.parseWholeExpr() })
		return expr, p.errors
	}
	return expr, nil
}

// parseWholeExpr parses an expression up to the end of input.
func (p *Parser) parseWholeExpr() ast.ExprNode {
	p.skipNewlines()
	expr := p.parseExpr()
	// An earlier error already explains whatever is left.
	if len(p.errors) == 0 {
		p.skipLayout()
		if p.current.Type != lexer.TokenEOF {
			p.addError(p.unexpectedAfter("expression"))
		}
	}
	return expr
}

// --- Token Navigation ---

func (p *Parser) peek() lexer.Token {
	return p.current
}

// peekAhead returns the token n positions past the current one, or EOF.
// peek() reports the current token rather than a lookahead, so a grammar
// decision that depends on what follows needs this.
func (p *Parser) peekAhead(n int) lexer.Token {
	if p.pos+n < len(p.tokens) {
		return p.tokens[p.pos+n]
	}
	return lexer.Token{Type: lexer.TokenEOF}
}

func (p *Parser) advance() lexer.Token {
	tok := p.current
	p.pos++
	if p.pos < len(p.tokens) {
		p.current = p.tokens[p.pos]
	} else {
		p.current = lexer.Token{Type: lexer.TokenEOF}
	}
	return tok
}

func (p *Parser) expect(tt lexer.TokenType) lexer.Token {
	if p.current.Type != tt {
		p.addError(fmt.Sprintf("expected %s, got %s", friendlyTokenName(tt), friendlyTokenName(p.current.Type)))
		return p.current
	}
	return p.advance()
}

// expectName consumes a name token where the grammar expects an identifier.
// `type` is a contextual keyword — it introduces a type definition only at
// the head of a declaration, so in name positions (parameter names, record
// field names) it is just an ordinary identifier. Treating it as such keeps
// pack-shipped DTL like `fn f(type: string)` valid.
func (p *Parser) expectName() lexer.Token {
	if p.current.Type == lexer.TokenTypeKw {
		return p.advance()
	}
	return p.expect(lexer.TokenIdent)
}

// friendlyTokenName converts technical token names to human-readable descriptions.
func friendlyTokenName(tt lexer.TokenType) string {
	switch tt {
	case lexer.TokenIdent:
		return "a name"
	case lexer.TokenInt:
		return "a number"
	case lexer.TokenFloat:
		return "a decimal number"
	case lexer.TokenString:
		return "a text string"
	case lexer.TokenLParen:
		return "'('"
	case lexer.TokenRParen:
		return "')'"
	case lexer.TokenLBracket:
		return "'['"
	case lexer.TokenRBracket:
		return "']'"
	case lexer.TokenLBrace:
		return "'{'"
	case lexer.TokenRBrace:
		return "'}'"
	case lexer.TokenColon:
		return "':'"
	case lexer.TokenComma:
		return "','"
	case lexer.TokenAssign:
		return "'='"
	case lexer.TokenArrow:
		return "'=>'"
	case lexer.TokenThinArrow:
		return "'->'"
	case lexer.TokenEOF:
		return "end of input"
	case lexer.TokenNewline:
		return "end of line"
	default:
		return tt.String()
	}
}

func (p *Parser) match(types ...lexer.TokenType) bool {
	for _, tt := range types {
		if p.current.Type == tt {
			return true
		}
	}
	return false
}

func (p *Parser) skipNewlines() {
	for p.current.Type == lexer.TokenNewline {
		p.advance()
	}
}

// skipLayout consumes newlines and indentation tokens. Inside brace/bracket
// delimited literals indentation is insignificant, but the lexer still emits
// INDENT/DEDENT for its block tracking — multi-line object and array literals
// must ignore them.
func (p *Parser) skipLayout() {
	for isLayoutToken(p.current.Type) {
		p.advance()
	}
}

func isLayoutToken(tt lexer.TokenType) bool {
	return tt == lexer.TokenNewline || tt == lexer.TokenIndent || tt == lexer.TokenDedent
}

func (p *Parser) addError(msg string) {
	if len(p.errors) == 0 {
		p.errorAt = p.pos
	}
	p.errors = append(p.errors, ParseError{Pos: p.current.Pos, Message: msg})
}

// unexpectedAfter describes the current token as left over after a complete
// construct.
func (p *Parser) unexpectedAfter(construct string) string {
	found := friendlyTokenName(p.current.Type)
	switch p.current.Type {
	case lexer.TokenString, lexer.TokenStringStart:
		found = "a text string"
	default:
		if p.current.Val != "" {
			found = strconv.Quote(p.current.Val)
		}
	}
	return fmt.Sprintf("unexpected %s after %s", found, construct)
}

// explainOperator adds to the first error what an author has to know when it
// comes from a word operator in upper or mixed case. Keywords are lower case,
// so AND is a name like any other.
//
// It says so only when lower case gets the parser past the word and what it
// applies to. `{a: b Or: c}` lacks a comma, and there Or is a name.
//
// It offers a correction only when replacing that one word is certain to be
// right. The whole source then parses, which is found out by parsing it again,
// standsApart holds, and so do joinsChecks and isPutToUse in the new tree. In
// every other case the message just says what is wrong, because a rule corrected
// to mean something else is worse than an error.
func (p *Parser) explainOperator(parse func(*Parser) any) {
	at := p.errorAt
	if at == 0 || at >= len(p.tokens) {
		return
	}
	found := p.tokens[at]
	if at+1 < len(p.tokens) && wordOperator(found) == "not" && wordOperator(p.tokens[at+1]) == "in" {
		p.errors[0].Message += `; DTL has no "not in" operator`
		return
	}
	if !isMiscased(found) {
		// `NOT x` reads NOT as a name, which leaves x as the unexpected token.
		at--
		if !isMiscased(p.tokens[at]) || !values[found.Type] || at > 0 && qualifies[p.tokens[at-1].Type] {
			return
		}
	}
	word := p.tokens[at]
	op := wordOperator(word)
	tokens := slices.Clone(p.tokens)
	tokens[at].Val = op
	tokens[at].Type, _ = lexer.KeywordType(op)
	corrected := &Parser{tokens: tokens, current: tokens[0], correctedAt: at}
	tree := parse(corrected)
	if !corrected.tookOperand(at) {
		return // the word is a name, or an operator cannot stand here at all
	}
	p.errors[0].Message += "; DTL's operators are lower case"
	if len(tokens) > maxJudgedTokens {
		return
	}
	j := newJudge()
	path := j.pathTo(tree, word.Pos)
	parses := len(corrected.errors) == 0
	if parses || strings.Contains(corrected.errors[0].Message, valueNotUsed) {
		if stmt := j.droppedIn(path, parses); stmt != nil {
			p.errors[0].Message += "; the value of this statement is not used"
			if !j.mayAct(stmt) {
				p.errors[0].Message += ", so a check in it does not change the result unless it raises"
			}
			return
		}
	}
	if slices.ContainsFunc(tokens, func(tok lexer.Token) bool { return isMiscased(tok) || isConstantName(tok) }) {
		return // one replacement is not enough
	}
	if !parses || corrected.unclear || !corrected.standsApart(at) {
		return
	}
	if j.learn(tree); j.joinsChecks(path) && j.isPutToUse(path) && j.work <= maxWork {
		p.errors[0].Message += fmt.Sprintf("; did you mean %q instead of %q?", op, word.Val)
	}
}

// standsApart reports whether the word operator at index `at` has only plain
// operands around it, up to the bracket, comma or statement that holds them.
// Those bind as in other languages. Anything else, such as a pipe, a `??`, or
// an if, try or raise that nothing closes, might be meant to end before the
// operator or to take it in, and only the author knows.
func (p *Parser) standsApart(at int) bool {
	op := p.tokens[at].Type
	assigned, sawIn := false, false
	for _, step := range []int{-1, 1} {
		depth, chain := 0, 0
		if op == lexer.TokenIn {
			chain = 1
		}
		for i := at + step; i >= 0 && i < len(p.tokens) && depth >= 0; i += step {
			tt := p.tokens[i].Type
			if n := nesting[tt]; n != 0 {
				depth += n * step
				continue
			}
			switch {
			case depth > 0 || values[tt] || joins[tt] || isLayoutToken(tt):
				continue
			case compares[tt]:
				// Comparisons do not chain. In `x => a == b in c` the lambda has
				// ended, and it is the lambda that would be looked for in c.
				if chain++; chain > 1 {
					return false
				}
				sawIn = sawIn || tt == lexer.TokenIn
				continue
			case connects[tt]:
				chain = 0
				continue
			case !bounds[step][tt]:
				return false // `!` too: not every language reads `!a in b` as !(a in b)
			}
			assigned = assigned || tt == lexer.TokenAssign
			break
		}
	}
	// `let v = a and b in v` might be meant as a `let ... in ...`.
	return !assigned || !sawIn
}

var (
	nesting = map[lexer.TokenType]int{
		lexer.TokenLParen: 1, lexer.TokenLBracket: 1, lexer.TokenLBrace: 1, lexer.TokenStringStart: 1, lexer.TokenInterpStart: 1,
		lexer.TokenRParen: -1, lexer.TokenRBracket: -1, lexer.TokenRBrace: -1, lexer.TokenStringEnd: -1, lexer.TokenInterpEnd: -1,
	}
	values = map[lexer.TokenType]bool{
		lexer.TokenIdent: true, lexer.TokenInt: true, lexer.TokenFloat: true, lexer.TokenString: true, lexer.TokenStringStart: true,
		lexer.TokenTrue: true, lexer.TokenFalse: true, lexer.TokenNull: true,
	}
	// joins are what may stand between values. The head of a lambda is one of
	// them, because what counts is where the lambda stands: in brackets, or
	// after a pipe.
	joins = map[lexer.TokenType]bool{
		lexer.TokenDot: true, lexer.TokenQDot: true, lexer.TokenColonColon: true, lexer.TokenColon: true,
		lexer.TokenArrow: true, lexer.TokenFn: true,
		lexer.TokenPlus: true, lexer.TokenMinus: true, lexer.TokenPlusPlus: true,
		lexer.TokenStar: true, lexer.TokenSlash: true, lexer.TokenPercent: true,
		lexer.TokenNot: true,
	}
	// qualifies are what makes a name the last part of a longer one: user.In.
	qualifies = map[lexer.TokenType]bool{lexer.TokenDot: true, lexer.TokenQDot: true, lexer.TokenColonColon: true}
	compares  = map[lexer.TokenType]bool{
		lexer.TokenEq: true, lexer.TokenNe: true, lexer.TokenLt: true, lexer.TokenGt: true, lexer.TokenLe: true, lexer.TokenGe: true,
		lexer.TokenIn: true,
	}
	connects = map[lexer.TokenType]bool{
		lexer.TokenAnd: true, lexer.TokenAmpAmp: true, lexer.TokenOr: true, lexer.TokenPipePipe: true,
	}
	// bounds are what may stand before (-1) and after (1) all of that.
	bounds = map[int]map[lexer.TokenType]bool{
		-1: {lexer.TokenComma: true, lexer.TokenAssign: true, lexer.TokenThinArrow: true, lexer.TokenIf: true, lexer.TokenReturn: true},
		1: {lexer.TokenComma: true, lexer.TokenThen: true, lexer.TokenLet: true, lexer.TokenReturn: true, lexer.TokenUse: true,
			lexer.TokenEOF: true},
	}
)

// markUnclear notes that the corrected operator is part of an expression that
// began at index start and whose reading depends on it.
func (p *Parser) markUnclear(start int) {
	p.unclear = p.unclear || start < p.correctedAt && p.correctedAt < p.pos
}

const (
	// maxJudgedTokens keeps the functions below, which recurse once per operator
	// of a chain, from using up the stack.
	maxJudgedTokens = 20_000
	// maxWork is how many nodes they may look at, all together. It is ten times
	// the longest source. Whatever takes more gets no correction.
	maxWork = 200_000
)

// judge decides whether a correction is certain to be right.
type judge struct {
	work     int                   // nodes looked at so far
	constant map[any]bool          // what isConstant said, by node
	reached  map[any]bool          // what reaches said, by let
	traits   map[string]trait      // what the source says about a name, see nameOf
	params   map[string][][]string // of each function in the source that has the name
	types    map[string]ast.TypeNode
	learned  bool // traits has changed
}

// A trait takes something away from what a name can be used for. A name has it
// everywhere in the source, also where another one of that name is meant. So a
// name that is defined twice can only lose a correction by that.
type trait uint8

const (
	noFlag    trait = 1 << iota // not a true or false that depends on the data
	noList                      // nothing can be found in it
	noData                      // put together in the source, not looked up
	fixed                       // a constant
	trueFalse                   // never anything but true or false
)

func newJudge() *judge {
	return &judge{constant: map[any]bool{}, reached: map[any]bool{}, traits: map[string]trait{}, params: map[string][][]string{}}
}

// scalars are the types in which nothing can be found.
var scalars = []string{"string", "int", "float", "number", "bool", "datetime"}

// nameOf returns the name under which traits has expr: a variable as it is, a
// function with (), a field with a dot before it, an element with [] after it.
func nameOf(expr ast.ExprNode) string {
	switch e := expr.(type) {
	case *ast.IdentExpr:
		return e.Name
	case *ast.FnCallExpr:
		return e.Name + "()"
	case *ast.PipeExpr:
		return e.Function + "()"
	case *ast.FieldAccessExpr:
		return "." + e.Field
	case *ast.IndexExpr:
		if lit, ok := e.Index.(*ast.LiteralExpr); ok && lit.Type == "string" {
			return fmt.Sprint(".", lit.Value)
		}
		if _, ok := e.Object.(*ast.IndexExpr); !ok { // a type says nothing about those
			return nameOf(e.Object) + "[]"
		}
	}
	return ""
}

func (j *judge) has(expr ast.ExprNode, t trait) bool {
	return j.traits[nameOf(expr)]&t != 0
}

func (j *judge) mark(name string, t trait) {
	if j.traits[name]|t != j.traits[name] {
		j.traits[name] |= t
		j.learned = true
	}
}

func (j *judge) addFunction(name string, params []string) {
	if !slices.ContainsFunc(j.params[name], func(other []string) bool { return slices.Equal(other, params) }) {
		j.params[name] = append(j.params[name], params)
		j.learned = true
	}
}

// learn collects what the source says about its names: the types of parameters
// and results, and the values of lets. One name can lead to the next, so it goes
// on until there is nothing new.
func (j *judge) learn(tree any) {
	for j.learned = true; j.learned && j.work <= maxWork; {
		j.learned = false
		clear(j.constant)
		j.learnFrom(tree)
	}
}

func (j *judge) learnFrom(node any) {
	if j.work > maxWork {
		return
	}
	switch n := node.(type) {
	case *ast.FnAST:
		if j.types == nil { // helpers have the same ones
			j.types = map[string]ast.TypeNode{}
			for _, def := range n.TypeDefs {
				j.types[def.Name] = def.Type
			}
			for _, def := range n.TypeDefs {
				j.learnFields(def.Type)
			}
		}
		call := n.Name + "()"
		j.learnType(call, n.ReturnType)
		j.learnResult(call, n.Body)
		names := make([]string, 0, len(n.Params))
		for _, param := range n.Params {
			names = append(names, param.Name)
			param.Type.IsArray = param.Type.IsArray || param.Variadic
			j.learnType(param.Name, param.Type)
			if param.Default != nil && !j.isTrueFalse(param.Default) {
				j.mark(param.Name, noFlag)
			}
		}
		j.addFunction(call, names)
	case *ast.LetStmt:
		j.learnValue(n.Name, n.Value)
	case *ast.ForExpr:
		j.learnElements([]string{n.Variable}, []ast.ExprNode{n.Iterable})
		if n.Index != "" {
			j.mark(n.Index, noFlag|noList|noData)
		}
	case *ast.FnCallExpr:
		j.learnCall(n, n.Args)
	case *ast.PipeExpr:
		j.learnCall(n, append([]ast.ExprNode{n.Input}, n.Args...))
	}
	for _, child := range j.children(node) {
		j.learnFrom(child)
	}
}

func (j *judge) learnType(name string, t ast.TypeNode) {
	j.learnFields(t)
	if def, ok := j.types[t.Name]; ok {
		def.IsArray = def.IsArray || t.IsArray
		t = def
	}
	if t.IsArray {
		j.mark(name, noFlag)
		name += "[]"
	}
	kind := strings.ToLower(t.Name)
	if !slices.Contains([]string{"", "any", "bool"}, kind) {
		j.mark(name, noFlag)
	}
	if slices.Contains(scalars, kind) {
		j.mark(name, noList)
	}
}

// learnFields goes into the records written in t, and not into the types that t
// names, because a type can have itself in it.
func (j *judge) learnFields(t ast.TypeNode) {
	for _, field := range t.Fields {
		j.learnType("."+field.Name, field.Type)
	}
}

// learnValue notes that name can stand for value.
func (j *judge) learnValue(name string, value ast.ExprNode) {
	j.work++
	if lambda, ok := value.(*ast.LambdaExpr); ok {
		j.addFunction(name+"()", lambda.Params)
		if block, ok := lambda.Body.(*ast.BlockExpr); ok {
			j.learnResult(name+"()", block.Stmts)
		} else {
			j.learnValue(name+"()", lambda.Body)
		}
	}
	if j.isConstant(value) {
		j.mark(name, fixed)
	}
	if !j.isData(value) {
		j.mark(name, noData)
	}
	if !j.isTrueFalse(value) || !j.hasOnlyChecks(value) {
		j.mark(name, noFlag)
	}
	if !j.isCollection(value) {
		j.mark(name, noList)
	}
	if j.isFlag(value) {
		j.mark(name, trueFalse)
	}
	if of := nameOf(value); of != "" {
		j.mark(name+"[]", j.traits[of+"[]"])
		j.mark(name+"()", j.traits[of+"()"])
		for _, params := range j.params[of+"()"] {
			j.addFunction(name+"()", params)
		}
	}
}

// learnResult does the same for a function and what it returns at the end.
func (j *judge) learnResult(name string, stmts []ast.StmtNode) {
	if len(stmts) == 0 {
		return
	}
	switch last := stmts[resultAt(stmts)].(type) {
	case *ast.ReturnStmt:
		j.learnValue(name, last.Value)
	case *ast.ExprStmt:
		j.learnValue(name, last.Expr)
	}
}

// learnCall follows the arguments of a call into a function in this source, or
// into a lambda among them, which may get any of the others or their elements.
func (j *judge) learnCall(call ast.ExprNode, args []ast.ExprNode) {
	for _, params := range j.params[nameOf(call)] {
		for i, param := range params {
			if i < len(args) {
				j.learnValue(param, args[i])
			}
		}
	}
	var others []ast.ExprNode
	var params []string
	for _, arg := range args {
		if lambda, ok := arg.(*ast.LambdaExpr); ok {
			params = append(params, lambda.Params...)
			continue
		}
		others = append(others, arg)
		if _, ok := arg.(*ast.IdentExpr); ok {
			params = append(params, slices.Concat(j.params[nameOf(arg)+"()"]...)...)
			j.work += len(params)
		}
	}
	j.learnElements(params, others)
}

func (j *judge) learnElements(names []string, from []ast.ExprNode) {
	isLiteral := func(e ast.ExprNode) bool { _, ok := e.(*ast.LiteralExpr); return ok }
	onlyLiterals := !slices.ContainsFunc(from, func(e ast.ExprNode) bool { return !isLiteral(e) })
	var t trait
	for _, value := range from {
		if !j.isTrueFalse(value) {
			t |= noFlag
		}
		if isLiteral(value) && !onlyLiterals {
			continue // where to start, or how many
		}
		if j.isConstant(value) {
			t |= fixed | noList
		}
		if !j.isData(value) {
			t |= noData
		}
		t |= (j.traits[nameOf(value)] | j.traits[nameOf(value)+"[]"]) & noList
	}
	for _, name := range names {
		j.mark(name, t)
	}
}

// pathTo returns the operator at pos and the nodes around it, up to node, or nil
// if it is not there. The functions below judge a correction by them.
func (j *judge) pathTo(node any, pos ast.Position) []any {
	if expr, ok := node.(ast.ExprNode); ok && isTruthValue(expr) && expr.ExprPos() == pos {
		return []any{node}
	}
	for _, child := range j.children(node) {
		if path := j.pathTo(child, pos); path != nil {
			return append(path, node) // from the operator up
		}
	}
	return nil
}

// children returns the nodes directly below node.
func (j *judge) children(node any) []any {
	if j.work++; j.work > maxWork {
		return nil
	}
	var nodes []any
	var collect func(v reflect.Value)
	collect = func(v reflect.Value) {
		switch v.Kind() {
		case reflect.Interface:
			collect(v.Elem())
		case reflect.Pointer:
			if !v.IsNil() {
				nodes = append(nodes, v.Interface())
			}
		case reflect.Struct:
			for i := range v.NumField() {
				collect(v.Field(i))
			}
		case reflect.Slice:
			for i := range v.Len() {
				collect(v.Index(i))
			}
		}
	}
	if v := reflect.ValueOf(node); v.Kind() == reflect.Pointer && !v.IsNil() {
		collect(v.Elem())
	}
	return nodes
}

// joinsChecks reports whether every and, or, not and in that the operator is a
// part of, or that is a part of it, applies to checks. In `role == "x" or "y"`
// the author must have meant another comparison: "y" alone is always true.
func (j *judge) joinsChecks(path []any) bool {
	for _, node := range slices.Backward(path) {
		if expr, ok := node.(ast.ExprNode); ok && isTruthValue(expr) {
			return j.hasOnlyChecks(expr) // the outermost one
		}
	}
	return len(path) > 0
}

// hasOnlyChecks reports whether every and, or, not and in below node, and node
// itself, applies to checks.
func (j *judge) hasOnlyChecks(node any) bool {
	ok := true
	switch n := node.(type) {
	case *ast.UnaryExpr:
		ok = n.Op != "!" || j.isCheck(n.Operand)
	case *ast.BinaryExpr:
		ok = !isLogical(n) || j.isCheck(n.Left) && j.isCheck(n.Right)
	case *ast.InExpr:
		ok = j.isCheck(n)
	}
	return ok && !slices.ContainsFunc(j.children(node), func(child any) bool { return !j.hasOnlyChecks(child) })
}

// isPutToUse reports whether everything around the operator uses what it gives.
func (j *judge) isPutToUse(path []any) bool {
	for i, node := range path[1:] {
		if !j.uses(node, path[i]) {
			return false
		}
	}
	return true
}

// uses reports whether the result of node, or what it does, depends on child, a
// node directly below it. A true or false has to be used as such, and not as an
// index, say. The answer is no wherever that is not certain.
func (j *judge) uses(node, child any) bool {
	value, _ := child.(ast.ExprNode)
	flag := j.isFlag(value)
	switch n := node.(type) {
	case *ast.ExprStmt, *ast.LetStmt, *ast.ReturnStmt, *ast.LambdaExpr, *ast.ArrayExpr, *ast.InterpolatedStringExpr:
		return true
	case *ast.FnCallExpr:
		return j.params[nameOf(n)] == nil // or it is in this source, and may not use it
	case *ast.FnAST:
		if at := indexOf(n.Body, child); at >= 0 {
			return j.reaches(n, n.Body, at)
		}
		// A default or a helper is used like a let before the body.
		before := &ast.LetStmt{}
		if helper, ok := child.(*ast.FnAST); ok {
			before.Name = helper.Name
		}
		for _, param := range n.Params {
			if value != nil && param.Default == value {
				before.Name = param.Name
			}
		}
		return j.reaches(n, append([]ast.StmtNode{before}, n.Body...), 0)
	case *ast.BlockExpr:
		return j.reaches(n, n.Stmts, indexOf(n.Stmts, child))
	case *ast.BinaryExpr:
		if isTruthValue(n) && !isLogical(n) {
			return j.isCheck(n) && j.isCheck(value)
		}
		return !flag || isLogical(n) || n.Op == "++"
	case *ast.UnaryExpr:
		return !flag || n.Op == "!"
	case *ast.InExpr:
		return j.isData(value) // of a map, only the keys count
	case *ast.IfExpr:
		if value == n.Condition {
			return j.isCheck(value) // a text or a list is as good as true
		}
		return j.isCheck(n.Condition) && j.hasOnlyChecks(n.Condition)
	case *ast.CoalesceExpr:
		return value == n.Left || j.isData(n.Left)
	case *ast.TryExpr:
		return value == n.Expr || !j.isConstant(n.Expr)
	case *ast.MatchExpr:
		taken := map[string]bool{}
		for _, arm := range n.Arms {
			lit, ok := arm.Pattern.(*ast.LiteralPattern)
			if arm.Body == value {
				return !j.isConstant(n.Subject) && (!ok || !taken[fmt.Sprint(lit.Value)])
			}
			if !ok {
				return false // it may take everything that a later arm is for
			}
			taken[fmt.Sprint(lit.Value)] = true
		}
		return false
	case *ast.ForExpr:
		if value == n.Body {
			return j.isCollection(n.Iterable)
		}
		names := map[string]bool{}
		j.addNames(names, n.Body)
		return names[n.Variable] && j.isPutToUseIn([]any{n}, n.Body, n.Variable)
	case *ast.PipeExpr:
		return j.params[nameOf(n)] == nil && (!flag || value != n.Input && n.Function != "")
	case *ast.ObjectExpr:
		at := slices.IndexFunc(n.Fields, func(f ast.ObjectField) bool { return f.Value == value })
		if n.Fields[at].Spread {
			return j.isData(value)
		}
		return !slices.ContainsFunc(n.Fields[at+1:], func(f ast.ObjectField) bool {
			return f.Spread && !j.isData(f.Value) || !f.Spread && f.Key == n.Fields[at].Key
		})
	case *ast.IndexExpr:
		return !flag && (value == n.Index || j.isData(value))
	case *ast.FieldAccessExpr:
		return j.isData(value)
	case *ast.SpreadExpr, *ast.QueryExpr:
		return !flag
	}
	return false
}

// reaches reports whether the statement at index at of block gives the result, or
// is a let and every place that mentions it puts it to use.
func (j *judge) reaches(block any, stmts []ast.StmtNode, at int) bool {
	let, ok := stmts[at].(*ast.LetStmt)
	if !ok {
		return j.isUsed(stmts, at)
	}
	reached, known := j.reached[let]
	if !known {
		reached = j.work <= maxWork && j.isUsed(stmts, at) && !slices.ContainsFunc(stmts[at+1:], func(s ast.StmtNode) bool {
			return !j.isPutToUseIn([]any{block}, s, let.Name)
		})
		j.reached[let] = reached
	}
	return reached
}

// isPutToUseIn reports whether that holds for every mention of name in node.
// around has the nodes around it, from the outside in.
func (j *judge) isPutToUseIn(around []any, node any, name string) bool {
	around = append(around, node)
	mentioned := false
	switch n := node.(type) {
	case *ast.IdentExpr:
		mentioned = n.Name == name
	case *ast.FnCallExpr:
		mentioned = n.Name == name
	case *ast.PipeExpr:
		mentioned = n.Function == name
	}
	if mentioned {
		path := slices.Clone(around)
		slices.Reverse(path)
		if !j.joinsChecks(path) || !j.isPutToUse(path) {
			return false
		}
	}
	return !slices.ContainsFunc(j.children(node), func(child any) bool { return !j.isPutToUseIn(around, child, name) })
}

func indexOf(stmts []ast.StmtNode, node any) int {
	return slices.IndexFunc(stmts, func(s ast.StmtNode) bool { return s == node })
}

// droppedIn returns the statement with the operator in it if nothing uses its
// value, or nil. For a let that takes the whole block, so it has to be complete.
func (j *judge) droppedIn(path []any, complete bool) ast.StmtNode {
	for i, node := range path {
		var stmts []ast.StmtNode
		switch n := node.(type) {
		case *ast.FnAST:
			stmts = n.Body
		case *ast.BlockExpr:
			stmts = n.Stmts
		}
		if len(stmts) == 0 {
			continue
		}
		at := indexOf(stmts, path[i-1])
		if at < 0 || j.isUsed(stmts, at) {
			continue
		}
		let, isLet := stmts[at].(*ast.LetStmt)
		if !isLet {
			return stmts[at]
		}
		names := map[string]bool{}
		for i, stmt := range stmts {
			if i != at {
				j.addNames(names, stmt)
			}
		}
		if complete && !names[let.Name] {
			return stmts[at]
		}
	}
	return nil
}

// resultAt returns the index of the statement that gives the result.
func resultAt(stmts []ast.StmtNode) int {
	last := slices.IndexFunc(stmts, func(s ast.StmtNode) bool { _, ok := s.(*ast.ReturnStmt); return ok })
	if last < 0 {
		last = len(stmts) - 1
	}
	return last
}

// mayAct reports whether node calls something, which can then have an effect
// that has nothing to do with its value.
func (j *judge) mayAct(node any) bool {
	switch node.(type) {
	case *ast.FnCallExpr, *ast.PipeExpr, *ast.QueryExpr:
		return true
	}
	return slices.ContainsFunc(j.children(node), j.mayAct)
}

// isUsed reports whether the value of the statement at index at is the result
// of the block, or a let that goes into the result.
func (j *judge) isUsed(stmts []ast.StmtNode, at int) bool {
	last := resultAt(stmts)
	needed := map[string]bool{} // names whose values go into the result
	for i := last; i >= at; i-- {
		let, isLet := stmts[i].(*ast.LetStmt)
		used := i == last && !isLet || isLet && needed[let.Name]
		if i == at {
			return used
		}
		if isLet {
			delete(needed, let.Name)
		}
		if used {
			j.addNames(needed, stmts[i])
		}
	}
	return false // it comes after the return
}

// addNames adds the names that node uses to names, without those that a lambda,
// a for or a let in it defines.
func (j *judge) addNames(names map[string]bool, node any) {
	inner := map[string]bool{}
	switch n := node.(type) {
	case *ast.IdentExpr:
		names[n.Name] = true
	case *ast.FnCallExpr:
		names[n.Name] = true
	case *ast.PipeExpr:
		names[n.Function] = true
	case *ast.LambdaExpr:
		j.addNames(inner, n.Body)
		for _, param := range n.Params {
			delete(inner, param)
		}
		maps.Copy(names, inner)
		return
	case *ast.ForExpr:
		j.addNames(names, n.Iterable)
		j.addNames(inner, n.Body)
		delete(inner, n.Variable)
		delete(inner, n.Index)
		maps.Copy(names, inner)
		return
	case *ast.BlockExpr:
		for _, stmt := range slices.Backward(n.Stmts) {
			if let, ok := stmt.(*ast.LetStmt); ok {
				delete(inner, let.Name)
			}
			j.addNames(inner, stmt)
		}
		maps.Copy(names, inner)
		return
	}
	for _, child := range j.children(node) {
		j.addNames(names, child)
	}
}

// isCheck reports whether expr can be true or false depending on the data. A
// name can, unless the source says what it holds: whether that is a flag or a
// text, a parser cannot tell otherwise.
func (j *judge) isCheck(expr ast.ExprNode) bool {
	switch e := expr.(type) {
	case *ast.UnaryExpr:
		return e.Op == "!" // hasOnlyChecks looks at what it applies to
	case *ast.CoalesceExpr:
		return j.isCheck(e.Left) && j.isTrueFalse(e.Right)
	case *ast.InExpr:
		return !j.isConstant(e) && !j.isFlag(e.Value) && !isLambda(e.Value) && j.isCollection(e.Collection)
	case *ast.BinaryExpr:
		if isLogical(e) || !isTruthValue(e) {
			return isLogical(e)
		}
		if j.isFlag(e.Left) || j.isFlag(e.Right) {
			return (e.Op == "==" || e.Op == "!=") && j.isTrueFalse(e.Left) && j.isTrueFalse(e.Right)
		}
		return !j.isConstant(e) && !isLambda(e.Left) && !isLambda(e.Right)
	}
	return isLookup(expr) && !j.isConstant(expr) && !j.has(expr, noFlag) && !j.isInScalar(expr)
}

// isInScalar reports whether expr looks for something in a text or a number.
func (j *judge) isInScalar(expr ast.ExprNode) bool {
	switch e := expr.(type) {
	case *ast.FieldAccessExpr:
		return j.has(e.Object, noList)
	case *ast.IndexExpr:
		return j.has(e.Object, noList)
	}
	return false
}

// isFlag reports whether expr is true or false and nothing else.
func (j *judge) isFlag(expr ast.ExprNode) bool {
	return isTruthValue(expr) || isLookup(expr) && j.has(expr, trueFalse)
}

func (j *judge) isTrueFalse(expr ast.ExprNode) bool {
	lit, ok := expr.(*ast.LiteralExpr)
	return ok && lit.Type == "bool" || j.isCheck(expr)
}

func isLambda(expr ast.ExprNode) bool {
	_, ok := expr.(*ast.LambdaExpr)
	return ok
}

// isData reports whether expr is looked up or worked out from names, so that it
// can be anything.
func (j *judge) isData(expr ast.ExprNode) bool {
	return isLookup(expr) && !j.isConstant(expr) && !j.has(expr, noData)
}

func isLookup(expr ast.ExprNode) bool {
	switch expr.(type) {
	case *ast.IdentExpr, *ast.FieldAccessExpr, *ast.IndexExpr, *ast.FnCallExpr, *ast.PipeExpr:
		return true
	}
	return false
}

// isLogical reports whether expr is an and, or, not or in.
func isLogical(expr ast.ExprNode) bool {
	switch e := expr.(type) {
	case *ast.InExpr:
		return true
	case *ast.UnaryExpr:
		return e.Op == "!"
	case *ast.BinaryExpr:
		return e.Op == "&&" || e.Op == "||"
	}
	return false
}

// isTruthValue reports whether expr is an operator that gives true or false.
func isTruthValue(expr ast.ExprNode) bool {
	comparison, ok := expr.(*ast.BinaryExpr)
	return isLogical(expr) || ok && slices.Contains([]string{"==", "!=", "<", ">", "<=", ">="}, comparison.Op)
}

// isCollection reports whether something can be found in expr. Nothing is ever
// in a text or a number.
func (j *judge) isCollection(expr ast.ExprNode) bool {
	switch e := expr.(type) {
	case *ast.ArrayExpr:
		return len(e.Elements) > 0
	case *ast.ObjectExpr:
		return len(e.Fields) > 0
	case *ast.CoalesceExpr:
		switch e.Right.(type) {
		case *ast.ArrayExpr, *ast.ObjectExpr:
			return j.isCollection(e.Left)
		}
		return j.isCollection(e.Left) && j.isCollection(e.Right)
	case *ast.IdentExpr:
		return !j.has(e, noList) // it may be a list written in the source
	}
	return j.isData(expr) && !j.has(expr, noList) && !j.isInScalar(expr)
}

// isConstant reports whether node has nothing to do with the data, because there
// is no name in it, or it only picks something from a constant.
func (j *judge) isConstant(node any) bool {
	known, ok := j.constant[node]
	if !ok {
		if j.work++; j.work > maxWork {
			return true
		}
		known = j.worksOutConstant(node)
		j.constant[node] = known
	}
	return known
}

func (j *judge) worksOutConstant(node any) bool {
	switch n := node.(type) {
	case *ast.IdentExpr:
		return j.has(n, fixed)
	case *ast.QueryExpr:
		return false
	case *ast.LambdaExpr:
		return true
	case *ast.FieldAccessExpr:
		return !j.isData(n.Object) // in `{k: "x", j: a}.k` the name is not what it picks
	case *ast.IndexExpr:
		return !j.isData(n.Object)
	case *ast.FnCallExpr:
		if j.has(n, fixed) {
			return true
		}
	case *ast.PipeExpr:
		if j.has(n, fixed) {
			return true
		}
	}
	return !slices.ContainsFunc(j.children(node), func(child any) bool { return !j.isConstant(child) })
}

// isConstantName reports whether tok looks like a constant but is a name in DTL,
// such as TRUE or nil.
func isConstantName(tok lexer.Token) bool {
	return tok.Type == lexer.TokenIdent && slices.Contains([]string{"true", "false", "null", "nil", "none"}, strings.ToLower(tok.Val))
}

// isMiscased reports whether tok would be a word operator in lower case.
func isMiscased(tok lexer.Token) bool {
	return tok.Type == lexer.TokenIdent && wordOperator(tok) != ""
}

// tookOperand reports whether the operator at index at parsed, with something
// after it. A colon after that is a sign of two entries without a comma between
// them, as in `{a: Not b: c}`.
func (p *Parser) tookOperand(at int) bool {
	if len(p.errors) == 0 {
		return true
	}
	operand := at + 1
	for operand < len(p.tokens) && isLayoutToken(p.tokens[operand].Type) {
		operand++
	}
	return p.errorAt > operand && p.errorAt < len(p.tokens) && p.tokens[p.errorAt].Type != lexer.TokenColon
}

// wordOperator returns the word operator tok spells in any letter case, or "".
// Keywords are case-sensitive, so AND and Or lex as plain names.
func wordOperator(tok lexer.Token) string {
	op := strings.ToLower(tok.Val)
	kw, _ := lexer.KeywordType(op)
	if (tok.Type == lexer.TokenIdent || tok.Type == kw) && slices.Contains([]string{"and", "or", "not", "in"}, op) {
		return op
	}
	return ""
}

// --- Function Declaration ---

func (p *Parser) parseFunction() *ast.FnAST {
	p.skipNewlines()

	// Parse local type definitions before the fn keyword.
	var typeDefs []ast.TypeDefStmt
	for p.current.Type == lexer.TokenTypeKw {
		td := p.parseTypeDef()
		typeDefs = append(typeDefs, td)
		p.skipNewlines()
	}

	fnTok := p.expect(lexer.TokenFn)
	fn := &ast.FnAST{Pos: fnTok.Pos, TypeDefs: typeDefs}

	// Function name (may include :: namespacing, but that's encoded in the store fullName)
	nameTok := p.expect(lexer.TokenIdent)
	fn.Name = nameTok.Val

	// Parameters
	p.expect(lexer.TokenLParen)
	fn.Params = p.parseParams()
	p.expect(lexer.TokenRParen)

	// Return type
	p.expect(lexer.TokenThinArrow)
	fn.ReturnType = p.parseType()

	p.skipNewlines()

	// Body: one-liner (=>) or block (:)
	switch p.current.Type {
	case lexer.TokenArrow:
		p.advance()
		p.skipNewlines()
		// If the next token is INDENT, treat as block body (=> can be used interchangeably with :)
		if p.current.Type == lexer.TokenIndent {
			fn.Body = p.parseBlock()
		} else {
			fn.IsOneLiner = true
			expr := p.parseExpr()
			fn.Body = []ast.StmtNode{&ast.ExprStmt{Pos: expr.ExprPos(), Expr: expr}}
		}
	case lexer.TokenColon:
		p.advance()
		fn.Body = p.parseBlock()
	default:
		p.addError("expected => or : after return type")
	}

	return fn
}

func (p *Parser) parseParams() []ast.ParamNode {
	params := make([]ast.ParamNode, 0, 4)
	for {
		// Parameter lists may span lines (the `(` … `)` is brace-delimited, so
		// the newlines/indentation the lexer emits inside it are insignificant).
		p.skipLayout()
		if p.current.Type == lexer.TokenRParen {
			break
		}
		param := p.parseParam()
		params = append(params, param)
		p.skipLayout()
		if p.current.Type != lexer.TokenComma {
			break
		}
		p.advance() // consume comma
	}
	return params
}

func (p *Parser) parseParam() ast.ParamNode {
	param := ast.ParamNode{Pos: p.current.Pos}

	// Variadic: ...name
	if p.current.Type == lexer.TokenEllipsis {
		p.advance()
		param.Variadic = true
	}

	nameTok := p.expectName()
	param.Name = nameTok.Val

	p.expect(lexer.TokenColon)
	param.Type = p.parseType()

	// Optional default value
	if p.current.Type == lexer.TokenAssign {
		p.advance()
		param.Default = p.parseExpr()
	}

	return param
}

func (p *Parser) parseType() ast.TypeNode {
	p.depth++
	defer func() { p.depth-- }()
	if p.depth > maxParseDepth {
		p.addError("maximum type nesting depth exceeded")
		p.advance()
		return ast.TypeNode{}
	}
	// Record type: record { name: string, age: int }
	if p.current.Type == lexer.TokenRecord {
		return p.parseRecordType()
	}

	tn := ast.TypeNode{Pos: p.current.Pos}
	nameTok := p.expect(lexer.TokenIdent)
	tn.Name = nameTok.Val

	// Check for array suffix []
	if p.current.Type == lexer.TokenLBracket {
		p.advance()
		p.expect(lexer.TokenRBracket)
		tn.IsArray = true
	}
	return tn
}

// parseRecordType parses: record { name: type, name?: type, ... }
func (p *Parser) parseRecordType() ast.TypeNode {
	tn := ast.TypeNode{Pos: p.current.Pos, Name: "record"}
	p.advance() // consume 'record'

	p.expect(lexer.TokenLBrace)
	p.skipNewlines()

	fields := make([]ast.RecordField, 0, 4)
	for p.current.Type != lexer.TokenRBrace && p.current.Type != lexer.TokenEOF {
		field := ast.RecordField{Pos: p.current.Pos}
		nameTok := p.expectName()
		field.Name = nameTok.Val

		// Optional marker: name?
		if p.current.Type == lexer.TokenQuestion {
			field.Optional = true
			p.advance() // consume ?
		}

		p.expect(lexer.TokenColon)
		p.skipNewlines()
		field.Type = p.parseType()
		fields = append(fields, field)

		p.skipNewlines()
		if p.current.Type == lexer.TokenComma {
			p.advance()
			p.skipNewlines()
		} else {
			break
		}
	}

	p.expect(lexer.TokenRBrace)
	tn.Fields = fields

	// Check for array suffix []
	if p.current.Type == lexer.TokenLBracket {
		p.advance()
		p.expect(lexer.TokenRBracket)
		tn.IsArray = true
	}
	return tn
}

// parseTypeDef parses: type Name = record { ... }
func (p *Parser) parseTypeDef() ast.TypeDefStmt {
	pos := p.current.Pos
	p.advance() // consume 'type'

	nameTok := p.expect(lexer.TokenIdent)
	p.expect(lexer.TokenAssign)
	p.skipNewlines()

	typNode := p.parseType()
	return ast.TypeDefStmt{Pos: pos, Name: nameTok.Val, Type: typNode}
}

// --- Block Parsing ---

const valueNotUsed = "; the value before it is not used"

func (p *Parser) parseBlock() []ast.StmtNode {
	stmts := make([]ast.StmtNode, 0, 4)

	p.skipNewlines()

	// Expect INDENT
	if p.current.Type == lexer.TokenIndent {
		p.advance()
	}

	for p.current.Type != lexer.TokenDedent && p.current.Type != lexer.TokenEOF && p.current.Type != lexer.TokenRParen {
		p.skipNewlines()
		if p.current.Type == lexer.TokenDedent || p.current.Type == lexer.TokenEOF || p.current.Type == lexer.TokenRParen {
			break
		}
		stmt := p.parseStmt()
		if stmt != nil {
			stmts = append(stmts, stmt)
		}
		if len(p.errors) == 0 && !p.atStmtEnd(stmt) {
			msg := p.unexpectedAfter("statement")
			if _, ok := stmt.(*ast.ExprStmt); ok && p.match(lexer.TokenLet, lexer.TokenReturn, lexer.TokenUse) {
				msg += valueNotUsed
				if len(p.tokens) <= maxJudgedTokens && !newJudge().mayAct(stmt) {
					msg += ", so a check there does not change the result unless it raises"
				}
			}
			p.addError(msg)
		}
		p.skipNewlines()
	}

	if p.current.Type == lexer.TokenDedent {
		p.advance()
	}

	return stmts
}

// atStmtEnd reports whether stmt, just parsed, is properly finished. A
// statement ends with its line. Without this check the unused rest of a line
// became a statement of its own: `return a == b c` returned `a == b` and left
// `c` behind as dead code.
func (p *Parser) atStmtEnd(stmt ast.StmtNode) bool {
	switch p.current.Type {
	case lexer.TokenNewline, lexer.TokenDedent, lexer.TokenEOF, lexer.TokenRParen:
		return true
	case lexer.TokenLet, lexer.TokenReturn, lexer.TokenUse:
		// These only ever start a statement, so `let y = x return y` on one
		// line is unambiguous. Only a let or a use may come before them: the
		// value of anything else would be dropped, as the check was in
		// `x.site == site return x.active`.
		switch stmt.(type) {
		case *ast.LetStmt, *ast.UseStmt:
			return true
		}
	}
	// if, match and for consume the line break after them.
	switch p.tokens[p.pos-1].Type {
	case lexer.TokenNewline, lexer.TokenDedent:
		return true
	}
	return false
}

func (p *Parser) parseStmt() ast.StmtNode {
	switch p.current.Type {
	case lexer.TokenLet:
		return p.parseLetStmt()
	case lexer.TokenReturn:
		return p.parseReturnStmt()
	case lexer.TokenUse:
		return p.parseUseStmt()
	default:
		expr := p.parseExpr()
		if expr == nil {
			return nil
		}
		return &ast.ExprStmt{Pos: expr.ExprPos(), Expr: expr}
	}
}

func (p *Parser) parseUseStmt() *ast.UseStmt {
	useTok := p.advance() // consume 'use'
	namespace := p.useSegment()

	// Pack ids are dotted and may be hyphenated — com.muono.work-control — and
	// neither '.' nor '-' is an identifier character, so the lexer hands us
	// IDENT ((DOT | MINUS) IDENT)*. Joining them here is what lets the
	// executor build the app:<packID>::<name> key the function registry
	// actually uses. A use statement ends at its line, so reading '-' as part
	// of the path takes nothing away: there is no expression for it to start.
	for p.current.Type == lexer.TokenDot || p.current.Type == lexer.TokenMinus {
		sep := p.advance().Val
		namespace += sep + p.useSegment()
	}

	return &ast.UseStmt{Pos: useTok.Pos, Namespace: namespace}
}

// useSegment reads one segment of a use path. A keyword is a word like any
// other there (com.example.query, work-record), so it is taken as written.
func (p *Parser) useSegment() string {
	if kw, ok := lexer.KeywordType(p.current.Val); ok && kw == p.current.Type {
		return p.advance().Val
	}
	return p.expect(lexer.TokenIdent).Val
}

func (p *Parser) parseLetStmt() *ast.LetStmt {
	letTok := p.advance() // consume 'let'
	nameTok := p.expect(lexer.TokenIdent)
	p.expect(lexer.TokenAssign)
	p.skipNewlines()
	value := p.parseExpr()
	return &ast.LetStmt{Pos: letTok.Pos, Name: nameTok.Val, Value: value}
}

func (p *Parser) parseReturnStmt() *ast.ReturnStmt {
	retTok := p.advance() // consume 'return'
	value := p.parseExpr()
	return &ast.ReturnStmt{Pos: retTok.Pos, Value: value}
}

// --- Expression Parsing (Pratt-style precedence climbing) ---

func (p *Parser) parseExpr() ast.ExprNode {
	p.depth++
	defer func() { p.depth-- }()
	if p.depth > maxParseDepth {
		p.addError("maximum expression nesting depth exceeded")
		p.advance()
		return &ast.LiteralExpr{Pos: p.current.Pos, Value: nil, Type: "null"}
	}
	return p.parsePipe()
}

// Pipe has the lowest precedence: expr | func(args)
func (p *Parser) parsePipe() ast.ExprNode {
	left := p.parseCoalesce()

	for p.current.Type == lexer.TokenPipe {
		p.advance()
		p.skipNewlines()
		pos := p.current.Pos

		// The right side of a pipe is a function call
		// Could be: ident(args) or just ident()
		if p.current.Type == lexer.TokenIdent {
			name := p.parseFunctionName()

			var args []ast.ExprNode
			if p.current.Type == lexer.TokenLParen {
				p.advance()
				args = p.parseArgList()
				p.expect(lexer.TokenRParen)
			}
			left = &ast.PipeExpr{
				Pos:      pos,
				Input:    left,
				Function: name,
				Args:     args,
			}
		} else {
			// Pipe into lambda shorthand: values | > 0 means values | filter(x => x > 0)
			// For now, parse any expression as a lambda body
			expr := p.parseCoalesce()
			left = &ast.PipeExpr{
				Pos:      pos,
				Input:    left,
				Function: "",
				Args:     []ast.ExprNode{expr},
			}
		}
	}
	return left
}

func (p *Parser) parseFunctionName() string {
	// Handle namespaced names: system::math::clamp, team:analytics::score
	name := p.advance().Val

	// Handle prefix:scope namespaces (team:analytics, user:john, app:myapp).
	// A single colon followed by ident then :: indicates a scoped namespace prefix.
	// We use lookahead to avoid consuming colons meant for type annotations.
	if p.current.Type == lexer.TokenColon {
		savedPos, savedCurrent := p.pos, p.current
		p.advance() // consume :
		if p.current.Type == lexer.TokenIdent {
			scopeTok := p.advance() // consume ident (e.g., "analytics")
			if p.current.Type == lexer.TokenColonColon {
				// Confirmed: team:analytics:: pattern
				name += ":" + scopeTok.Val
			} else {
				// Not a namespace pattern — restore parser state
				p.pos, p.current = savedPos, savedCurrent
			}
		} else {
			// Colon not followed by ident — restore
			p.pos, p.current = savedPos, savedCurrent
		}
	}

	// Handle :: namespace separators
	for p.current.Type == lexer.TokenColonColon {
		p.advance()
		// A namespaced segment is normally an identifier, but a few reserved
		// keywords (notably `query`) are also valid as the trailing name —
		// e.g. `dataset::query` is grammar-level sugar for the keyword form.
		if p.current.Type == lexer.TokenIdent || p.current.Type == lexer.TokenQuery {
			next := p.advance()
			name += "::" + next.Val
		} else {
			p.expect(lexer.TokenIdent) // emits "expected a name" error
			break
		}
	}
	return name
}

// ?? (null coalescing)
func (p *Parser) parseCoalesce() ast.ExprNode {
	left := p.parseOr()
	for p.current.Type == lexer.TokenQQ {
		p.advance()
		p.skipNewlines()
		right := p.parseOr()
		left = &ast.CoalesceExpr{Pos: left.ExprPos(), Left: left, Right: right}
	}
	return left
}

// || / or
func (p *Parser) parseOr() ast.ExprNode {
	left := p.parseAnd()
	for p.current.Type == lexer.TokenPipePipe || p.current.Type == lexer.TokenOr {
		op := p.advance()
		p.skipNewlines()
		right := p.parseAnd()
		left = &ast.BinaryExpr{Pos: op.Pos, Op: "||", Left: left, Right: right}
	}
	return left
}

// && / and
func (p *Parser) parseAnd() ast.ExprNode {
	left := p.parseNot()
	for p.current.Type == lexer.TokenAmpAmp || p.current.Type == lexer.TokenAnd {
		op := p.advance()
		p.skipNewlines()
		right := p.parseNot()
		left = &ast.BinaryExpr{Pos: op.Pos, Op: "&&", Left: left, Right: right}
	}
	return left
}

// ! / not (unary, right-associative)
func (p *Parser) parseNot() ast.ExprNode {
	if p.current.Type == lexer.TokenBang || p.current.Type == lexer.TokenNot {
		p.depth++
		defer func() { p.depth-- }()
		if p.depth > maxParseDepth {
			p.addError("maximum expression nesting depth exceeded")
			p.advance()
			return &ast.LiteralExpr{Pos: p.current.Pos, Value: nil, Type: "null"}
		}
		op := p.advance()
		operand := p.parseNot()
		return &ast.UnaryExpr{Pos: op.Pos, Op: "!", Operand: operand}
	}
	return p.parseComparison()
}

// ==, !=, <, >, <=, >=, in
func (p *Parser) parseComparison() ast.ExprNode {
	left := p.parseAddition()
	if p.match(lexer.TokenEq, lexer.TokenNe, lexer.TokenGt, lexer.TokenLt, lexer.TokenGe, lexer.TokenLe) {
		op := p.advance()
		p.skipNewlines()
		right := p.parseAddition()
		left = &ast.BinaryExpr{Pos: op.Pos, Op: op.Val, Left: left, Right: right}
	} else if !p.suppressInOp && p.current.Type == lexer.TokenIn {
		inTok := p.advance()
		p.skipNewlines()
		collection := p.parseAddition()
		left = &ast.InExpr{Pos: inTok.Pos, Value: left, Collection: collection}
	}
	return left
}

// +, -, ++ (string concat)
func (p *Parser) parseAddition() ast.ExprNode {
	left := p.parseMultiply()
	for p.match(lexer.TokenPlus, lexer.TokenMinus, lexer.TokenPlusPlus) {
		op := p.advance()
		p.skipNewlines()
		right := p.parseMultiply()
		left = &ast.BinaryExpr{Pos: op.Pos, Op: op.Val, Left: left, Right: right}
	}
	return left
}

// *, /, %
func (p *Parser) parseMultiply() ast.ExprNode {
	left := p.parseUnary()
	for p.match(lexer.TokenStar, lexer.TokenSlash, lexer.TokenPercent) {
		op := p.advance()
		p.skipNewlines()
		right := p.parseUnary()
		left = &ast.BinaryExpr{Pos: op.Pos, Op: op.Val, Left: left, Right: right}
	}
	return left
}

// Unary: -x, !x
func (p *Parser) parseUnary() ast.ExprNode {
	if p.current.Type == lexer.TokenMinus || p.current.Type == lexer.TokenBang {
		p.depth++
		defer func() { p.depth-- }()
		if p.depth > maxParseDepth {
			p.addError("maximum expression nesting depth exceeded")
			p.advance()
			return &ast.LiteralExpr{Pos: p.current.Pos, Value: nil, Type: "null"}
		}
	}
	if p.current.Type == lexer.TokenMinus {
		op := p.advance()
		operand := p.parseUnary()
		return &ast.UnaryExpr{Pos: op.Pos, Op: "-", Operand: operand}
	}
	if p.current.Type == lexer.TokenBang {
		op := p.advance()
		operand := p.parseUnary()
		return &ast.UnaryExpr{Pos: op.Pos, Op: "!", Operand: operand}
	}
	return p.parsePostfix()
}

// Postfix: field access, optional chaining, indexing, function call
func (p *Parser) parsePostfix() ast.ExprNode {
	left := p.parsePrimary()
	optionalChain := false

	for {
		switch p.current.Type {
		case lexer.TokenDot:
			p.advance()
			fieldTok := p.expectName()
			left = &ast.FieldAccessExpr{
				Pos: fieldTok.Pos, Object: left, Field: fieldTok.Val, Optional: optionalChain,
			}
		case lexer.TokenQDot:
			pos := p.current.Pos
			p.advance()
			optionalChain = true
			if p.current.Type == lexer.TokenLBracket {
				p.advance()
				index := p.parseExpr()
				p.expect(lexer.TokenRBracket)
				left = &ast.IndexExpr{Pos: pos, Object: left, Index: index, Optional: true}
			} else {
				fieldTok := p.expectName()
				left = &ast.FieldAccessExpr{
					Pos: fieldTok.Pos, Object: left, Field: fieldTok.Val, Optional: true,
				}
			}
		case lexer.TokenLBracket:
			pos := p.current.Pos
			p.advance()
			index := p.parseExpr()
			p.expect(lexer.TokenRBracket)
			left = &ast.IndexExpr{Pos: pos, Object: left, Index: index, Optional: optionalChain}
		case lexer.TokenLParen:
			// Function call on an expression (e.g., result of field access)
			if ident, ok := left.(*ast.IdentExpr); ok {
				pos := ident.Pos
				p.advance()
				args := p.parseArgList()
				p.expect(lexer.TokenRParen)
				left = &ast.FnCallExpr{Pos: pos, Name: ident.Name, Args: args}
			} else {
				return left
			}
		default:
			return left
		}
	}
}

// --- Primary Expressions ---

func (p *Parser) parsePrimary() ast.ExprNode {
	switch p.current.Type {
	case lexer.TokenInt:
		return p.parseInt()
	case lexer.TokenFloat:
		return p.parseFloat()
	case lexer.TokenString:
		return p.parseString()
	case lexer.TokenStringStart:
		return p.parseInterpolatedString()
	case lexer.TokenTrue:
		tok := p.advance()
		return &ast.LiteralExpr{Pos: tok.Pos, Value: true, Type: "bool"}
	case lexer.TokenFalse:
		tok := p.advance()
		return &ast.LiteralExpr{Pos: tok.Pos, Value: false, Type: "bool"}
	case lexer.TokenNull:
		tok := p.advance()
		return &ast.LiteralExpr{Pos: tok.Pos, Value: nil, Type: "null"}
	case lexer.TokenIdent:
		// A single unparenthesised parameter: `x => x * 2`. Only an arrow
		// immediately after a plain identifier means a lambda, so an ordinary
		// identifier, a call, and a namespaced name are all unaffected.
		if !p.inPattern && p.peekAhead(1).Type == lexer.TokenArrow {
			return p.parseBareLambda()
		}
		return p.parseIdentOrCall()
	case lexer.TokenLParen:
		return p.parseGroupOrLambda()
	case lexer.TokenLBracket:
		return p.parseArray()
	case lexer.TokenLBrace:
		return p.parseObject()
	case lexer.TokenIf:
		return p.parseIf()
	case lexer.TokenMatch:
		return p.parseMatch()
	case lexer.TokenTry:
		return p.parseTry()
	case lexer.TokenQuery:
		return p.parseQuery()
	case lexer.TokenFor:
		return p.parseFor()
	case lexer.TokenRaise:
		return p.parseRaise()
	case lexer.TokenFn:
		return p.parseFnLambda()
	case lexer.TokenLet:
		return p.parseLetExpr()
	default:
		p.addError(fmt.Sprintf("unexpected token: %s", p.current.Type))
		p.advance()
		return &ast.LiteralExpr{Pos: p.current.Pos, Value: nil, Type: "null"}
	}
}

func (p *Parser) parseInt() ast.ExprNode {
	tok := p.advance()
	val, err := strconv.ParseInt(tok.Val, 10, 64)
	if err != nil {
		p.addError(fmt.Sprintf("invalid integer: %s", tok.Val))
		return &ast.LiteralExpr{Pos: tok.Pos, Value: int64(0), Type: "int"}
	}
	return &ast.LiteralExpr{Pos: tok.Pos, Value: val, Type: "int"}
}

func (p *Parser) parseFloat() ast.ExprNode {
	tok := p.advance()
	val, err := strconv.ParseFloat(tok.Val, 64)
	if err != nil {
		p.addError(fmt.Sprintf("invalid float: %s", tok.Val))
		return &ast.LiteralExpr{Pos: tok.Pos, Value: 0.0, Type: "float"}
	}
	return &ast.LiteralExpr{Pos: tok.Pos, Value: val, Type: "float"}
}

func (p *Parser) parseString() ast.ExprNode {
	tok := p.advance()
	return &ast.LiteralExpr{Pos: tok.Pos, Value: tok.Val, Type: "string"}
}

func (p *Parser) parseInterpolatedString() ast.ExprNode {
	startTok := p.advance() // consume STRING_START
	parts := make([]ast.ExprNode, 0, 4)

	// Add the initial string part if non-empty
	if startTok.Val != "" {
		parts = append(parts, &ast.LiteralExpr{Pos: startTok.Pos, Value: startTok.Val, Type: "string"})
	}

	for p.current.Type != lexer.TokenStringEnd && p.current.Type != lexer.TokenEOF {
		handled := true
		switch p.current.Type {
		case lexer.TokenInterpStart:
			p.advance() // consume {
			expr := p.parseExpr()
			parts = append(parts, expr)
			p.skipLayout()
			if p.current.Type == lexer.TokenInterpEnd {
				p.advance() // consume }
			}
		case lexer.TokenStringPart:
			tok := p.advance()
			if tok.Val != "" {
				parts = append(parts, &ast.LiteralExpr{Pos: tok.Pos, Value: tok.Val, Type: "string"})
			}
		default:
			handled = false
		}
		if !handled {
			break
		}
	}

	// Final string part
	if p.current.Type == lexer.TokenStringEnd {
		endTok := p.advance()
		if endTok.Val != "" {
			parts = append(parts, &ast.LiteralExpr{Pos: endTok.Pos, Value: endTok.Val, Type: "string"})
		}
	}

	return &ast.InterpolatedStringExpr{Pos: startTok.Pos, Parts: parts}
}

func (p *Parser) parseIdentOrCall() ast.ExprNode {
	tok := p.peek()
	name := p.parseFunctionName()

	// Check if this is a function call
	if p.current.Type == lexer.TokenLParen {
		// `dataset::query(...)` is grammar-level sugar for the `query`
		// keyword when called with a single dataset-name argument — it
		// produces the same QueryExpr AST node so the pipe-chain
		// optimization applies uniformly to both spellings. The 2-arg
		// form `dataset::query(name, dsl)` falls through to the regular
		// FnCallExpr path because QueryExpr doesn't carry a DSL slot.
		p.advance() // consume (
		args := p.parseArgList()
		p.expect(lexer.TokenRParen)
		if name == "dataset::query" && len(args) == 1 {
			return &ast.QueryExpr{Pos: tok.Pos, Dataset: args[0]}
		}
		return &ast.FnCallExpr{Pos: tok.Pos, Name: name, Args: args}
	}

	return &ast.IdentExpr{Pos: tok.Pos, Name: name}
}

// parseBareLambda parses a single-parameter lambda written without parentheses:
// `x => x * 2`. It is the form the collection operations are documented with
// and the one most authors reach for; `(x) => ...` and `fn (x) => ...` remain
// valid and produce the same node.
func (p *Parser) parseBareLambda() ast.ExprNode {
	param := p.advance() // parameter name
	p.advance()          // consume =>
	p.skipLayout()
	body := p.parseExpr()
	return &ast.LambdaExpr{Pos: param.Pos, Params: []string{param.Val}, Body: body}
}

func (p *Parser) parseGroupOrLambda() ast.ExprNode {
	pos := p.current.Pos
	p.advance() // consume (

	// Empty parens: might be () => expr (no-arg lambda)
	if p.current.Type == lexer.TokenRParen {
		p.advance()
		if p.current.Type == lexer.TokenArrow {
			p.advance()
			p.skipLayout()
			body := p.parseExpr()
			return &ast.LambdaExpr{Pos: pos, Params: nil, Body: body}
		}
		// Just an empty grouping?? treat as null
		return &ast.LiteralExpr{Pos: pos, Value: nil, Type: "null"}
	}

	// Try to parse as lambda: (x, y) => expr
	// Save position to backtrack if it's just a grouped expression
	savedPos := p.pos
	savedCurrent := p.current
	savedErrors := len(p.errors)

	// Try parsing identifiers separated by commas
	var identNames []string
	isLambda := true
	for {
		if p.current.Type != lexer.TokenIdent {
			isLambda = false
			break
		}
		identNames = append(identNames, p.advance().Val)
		if p.current.Type == lexer.TokenComma {
			p.advance()
			continue
		}
		break
	}

	if isLambda && p.current.Type == lexer.TokenRParen {
		p.advance()
		if p.current.Type == lexer.TokenArrow {
			p.advance()
			p.skipLayout()
			body := p.parseExpr()
			return &ast.LambdaExpr{Pos: pos, Params: identNames, Body: body}
		}
		// Single ident in parens with no arrow — it's a grouped expression
		if len(identNames) == 1 {
			return &ast.IdentExpr{Pos: pos, Name: identNames[0]}
		}
	}

	// Not a lambda — backtrack and parse as grouped expression
	p.pos = savedPos
	p.current = savedCurrent
	p.errors = p.errors[:savedErrors]

	prevSuppress := p.suppressInOp
	p.suppressInOp = false
	expr := p.parseExpr()
	p.suppressInOp = prevSuppress
	p.expect(lexer.TokenRParen)
	return expr
}

// parseFnLambda parses an anonymous function expression: fn (a, b) => body.
// Same shape as the paren lambda (x, y) => body, just with the fn keyword —
// how pack DTL writes higher-order args, e.g. list::map(xs, fn (x) => ...).
// The body may sit on an indented next line, so layout tokens are skipped.
func (p *Parser) parseFnLambda() ast.ExprNode {
	fnTok := p.advance() // consume fn
	p.expect(lexer.TokenLParen)
	var params []string
	for {
		p.skipLayout()
		if p.current.Type != lexer.TokenIdent {
			break
		}
		params = append(params, p.advance().Val)
		p.skipLayout()
		if p.current.Type == lexer.TokenComma {
			p.advance()
			continue
		}
		break
	}
	p.expect(lexer.TokenRParen)
	if p.current.Type == lexer.TokenColon {
		p.advance()
		stmts := p.parseBlock()
		return &ast.LambdaExpr{
			Pos:    fnTok.Pos,
			Params: params,
			Body:   &ast.BlockExpr{Pos: fnTok.Pos, Stmts: stmts},
		}
	}
	p.expect(lexer.TokenArrow)
	p.skipNewlines()
	if p.current.Type == lexer.TokenIndent && (p.peekAhead(1).Type == lexer.TokenLet || p.peekAhead(1).Type == lexer.TokenReturn || p.peekAhead(1).Type == lexer.TokenUse) {
		stmts := p.parseBlock()
		return &ast.LambdaExpr{
			Pos:    fnTok.Pos,
			Params: params,
			Body:   &ast.BlockExpr{Pos: fnTok.Pos, Stmts: stmts},
		}
	}
	p.skipLayout()
	body := p.parseExpr()
	return &ast.LambdaExpr{Pos: fnTok.Pos, Params: params, Body: body}
}

// parseLetExpr parses `let name = value in body`, enabling local bindings
// inside single-expression lambdas and nested expressions.
func (p *Parser) parseLetExpr() ast.ExprNode {
	start := p.pos
	letTok := p.advance() // consume 'let'
	nameTok := p.expect(lexer.TokenIdent)
	p.expect(lexer.TokenAssign)
	p.skipLayout()
	prevSuppress := p.suppressInOp
	p.suppressInOp = true
	val := p.parsePipe()
	p.suppressInOp = prevSuppress
	p.skipLayout()
	p.expect(lexer.TokenIn)
	p.skipLayout()
	body := p.parseExpr()
	// Here `in` can end the value, and nothing marks the end of the body.
	p.markUnclear(start)
	return &ast.BlockExpr{
		Pos: letTok.Pos,
		Stmts: []ast.StmtNode{
			&ast.LetStmt{Pos: letTok.Pos, Name: nameTok.Val, Value: val},
			&ast.ExprStmt{Pos: body.ExprPos(), Expr: body},
		},
	}
}

func (p *Parser) parseArray() ast.ExprNode {
	prevSuppress := p.suppressInOp
	p.suppressInOp = false
	defer func() { p.suppressInOp = prevSuppress }()

	pos := p.current.Pos
	p.advance() // consume [
	p.skipLayout()

	elements := make([]ast.ExprNode, 0, 8)
	for p.current.Type != lexer.TokenRBracket && p.current.Type != lexer.TokenEOF {
		var elem ast.ExprNode
		if p.current.Type == lexer.TokenEllipsis {
			spPos := p.current.Pos
			p.advance()
			elem = &ast.SpreadExpr{Pos: spPos, Value: p.parseExpr()}
		} else {
			elem = p.parseExpr()
		}
		elements = append(elements, elem)
		p.skipLayout()
		if p.current.Type == lexer.TokenComma {
			p.advance()
			p.skipLayout()
		} else {
			break
		}
	}
	p.expect(lexer.TokenRBracket)
	return &ast.ArrayExpr{Pos: pos, Elements: elements}
}

func (p *Parser) parseObject() ast.ExprNode {
	prevSuppress := p.suppressInOp
	p.suppressInOp = false
	defer func() { p.suppressInOp = prevSuppress }()

	pos := p.current.Pos
	p.advance() // consume {
	p.skipLayout()

	fields := make([]ast.ObjectField, 0, 4)
	for p.current.Type != lexer.TokenRBrace && p.current.Type != lexer.TokenEOF {
		if p.current.Type == lexer.TokenEllipsis {
			p.advance()
			p.skipLayout()
			spreadVal := p.parseExpr()
			fields = append(fields, ast.ObjectField{Value: spreadVal, Spread: true})
			p.skipLayout()
			if p.current.Type == lexer.TokenComma {
				p.advance()
				p.skipLayout()
				continue
			}
			break
		}

		// Object keys are normally identifiers, but reserved keywords
		// like `and`, `or`, `not`, `query`, `match` are routinely used
		// as keys in query DSLs and HTTP-style payload shapes. Accept
		// any keyword token whose Val is the literal keyword text — the
		// parser stores the text and the AST treats it as a plain
		// string key.
		var keyTok lexer.Token
		switch {
		case isObjectKeyToken(p.current.Type):
			keyTok = p.advance()
		case p.current.Type == lexer.TokenString:
			// JSON-style quoted key, e.g. {"=": sop_id} or {"sort_order": 1}.
			keyTok = p.advance()
		default:
			keyTok = p.expect(lexer.TokenIdent)
		}
		if keyTok.Type == lexer.TokenIdent && (p.current.Type == lexer.TokenComma || p.current.Type == lexer.TokenRBrace || p.current.Type == lexer.TokenNewline || p.current.Type == lexer.TokenDedent) {
			fields = append(fields, ast.ObjectField{
				Key:   keyTok.Val,
				Value: &ast.IdentExpr{Pos: keyTok.Pos, Name: keyTok.Val},
			})
		} else {
			p.expect(lexer.TokenColon)
			p.skipLayout()
			value := p.parseExpr()
			fields = append(fields, ast.ObjectField{Key: keyTok.Val, Value: value})
		}
		p.skipLayout()
		if p.current.Type == lexer.TokenComma {
			p.advance()
			p.skipLayout()
		} else {
			break
		}
	}
	p.expect(lexer.TokenRBrace)
	return &ast.ObjectExpr{Pos: pos, Fields: fields}
}

// isObjectKeyToken reports whether a token type can serve as an object
// literal key. Identifiers always qualify; reserved keywords do too —
// callers frequently need keys named "and", "or", "not", "query" when
// building query DSL or other structured payloads.
func isObjectKeyToken(t lexer.TokenType) bool {
	switch t {
	case lexer.TokenIdent,
		lexer.TokenAnd,
		lexer.TokenOr,
		lexer.TokenNot,
		lexer.TokenIf,
		lexer.TokenThen,
		lexer.TokenElse,
		lexer.TokenMatch,
		lexer.TokenWhen,
		lexer.TokenTry,
		lexer.TokenCatch,
		lexer.TokenQuery,
		lexer.TokenFor,
		lexer.TokenIn,
		lexer.TokenRaise,
		lexer.TokenUse,
		lexer.TokenRecord,
		lexer.TokenTypeKw,
		lexer.TokenLet,
		lexer.TokenReturn,
		lexer.TokenTrue,
		lexer.TokenFalse,
		lexer.TokenNull,
		lexer.TokenFn:
		return true
	}
	return false
}

// --- If Expression ---

func (p *Parser) parseIf() ast.ExprNode {
	ifTok := p.advance() // consume 'if'
	p.skipNewlines()
	condition := p.parseExpr()

	p.skipNewlines()
	p.expect(lexer.TokenThen)
	p.skipNewlines()
	thenExpr := p.parseExpr()

	var elseExpr ast.ExprNode
	p.skipNewlines()
	if p.current.Type == lexer.TokenElse {
		p.advance()
		p.skipNewlines()
		// else if chains
		if p.current.Type == lexer.TokenIf {
			elseExpr = p.parseIf()
		} else {
			elseExpr = p.parseExpr()
		}
	}

	return &ast.IfExpr{
		Pos: ifTok.Pos, Condition: condition, Then: thenExpr, Else: elseExpr,
	}
}

// --- Match Expression ---

func (p *Parser) parseMatch() ast.ExprNode {
	matchTok := p.advance() // consume 'match'
	subject := p.parseExpr()

	p.expect(lexer.TokenColon)
	p.skipNewlines()

	arms := make([]ast.MatchArm, 0, 4)

	// Match arms: indented block or inline
	hasIndent := false
	if p.current.Type == lexer.TokenIndent {
		p.advance()
		hasIndent = true
	}

	for p.current.Type == lexer.TokenWhen {
		arm := p.parseMatchArm()
		arms = append(arms, arm)
		p.skipNewlines()
	}

	if hasIndent && p.current.Type == lexer.TokenDedent {
		p.advance()
	}

	return &ast.MatchExpr{Pos: matchTok.Pos, Subject: subject, Arms: arms}
}

func (p *Parser) parseMatchArm() ast.MatchArm {
	pos := p.current.Pos
	p.expect(lexer.TokenWhen)

	pattern := p.parsePattern()

	p.expect(lexer.TokenArrow)
	p.skipNewlines()
	body := p.parseExpr()

	return ast.MatchArm{Pos: pos, Pattern: pattern, Body: body}
}

func (p *Parser) parsePattern() ast.PatternNode {
	pos := p.current.Pos

	// Everything below reaches parsePrimary, and every pattern is followed by
	// the arm's `=>`. Without this the arrow would be read as a lambda.
	prev := p.inPattern
	p.inPattern = true
	defer func() { p.inPattern = prev }()

	// Wildcard: _
	if p.current.Type == lexer.TokenIdent && p.current.Val == "_" {
		p.advance()
		return &ast.WildcardPattern{Pos: pos}
	}

	// Comparison pattern: < 0, >= 100, < -10, == "OK"
	if p.match(lexer.TokenLt, lexer.TokenGt, lexer.TokenLe, lexer.TokenGe, lexer.TokenEq, lexer.TokenNe) {
		op := p.advance()
		value := p.parsePatternOperand()
		return &ast.ComparisonPattern{Pos: pos, Op: op.Val, Value: value}
	}

	// Literal or range pattern (supports negative numbers: -1, -10..-2)
	left := p.parsePatternOperand()

	// Check for range: 1..10 or -10..-2
	if p.current.Type == lexer.TokenDotDot {
		p.advance()
		right := p.parsePatternOperand()
		return &ast.RangePattern{Pos: pos, Low: left, High: right}
	}

	// Simple literal pattern
	if lit, ok := left.(*ast.LiteralExpr); ok {
		return &ast.LiteralPattern{Pos: pos, Value: lit.Value}
	}

	// Fallback: wrap expression as comparison with ==
	return &ast.ComparisonPattern{Pos: pos, Op: "==", Value: left}
}

func (p *Parser) parsePatternOperand() ast.ExprNode {
	if p.current.Type == lexer.TokenMinus {
		minus := p.advance()
		switch p.current.Type {
		case lexer.TokenInt:
			lit, _ := p.parseInt().(*ast.LiteralExpr)
			if i, ok := lit.Value.(int64); ok {
				return &ast.LiteralExpr{Pos: minus.Pos, Value: -i, Type: "int"}
			}
			return lit
		case lexer.TokenFloat:
			lit, _ := p.parseFloat().(*ast.LiteralExpr)
			if f, ok := lit.Value.(float64); ok {
				return &ast.LiteralExpr{Pos: minus.Pos, Value: -f, Type: "float"}
			}
			return lit
		default:
			return &ast.UnaryExpr{Pos: minus.Pos, Op: "-", Operand: p.parsePrimary()}
		}
	}
	return p.parsePrimary()
}

// --- Try Expression ---

func (p *Parser) parseTry() ast.ExprNode {
	tryTok := p.advance() // consume 'try'
	expr := p.parseExpr()

	var defaultExpr ast.ExprNode
	if p.current.Type == lexer.TokenCatch {
		p.advance()
		defaultExpr = p.parseExpr()
	}

	return &ast.TryExpr{Pos: tryTok.Pos, Expr: expr, Default: defaultExpr}
}

// --- For Expression ---
// for item in items: body
// for item, idx in items: body

func (p *Parser) parseFor() ast.ExprNode {
	forTok := p.advance() // consume 'for'
	p.skipNewlines()

	varTok := p.expect(lexer.TokenIdent)
	variable := varTok.Val
	index := ""

	// Optional index variable: for item, idx in ...
	if p.current.Type == lexer.TokenComma {
		p.advance()
		idxTok := p.expect(lexer.TokenIdent)
		index = idxTok.Val
	}

	p.expect(lexer.TokenIn)
	p.skipNewlines()
	iterable := p.parseExpr()

	p.expect(lexer.TokenColon)
	p.skipNewlines()

	// Body can be a block or inline expression
	var body ast.ExprNode
	if p.current.Type == lexer.TokenIndent {
		stmts := p.parseBlock()
		if len(stmts) == 1 {
			if es, ok := stmts[0].(*ast.ExprStmt); ok {
				body = es.Expr
			}
		}
		if body == nil {
			if len(stmts) > 0 {
				body = &ast.BlockExpr{Pos: forTok.Pos, Stmts: stmts}
			} else {
				body = &ast.LiteralExpr{Pos: forTok.Pos, Value: nil, Type: "null"}
			}
		}
	} else {
		body = p.parseExpr()
	}

	return &ast.ForExpr{
		Pos: forTok.Pos, Variable: variable, Index: index,
		Iterable: iterable, Body: body,
	}
}

// --- Raise Expression ---

func (p *Parser) parseRaise() ast.ExprNode {
	raiseTok := p.advance() // consume 'raise'
	p.skipNewlines()
	message := p.parseExpr()
	return &ast.RaiseExpr{Pos: raiseTok.Pos, Message: message}
}

// --- Query Expression ---

func (p *Parser) parseQuery() ast.ExprNode {
	pos := p.current.Pos
	p.advance() // consume 'query'
	p.expect(lexer.TokenLParen)
	dataset := p.parseExpr()
	p.expect(lexer.TokenRParen)

	return &ast.QueryExpr{Pos: pos, Dataset: dataset}
}

// --- Argument Lists ---

func (p *Parser) parseArgList() []ast.ExprNode {
	prevSuppress := p.suppressInOp
	p.suppressInOp = false
	defer func() { p.suppressInOp = prevSuppress }()

	args := make([]ast.ExprNode, 0, 4)
	p.skipLayout()
	if p.current.Type == lexer.TokenRParen {
		return args
	}

	for {
		p.skipLayout()
		var arg ast.ExprNode
		if p.match(lexer.TokenLt, lexer.TokenGt, lexer.TokenLe, lexer.TokenGe, lexer.TokenEq, lexer.TokenNe) {
			arg = p.parseImplicitLambda()
		} else {
			arg = p.parseExpr()
		}
		args = append(args, arg)
		p.skipLayout()
		if p.current.Type != lexer.TokenComma {
			break
		}
		p.advance() // consume comma
	}
	return args
}

// implicitLambdaParam names the parameter the shorthand introduces.
//
// It deliberately is not a writable identifier. A name an author could type —
// `it`, say — would be captured by the body: `filter(> it)` alongside an outer
// `let it = 5` would compile to `it > it` and silently compare the element with
// itself.
const implicitLambdaParam = "<implicit>"

// parseImplicitLambda desugars a comparison written without a left operand into
// a predicate over one argument, so `filter(> 0)` means `filter(x => x > 0)`.
// The shorthand is recognised only in an argument list, where a leading
// comparison operator cannot be anything else.
func (p *Parser) parseImplicitLambda() ast.ExprNode {
	start := p.pos
	op := p.advance()
	p.skipLayout()
	right := p.parseExpr()
	p.markUnclear(start) // filter(> 0 and ok) compares with `0 and ok`

	body := &ast.BinaryExpr{
		Pos:   op.Pos,
		Op:    op.Val,
		Left:  &ast.IdentExpr{Pos: op.Pos, Name: implicitLambdaParam},
		Right: right,
	}
	return &ast.LambdaExpr{Pos: op.Pos, Params: []string{implicitLambdaParam}, Body: body}
}
