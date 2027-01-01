//! Recursive-descent parser and safe leftover-operator diagnostics for DTL.

use std::collections::VecDeque;

use crate::lexer::{Kw, Lexer, Tok, Token};
use crate::{
    Ast, BinOp, CallArg, CmpOp, ExprId, ExprKind, File, FuncName, Function, Hint, Ident,
    ImplicitOp, LambdaBody, ListItem, MatchArm, ObjectEntry, Param, ParseError, ParseErrorKind,
    ParseLimits, Pattern, PatternValue, PipeStage, Pos, RecordField, Span, Standalone, Stmt,
    StmtId, TextPart, TypeDef, TypeExpr, TypeId, UnaryOp,
};

type PResult<T> = Result<T, Box<ParseError>>;

const ORIGIN: Pos = Pos {
    line: 1,
    column: 1,
    offset: 0,
};

fn check_length(source: &str, limits: &ParseLimits) -> Result<(), ParseError> {
    if source.len() > limits.max_bytes {
        return Err(ParseError {
            kind: ParseErrorKind::SourceTooLong,
            pos: ORIGIN,
            message: format!(
                "source length {} exceeds limit {}",
                source.len(),
                limits.max_bytes
            ),
            correction: None,
            hint: None,
        });
    }
    Ok(())
}

pub(crate) fn parse_standalone_entry(
    source: &str,
    limits: &ParseLimits,
    bool_names: &[&str],
) -> Result<Standalone, ParseError> {
    check_length(source, limits)?;
    parse_standalone_inner(source, limits, bool_names, true).map_err(|e| *e)
}

pub(crate) fn parse_file_entry(source: &str, limits: &ParseLimits) -> Result<File, ParseError> {
    check_length(source, limits)?;
    parse_file_inner(source, limits, true).map_err(|e| *e)
}

fn parse_standalone_inner(
    source: &str,
    limits: &ParseLimits,
    bool_names: &[&str],
    allow_correction: bool,
) -> PResult<Standalone> {
    let mut p = Parser::new(source, limits, bool_names, allow_correction);
    p.skip_nl()?;
    let root = p.parse_pipeline()?;
    p.skip_nli()?;
    if *p.peek_kind(0)? != Tok::Eof {
        return Err(p.leftover_error(Some(root), None, None)?);
    }
    Ok(Standalone { ast: p.ast, root })
}

fn parse_file_inner(source: &str, limits: &ParseLimits, allow_correction: bool) -> PResult<File> {
    let mut p = Parser::new(source, limits, &[], allow_correction);
    p.skip_nl()?;
    let mut typedefs = Vec::new();
    let mut functions = Vec::new();
    let mut last_was_fn = false;
    let mut last_expr_body: Option<(ExprId, usize)> = None;
    loop {
        match p.peek_kind(0)? {
            Tok::Kw(Kw::Type) => {
                typedefs.push(p.parse_typedef()?);
                p.skip_nl()?;
                last_was_fn = false;
                last_expr_body = None;
            }
            Tok::Kw(Kw::Fn) => {
                let fn_idx = functions.len();
                let func = p.parse_function(fn_idx)?;
                last_expr_body = match func.body {
                    LambdaBody::Expr(expr_id) => Some((expr_id, fn_idx)),
                    LambdaBody::Block(_) => None,
                };
                functions.push(func);
                p.skip_nli()?;
                last_was_fn = true;
            }
            Tok::Eof => {
                if !last_was_fn {
                    return Err(p.err_expected("expected function")?);
                }
                return Ok(File {
                    ast: p.ast,
                    typedefs,
                    functions,
                });
            }
            _ => {
                if let Some((expr_id, fn_idx)) = last_expr_body {
                    return Err(p.leftover_error(Some(expr_id), Some(fn_idx), None)?);
                }
                return Err(p.err_expected("expected 'type' or 'fn'")?);
            }
        }
    }
}

fn err_pos(tok: &Token) -> Pos {
    match tok.kind {
        Tok::StringStart => tok.span.end,
        _ => tok.span.start,
    }
}

fn lowercase_op(word: &str) -> Option<&'static str> {
    if word.eq_ignore_ascii_case("and") {
        Some("and")
    } else if word.eq_ignore_ascii_case("or") {
        Some("or")
    } else if word.eq_ignore_ascii_case("not") {
        Some("not")
    } else if word.eq_ignore_ascii_case("in") {
        Some("in")
    } else {
        None
    }
}

fn is_in_word(kind: &Tok) -> bool {
    matches!(kind, Tok::Kw(Kw::In)) || matches!(kind, Tok::Name(s) if s.eq_ignore_ascii_case("in"))
}

fn is_not_in_pair(first: &Tok, second: &Tok) -> bool {
    let starts_not = matches!(first, Tok::Kw(Kw::Not) | Tok::Bang)
        || matches!(first, Tok::Name(s) if s.eq_ignore_ascii_case("not"));
    starts_not && is_in_word(second)
}

fn token_hint(first: &Tok, second: &Tok) -> Option<Hint> {
    if is_not_in_pair(first, second) {
        return Some(Hint::NoNotIn);
    }
    if let Tok::Name(s) = first
        && lowercase_op(s).is_some()
    {
        return Some(Hint::LowercaseOperators);
    }
    None
}

fn ident_not_span(ast: &Ast, id: ExprId) -> Option<Span> {
    match ast.expr(id) {
        Some((ExprKind::Var(name), _))
            if name.package.is_none()
                && name.path.len() == 1
                && name.path[0].eq_ignore_ascii_case("not") =>
        {
            Some(name.span)
        }
        _ => None,
    }
}

fn is_plain_condition(ast: &Ast, root: ExprId, bools: &[&str]) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        match ast.expr(id) {
            Some((ExprKind::Bool(_) | ExprKind::Compare { .. }, _)) => {}
            Some((ExprKind::Var(name), _))
                if name.package.is_none()
                    && name.path.len() == 1
                    && bools.contains(&name.path[0].as_str()) => {}
            Some((
                ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr,
                },
                _,
            )) => stack.push(*expr),
            Some((
                ExprKind::Binary {
                    op: BinOp::And | BinOp::Or,
                    lhs,
                    rhs,
                },
                _,
            )) => {
                stack.push(*lhs);
                stack.push(*rhs);
            }
            _ => return false,
        }
    }
    true
}

fn is_target_condition(ast: &Ast, root: ExprId, bools: &[&str]) -> bool {
    match ast.expr(root) {
        Some((
            ExprKind::Binary {
                op: BinOp::And | BinOp::Or,
                lhs,
                rhs,
            },
            _,
        )) => is_plain_condition(ast, *lhs, bools) && is_plain_condition(ast, *rhs, bools),
        Some((ExprKind::Compare { op: CmpOp::In, .. }, _)) => true,
        Some((
            ExprKind::Unary {
                op: UnaryOp::Not,
                expr,
            },
            _,
        )) => is_plain_condition(ast, *expr, bools),
        _ => false,
    }
}

fn implicit_op(kind: &Tok) -> Option<ImplicitOp> {
    Some(match kind {
        Tok::EqEq => ImplicitOp::Eq,
        Tok::Ne => ImplicitOp::Ne,
        Tok::Lt => ImplicitOp::Lt,
        Tok::Le => ImplicitOp::Le,
        Tok::Gt => ImplicitOp::Gt,
        Tok::Ge => ImplicitOp::Ge,
        _ => return None,
    })
}

fn cmp_op(kind: &Tok) -> Option<CmpOp> {
    Some(match kind {
        Tok::EqEq => CmpOp::Eq,
        Tok::Ne => CmpOp::Ne,
        Tok::Lt => CmpOp::Lt,
        Tok::Le => CmpOp::Le,
        Tok::Gt => CmpOp::Gt,
        Tok::Ge => CmpOp::Ge,
        Tok::Kw(Kw::In) => CmpOp::In,
        _ => return None,
    })
}

fn sum_op(kind: &Tok) -> Option<BinOp> {
    Some(match kind {
        Tok::Plus => BinOp::Add,
        Tok::Minus => BinOp::Sub,
        Tok::Concat => BinOp::Concat,
        _ => return None,
    })
}

fn product_op(kind: &Tok) -> Option<BinOp> {
    Some(match kind {
        Tok::Star => BinOp::Mul,
        Tok::Slash => BinOp::Div,
        Tok::Percent => BinOp::Rem,
        _ => return None,
    })
}

struct Parser<'a> {
    source: &'a str,
    lexer: Lexer<'a>,
    buf: VecDeque<Token>,
    ast: Ast,
    limits: &'a ParseLimits,
    depth: usize,
    text_depth: usize,
    just_dedented: bool,
    allow_correction: bool,
    forbid_in: bool,
    bool_names: &'a [&'a str],
}

impl<'a> Parser<'a> {
    fn new(
        source: &'a str,
        limits: &'a ParseLimits,
        bool_names: &'a [&'a str],
        allow_correction: bool,
    ) -> Self {
        Self {
            source,
            lexer: Lexer::new(source),
            buf: VecDeque::new(),
            ast: Ast::new(),
            limits,
            depth: 0,
            text_depth: 0,
            just_dedented: false,
            allow_correction,
            forbid_in: false,
            bool_names,
        }
    }

    fn fill(&mut self, idx: usize) -> PResult<()> {
        while self.buf.len() <= idx {
            let tok = self.lexer.next_token().map_err(Box::new)?;
            self.buf.push_back(tok);
        }
        Ok(())
    }

    fn peek(&mut self, idx: usize) -> PResult<&Token> {
        self.fill(idx)?;
        Ok(&self.buf[idx])
    }

    fn peek_kind(&mut self, idx: usize) -> PResult<&Tok> {
        Ok(&self.peek(idx)?.kind)
    }

    fn bump(&mut self) -> PResult<Token> {
        self.fill(0)?;
        let tok = self.buf.pop_front().unwrap_or(Token {
            kind: Tok::Eof,
            span: Span {
                start: ORIGIN,
                end: ORIGIN,
            },
        });
        self.just_dedented = tok.kind == Tok::Dedent;
        Ok(tok)
    }

    fn expect(&mut self, expected: &Tok, msg: &str) -> PResult<Token> {
        if self.peek_kind(0)? == expected {
            self.bump()
        } else {
            Err(self.err_expected(msg)?)
        }
    }

    fn err_expected(&mut self, msg: &str) -> PResult<Box<ParseError>> {
        self.fill(1)?;
        let pos = err_pos(&self.buf[0]);
        let hint = token_hint(&self.buf[0].kind, &self.buf[1].kind);
        Ok(Box::new(ParseError {
            kind: ParseErrorKind::Syntax,
            pos,
            message: msg.to_owned(),
            correction: None,
            hint,
        }))
    }

    fn err_here(&mut self, kind: ParseErrorKind, msg: &str) -> PResult<Box<ParseError>> {
        let pos = err_pos(self.peek(0)?);
        Ok(Box::new(ParseError {
            kind,
            pos,
            message: msg.to_owned(),
            correction: None,
            hint: None,
        }))
    }

    fn enter_depth(&mut self) -> PResult<()> {
        if self.depth + 1 >= self.limits.max_depth {
            return Err(self.err_here(ParseErrorKind::TooDeep, "nesting too deep")?);
        }
        self.depth += 1;
        Ok(())
    }

    fn skip_nl(&mut self) -> PResult<()> {
        while *self.peek_kind(0)? == Tok::Nl {
            self.bump()?;
        }
        Ok(())
    }

    fn skip_nli(&mut self) -> PResult<()> {
        while matches!(self.peek_kind(0)?, Tok::Nl | Tok::Indent | Tok::Dedent) {
            self.bump()?;
        }
        Ok(())
    }

    fn match_nl(&mut self) -> PResult<bool> {
        if *self.peek_kind(0)? == Tok::Nl {
            self.skip_nl()?;
            return Ok(true);
        }
        if self.just_dedented {
            self.just_dedented = false;
            return Ok(true);
        }
        Ok(false)
    }

    fn expect_end(&mut self) -> PResult<()> {
        match self.peek_kind(0)? {
            Tok::Dedent => {
                self.bump()?;
                Ok(())
            }
            Tok::RParen | Tok::Eof => Ok(()),
            _ => Err(self.err_expected("expected end of block")?),
        }
    }

    fn leftover_error(
        &mut self,
        prev_expr: Option<ExprId>,
        fn_idx: Option<usize>,
        stmt_idx: Option<usize>,
    ) -> PResult<Box<ParseError>> {
        self.fill(1)?;
        let tok0 = self.buf[0].clone();
        let tok1 = self.buf[1].clone();
        let pos = err_pos(&tok0);
        let lexeme = &self.source[tok0.span.start.offset..tok0.span.end.offset];
        let message = format!("unexpected {lexeme:?} after expression");
        if is_not_in_pair(&tok0.kind, &tok1.kind) {
            return Ok(Box::new(ParseError {
                kind: ParseErrorKind::Syntax,
                pos,
                message,
                correction: None,
                hint: Some(Hint::NoNotIn),
            }));
        }
        let mut hint = None;
        let mut candidate: Option<(Span, &'static str)> = None;
        if let Tok::Name(s) = &tok0.kind
            && let Some(lower) = lowercase_op(s)
        {
            hint = Some(Hint::LowercaseOperators);
            candidate = Some((tok0.span, lower));
        } else if let Some(expr_id) = prev_expr
            && let Some(span) = ident_not_span(&self.ast, expr_id)
        {
            if is_in_word(&tok0.kind) {
                return Ok(Box::new(ParseError {
                    kind: ParseErrorKind::Syntax,
                    pos,
                    message,
                    correction: None,
                    hint: Some(Hint::NoNotIn),
                }));
            }
            hint = Some(Hint::LowercaseOperators);
            candidate = Some((span, "not"));
        }
        let correction = if self.allow_correction
            && let Some((span, lower)) = candidate
        {
            self.try_correction(span, lower, fn_idx, stmt_idx)
        } else {
            None
        };
        Ok(Box::new(ParseError {
            kind: ParseErrorKind::Syntax,
            pos,
            message,
            correction,
            hint,
        }))
    }

    fn try_correction(
        &self,
        span: Span,
        lower: &'static str,
        fn_idx: Option<usize>,
        stmt_idx: Option<usize>,
    ) -> Option<String> {
        let mut replaced = String::with_capacity(self.source.len());
        replaced.push_str(&self.source[..span.start.offset]);
        replaced.push_str(lower);
        replaced.push_str(&self.source[span.end.offset..]);
        if let Some(fi) = fn_idx {
            let file = parse_file_inner(&replaced, self.limits, false).ok()?;
            let func = file.functions.get(fi)?;
            let bools: Vec<&str> = func
                .params
                .iter()
                .filter_map(|p| match file.ast.ty(p.ty) {
                    Some((TypeExpr::Named(n), _)) if n == "bool" => Some(p.name.name.as_str()),
                    _ => None,
                })
                .collect();
            let target = match (&func.body, stmt_idx) {
                (LambdaBody::Expr(id), None) => *id,
                (LambdaBody::Block(stmts), Some(si)) => match file.ast.stmt(*stmts.get(si)?)?.0 {
                    Stmt::Expr(id)
                    | Stmt::Return { value: id, .. }
                    | Stmt::Let { value: id, .. } => *id,
                    Stmt::Use { .. } => return None,
                },
                _ => return None,
            };
            is_target_condition(&file.ast, target, &bools).then(|| lower.to_owned())
        } else {
            let standalone =
                parse_standalone_inner(&replaced, self.limits, self.bool_names, false).ok()?;
            is_target_condition(&standalone.ast, standalone.root, self.bool_names)
                .then(|| lower.to_owned())
        }
    }

    fn err_tok(&mut self, tok: &Token, msg: &str) -> PResult<Box<ParseError>> {
        self.fill(0)?;
        let hint = token_hint(&tok.kind, &self.buf[0].kind);
        Ok(Box::new(ParseError {
            kind: ParseErrorKind::Syntax,
            pos: err_pos(tok),
            message: msg.to_owned(),
            correction: None,
            hint,
        }))
    }

    fn expect_name(&mut self, msg: &str) -> PResult<Ident> {
        let tok = self.bump()?;
        if let Tok::Name(name) = tok.kind {
            return Ok(Ident {
                name,
                span: tok.span,
            });
        }
        Err(self.err_tok(&tok, msg)?)
    }

    fn expect_pname(&mut self, msg: &str) -> PResult<Ident> {
        let tok = self.bump()?;
        let name = match tok.kind {
            Tok::Name(s) => s,
            Tok::Kw(Kw::Type) => "type".to_owned(),
            _ => return Err(self.err_tok(&tok, msg)?),
        };
        Ok(Ident {
            name,
            span: tok.span,
        })
    }

    fn expect_segment(&mut self) -> PResult<(String, Span)> {
        let tok = self.bump()?;
        let text = match tok.kind {
            Tok::Name(s) => s,
            Tok::Kw(k) => k.as_str().to_owned(),
            _ => return Err(self.err_tok(&tok, "expected name or keyword")?),
        };
        Ok((text, tok.span))
    }

    fn parse_typedef(&mut self) -> PResult<TypeDef> {
        let start = self.bump()?.span.start;
        let name = self.expect_name("expected type name")?;
        self.expect(&Tok::Eq, "expected '='")?;
        self.skip_nl()?;
        let ty = self.parse_type()?;
        let end = self.ast.ty_span(ty).end;
        Ok(TypeDef {
            name,
            ty,
            span: Span { start, end },
        })
    }

    fn parse_type(&mut self) -> PResult<TypeId> {
        let (kind, mut span) = match self.peek_kind(0)? {
            Tok::Name(_) => {
                let id = self.expect_name("expected type name")?;
                (TypeExpr::Named(id.name), id.span)
            }
            Tok::Kw(Kw::Record) => self.parse_record()?,
            _ => return Err(self.err_expected("expected type")?),
        };
        let mut id = self.ast.push_type(kind, span);
        if *self.peek_kind(0)? == Tok::LBracket {
            self.bump()?;
            let end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
            span = Span {
                start: span.start,
                end,
            };
            id = self.ast.push_type(TypeExpr::List(id), span);
        }
        Ok(id)
    }

    fn parse_record_field_head(&mut self) -> PResult<(Ident, bool)> {
        let f_name = self.expect_pname("expected field name")?;
        let optional = if *self.peek_kind(0)? == Tok::Question {
            self.bump()?;
            true
        } else {
            false
        };
        self.expect(&Tok::Colon, "expected ':'")?;
        self.skip_nl()?;
        self.enter_depth()?;
        Ok((f_name, optional))
    }

    fn push_record_field(
        &mut self,
        fields: &mut Vec<RecordField>,
        f_name: Ident,
        optional: bool,
        ty: TypeId,
    ) {
        let f_start = f_name.span.start;
        let f_end = self.ast.ty_span(ty).end;
        fields.push(RecordField {
            name: f_name,
            optional,
            ty,
            span: Span {
                start: f_start,
                end: f_end,
            },
        });
    }

    fn parse_record(&mut self) -> PResult<(TypeExpr, Span)> {
        struct Frame {
            start: Pos,
            fields: Vec<RecordField>,
            f_name: Ident,
            optional: bool,
        }
        let mut stack: Vec<Frame> = Vec::new();
        let mut start = self.bump()?.span.start;
        self.expect(&Tok::LBrace, "expected '{'")?;
        self.skip_nl()?;
        let mut fields = Vec::new();
        loop {
            if *self.peek_kind(0)? != Tok::RBrace {
                let (f_name, optional) = self.parse_record_field_head()?;
                if *self.peek_kind(0)? == Tok::Kw(Kw::Record) {
                    stack.push(Frame {
                        start,
                        fields,
                        f_name,
                        optional,
                    });
                    start = self.bump()?.span.start;
                    self.expect(&Tok::LBrace, "expected '{'")?;
                    self.skip_nl()?;
                    fields = Vec::new();
                    continue;
                }
                let ty = self.parse_type()?;
                self.depth -= 1;
                self.push_record_field(&mut fields, f_name, optional, ty);
                self.skip_nl()?;
                if *self.peek_kind(0)? == Tok::Comma {
                    self.bump()?;
                    self.skip_nl()?;
                    if *self.peek_kind(0)? != Tok::RBrace {
                        continue;
                    }
                }
            }
            let mut span = Span {
                start,
                end: self.expect(&Tok::RBrace, "expected '}'")?.span.end,
            };
            let mut cur_kind = TypeExpr::Record(fields);
            loop {
                let Some(frame) = stack.pop() else {
                    return Ok((cur_kind, span));
                };
                let mut ty = self.ast.push_type(cur_kind, span);
                if *self.peek_kind(0)? == Tok::LBracket {
                    self.bump()?;
                    let end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
                    span = Span {
                        start: span.start,
                        end,
                    };
                    ty = self.ast.push_type(TypeExpr::List(ty), span);
                }
                self.depth -= 1;
                fields = frame.fields;
                self.push_record_field(&mut fields, frame.f_name, frame.optional, ty);
                start = frame.start;
                self.skip_nl()?;
                if *self.peek_kind(0)? == Tok::Comma {
                    self.bump()?;
                    self.skip_nl()?;
                    if *self.peek_kind(0)? != Tok::RBrace {
                        break;
                    }
                }
                span = Span {
                    start,
                    end: self.expect(&Tok::RBrace, "expected '}'")?.span.end,
                };
                cur_kind = TypeExpr::Record(fields);
            }
        }
    }

    fn parse_param(&mut self) -> PResult<Param> {
        let mut start = self.peek(0)?.span.start;
        let rest = if *self.peek_kind(0)? == Tok::Ellipsis {
            start = self.bump()?.span.start;
            true
        } else {
            false
        };
        let name = self.expect_pname("expected parameter name")?;
        self.expect(&Tok::Colon, "expected ':'")?;
        let ty = self.parse_type()?;
        let (default, end) = if *self.peek_kind(0)? == Tok::Eq {
            self.bump()?;
            let expr = self.parse_pipeline()?;
            (Some(expr), self.ast.expr_span(expr).end)
        } else {
            (None, self.ast.ty_span(ty).end)
        };
        Ok(Param {
            rest,
            name,
            ty,
            default,
            span: Span { start, end },
        })
    }

    fn parse_function(&mut self, fn_idx: usize) -> PResult<Function> {
        let start = self.bump()?.span.start;
        let name = self.expect_name("expected function name")?;
        self.expect(&Tok::LParen, "expected '('")?;
        self.skip_nli()?;
        let mut params = Vec::new();
        if *self.peek_kind(0)? != Tok::RParen {
            loop {
                params.push(self.parse_param()?);
                self.skip_nli()?;
                if *self.peek_kind(0)? != Tok::Comma {
                    break;
                }
                self.bump()?;
                self.skip_nli()?;
                if *self.peek_kind(0)? == Tok::RParen {
                    break;
                }
            }
        }
        self.expect(&Tok::RParen, "expected ')'")?;
        self.expect(&Tok::Arrow, "expected '->'")?;
        let ret = self.parse_type()?;
        self.skip_nl()?;
        let (body, end) = self.parse_body(Some(fn_idx))?;
        Ok(Function {
            name,
            params,
            ret,
            body,
            span: Span { start, end },
        })
    }

    fn parse_body(&mut self, fn_idx: Option<usize>) -> PResult<(LambdaBody, Pos)> {
        match self.peek_kind(0)? {
            Tok::FatArrow => {
                self.bump()?;
                if *self.peek_kind(0)? == Tok::Nl && *self.peek_kind(1)? == Tok::Indent {
                    let (stmts, end) = self.parse_block(fn_idx)?;
                    Ok((LambdaBody::Block(stmts), end))
                } else {
                    self.skip_nl()?;
                    let expr = self.parse_pipeline()?;
                    Ok((LambdaBody::Expr(expr), self.ast.expr_span(expr).end))
                }
            }
            Tok::Colon => {
                let colon_end = self.bump()?.span.end;
                if *self.peek_kind(0)? == Tok::Nl && *self.peek_kind(1)? == Tok::Indent {
                    let (stmts, end) = self.parse_block(fn_idx)?;
                    Ok((LambdaBody::Block(stmts), end))
                } else if *self.peek_kind(0)? == Tok::Nl {
                    self.skip_nl()?;
                    let (stmts, end) = self.parse_statements(fn_idx, colon_end)?;
                    self.expect_end()?;
                    Ok((LambdaBody::Block(stmts), end))
                } else {
                    let (stmts, end) = self.parse_statements(fn_idx, colon_end)?;
                    Ok((LambdaBody::Block(stmts), end))
                }
            }
            _ => Err(self.err_expected("expected '=>' or ':'")?),
        }
    }

    fn parse_block(&mut self, fn_idx: Option<usize>) -> PResult<(Vec<StmtId>, Pos)> {
        self.skip_nl()?;
        let fallback = self
            .expect(&Tok::Indent, "expected indented block")?
            .span
            .end;
        let (stmts, end) = self.parse_statements(fn_idx, fallback)?;
        self.expect_end()?;
        Ok((stmts, end))
    }

    fn parse_statements(
        &mut self,
        fn_idx: Option<usize>,
        fallback_end: Pos,
    ) -> PResult<(Vec<StmtId>, Pos)> {
        let mut stmts = Vec::new();
        let mut end = fallback_end;
        loop {
            if matches!(self.peek_kind(0)?, Tok::Dedent | Tok::RParen | Tok::Eof) {
                break;
            }
            let (last_expr, stmt_end) = self.parse_line(&mut stmts)?;
            end = stmt_end;
            if self.match_nl()? {
                continue;
            }
            if matches!(self.peek_kind(0)?, Tok::Dedent | Tok::RParen | Tok::Eof) {
                break;
            }
            return Err(self.leftover_error(last_expr, fn_idx, Some(stmts.len() - 1))?);
        }
        Ok((stmts, end))
    }

    fn parse_line(&mut self, out: &mut Vec<StmtId>) -> PResult<(Option<ExprId>, Pos)> {
        let mut saw_prefix = false;
        let mut last_expr = None;
        let mut end = self.peek(0)?.span.start;
        while matches!(self.peek_kind(0)?, Tok::Kw(Kw::Let | Kw::Use)) {
            saw_prefix = true;
            if *self.peek_kind(0)? == Tok::Kw(Kw::Let) {
                let start = self.bump()?.span.start;
                let name = self.expect_name("expected variable name")?;
                self.expect(&Tok::Eq, "expected '='")?;
                self.skip_nl()?;
                let value = self.parse_pipeline()?;
                end = self.ast.expr_span(value).end;
                let span = Span { start, end };
                out.push(self.ast.push_stmt(Stmt::Let { name, value, span }, span));
                last_expr = Some(value);
            } else {
                let start = self.bump()?.span.start;
                let (first, mut seg_end) = self.expect_segment()?;
                let mut segments = vec![first];
                while matches!(self.peek_kind(0)?, Tok::Dot | Tok::Minus) {
                    let sep = self.bump()?.kind;
                    let (seg, s_end) = self.expect_segment()?;
                    seg_end = s_end;
                    if sep == Tok::Dot {
                        segments.push(seg);
                    } else {
                        let last = segments.len() - 1;
                        segments[last].push('-');
                        segments[last].push_str(&seg);
                    }
                }
                end = seg_end.end;
                let span = Span { start, end };
                out.push(self.ast.push_stmt(Stmt::Use { segments, span }, span));
                last_expr = None;
            }
        }
        if *self.peek_kind(0)? == Tok::Kw(Kw::Return) {
            let start = self.bump()?.span.start;
            let value = self.parse_pipeline()?;
            end = self.ast.expr_span(value).end;
            let span = Span { start, end };
            out.push(self.ast.push_stmt(Stmt::Return { value, span }, span));
            return Ok((Some(value), end));
        }
        if !saw_prefix {
            let expr = self.parse_pipeline()?;
            let span = self.ast.expr_span(expr);
            out.push(self.ast.push_stmt(Stmt::Expr(expr), span));
            return Ok((Some(expr), span.end));
        }
        Ok((last_expr, end))
    }

    fn parse_pipeline_fresh(&mut self) -> PResult<ExprId> {
        let prev = self.forbid_in;
        self.forbid_in = false;
        let res = self.parse_pipeline();
        self.forbid_in = prev;
        res
    }

    fn parse_pipeline_deep(&mut self) -> PResult<ExprId> {
        self.enter_depth()?;
        let res = self.parse_pipeline_fresh();
        self.depth -= 1;
        res
    }

    fn parse_pipeline(&mut self) -> PResult<ExprId> {
        let lhs = self.parse_prec(2)?;
        self.parse_pipeline_after(lhs)
    }

    fn parse_pipeline_after(&mut self, mut lhs: ExprId) -> PResult<ExprId> {
        while *self.peek_kind(0)? == Tok::Pipe {
            self.bump()?;
            self.skip_nl()?;
            let (stage, end) = if matches!(self.peek_kind(0)?, Tok::Name(_)) {
                let func = self.parse_funcname()?;
                let (args, stage_end) = if *self.peek_kind(0)? == Tok::LParen {
                    self.parse_call_args()?
                } else {
                    (Vec::new(), func.span.end)
                };
                let span = Span {
                    start: func.span.start,
                    end: stage_end,
                };
                (PipeStage::Call { func, args, span }, stage_end)
            } else {
                let expr = self.parse_prec(2)?;
                let expr_end = self.ast.expr_span(expr).end;
                (PipeStage::Expr(expr), expr_end)
            };
            let start = self.ast.expr_span(lhs).start;
            lhs = self
                .ast
                .push_expr(ExprKind::Pipe { input: lhs, stage }, Span { start, end });
        }
        Ok(lhs)
    }

    fn finish_expr(&mut self, expr: ExprId) -> PResult<ExprId> {
        let expr = self.parse_postfix_after(expr)?;
        let expr = self.parse_prec_after(expr, 2)?;
        self.parse_pipeline_after(expr)
    }

    fn parse_prec(&mut self, min_prec: u8) -> PResult<ExprId> {
        let mut nots = Vec::new();
        if min_prec <= 5 {
            while matches!(self.peek_kind(0)?, Tok::Kw(Kw::Not) | Tok::Bang) {
                self.enter_depth()?;
                nots.push(self.bump()?.span.start);
            }
        }
        let lhs = if nots.is_empty() {
            self.parse_unary()?
        } else {
            let expr = self.parse_prec(6);
            self.depth -= nots.len();
            let mut expr = expr?;
            for start in nots.into_iter().rev() {
                let end = self.ast.expr_span(expr).end;
                expr = self.ast.push_expr(
                    ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr,
                    },
                    Span { start, end },
                );
            }
            expr
        };
        self.parse_prec_after(lhs, min_prec)
    }

    fn parse_prec_after(&mut self, mut lhs: ExprId, min_prec: u8) -> PResult<ExprId> {
        enum Op {
            Bin(BinOp),
            Cmp(CmpOp),
        }
        let mut after_cmp = false;
        loop {
            let kind = self.peek_kind(0)?;
            let (prec, op) = if *kind == Tok::Coalesce {
                (2, Op::Bin(BinOp::Coalesce))
            } else if matches!(kind, Tok::Kw(Kw::Or) | Tok::OrOr) {
                (3, Op::Bin(BinOp::Or))
            } else if matches!(kind, Tok::Kw(Kw::And) | Tok::AndAnd) {
                (4, Op::Bin(BinOp::And))
            } else if let Some(c) = cmp_op(kind) {
                if after_cmp || (self.forbid_in && c == CmpOp::In) {
                    break;
                }
                (6, Op::Cmp(c))
            } else if let Some(b) = sum_op(kind) {
                (7, Op::Bin(b))
            } else if let Some(b) = product_op(kind) {
                (8, Op::Bin(b))
            } else {
                break;
            };
            if prec < min_prec {
                break;
            }
            self.bump()?;
            self.skip_nl()?;
            let rhs = self.parse_prec(prec + 1)?;
            let span = Span {
                start: self.ast.expr_span(lhs).start,
                end: self.ast.expr_span(rhs).end,
            };
            lhs = match op {
                Op::Bin(op) => self.ast.push_expr(ExprKind::Binary { op, lhs, rhs }, span),
                Op::Cmp(op) => {
                    after_cmp = true;
                    self.ast.push_expr(ExprKind::Compare { op, lhs, rhs }, span)
                }
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> PResult<ExprId> {
        let mut ops = Vec::new();
        loop {
            let op = match self.peek_kind(0)? {
                Tok::Minus => UnaryOp::Neg,
                Tok::Bang => UnaryOp::Bang,
                _ => break,
            };
            self.enter_depth()?;
            ops.push((op, self.bump()?.span.start));
        }
        let expr = self.parse_postfix();
        self.depth -= ops.len();
        let mut expr = expr?;
        for (op, start) in ops.into_iter().rev() {
            let end = self.ast.expr_span(expr).end;
            expr = self
                .ast
                .push_expr(ExprKind::Unary { op, expr }, Span { start, end });
        }
        Ok(expr)
    }

    fn parse_postfix(&mut self) -> PResult<ExprId> {
        let base = self.parse_primary()?;
        self.parse_postfix_after(base)
    }

    fn parse_postfix_after(&mut self, mut base: ExprId) -> PResult<ExprId> {
        loop {
            match self.peek_kind(0)? {
                Tok::Dot | Tok::OptDot => {
                    let optional = self.bump()?.kind == Tok::OptDot;
                    if optional && *self.peek_kind(0)? == Tok::LBracket {
                        self.bump()?;
                        let index = self.parse_pipeline_deep()?;
                        let end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
                        let start = self.ast.expr_span(base).start;
                        base = self.ast.push_expr(
                            ExprKind::Index {
                                base,
                                index,
                                optional: true,
                            },
                            Span { start, end },
                        );
                    } else {
                        let field = self.expect_pname("expected field name")?;
                        let start = self.ast.expr_span(base).start;
                        base = self.ast.push_expr(
                            ExprKind::Field {
                                base,
                                name: field.name,
                                optional,
                            },
                            Span {
                                start,
                                end: field.span.end,
                            },
                        );
                    }
                }
                Tok::LBracket => {
                    self.bump()?;
                    let index = self.parse_pipeline_deep()?;
                    let end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
                    let start = self.ast.expr_span(base).start;
                    base = self.ast.push_expr(
                        ExprKind::Index {
                            base,
                            index,
                            optional: false,
                        },
                        Span { start, end },
                    );
                }
                _ => break,
            }
        }
        Ok(base)
    }

    fn parse_primary(&mut self) -> PResult<ExprId> {
        if matches!(self.peek_kind(0)?, Tok::Name(_)) && *self.peek_kind(1)? == Tok::FatArrow {
            let param = self.expect_name("expected parameter name")?;
            let start = param.span.start;
            self.bump()?;
            self.skip_nli()?;
            self.enter_depth()?;
            let body = self.parse_pipeline();
            self.depth -= 1;
            let body = body?;
            let end = self.ast.expr_span(body).end;
            return Ok(self.ast.push_expr(
                ExprKind::Lambda {
                    params: vec![param],
                    body: LambdaBody::Expr(body),
                },
                Span { start, end },
            ));
        }
        self.parse_value()
    }

    fn is_paren_lambda(&mut self) -> PResult<bool> {
        let mut idx = 1usize;
        if *self.peek_kind(idx)? == Tok::RParen {
            return Ok(*self.peek_kind(idx + 1)? == Tok::FatArrow);
        }
        loop {
            if !matches!(self.peek_kind(idx)?, Tok::Name(_)) {
                return Ok(false);
            }
            idx += 1;
            match self.peek_kind(idx)? {
                Tok::Comma => idx += 1,
                Tok::RParen => return Ok(*self.peek_kind(idx + 1)? == Tok::FatArrow),
                _ => return Ok(false),
            }
        }
    }

    fn parse_value(&mut self) -> PResult<ExprId> {
        match self.peek_kind(0)? {
            Tok::Int(_) | Tok::Float { .. } | Tok::Kw(Kw::True | Kw::False | Kw::Null) => {
                let tok = self.bump()?;
                let kind = match tok.kind {
                    Tok::Int(n) => ExprKind::Int(n),
                    Tok::Float { value, raw } => ExprKind::Float { value, raw },
                    Tok::Kw(Kw::True) => ExprKind::Bool(true),
                    Tok::Kw(Kw::False) => ExprKind::Bool(false),
                    _ => ExprKind::Null,
                };
                Ok(self.ast.push_expr(kind, tok.span))
            }
            Tok::StringStart => self.parse_text(),
            Tok::Name(_) => {
                let func = self.parse_funcname()?;
                if *self.peek_kind(0)? == Tok::LParen {
                    let (args, end) = self.parse_call_args()?;
                    let span = Span {
                        start: func.span.start,
                        end,
                    };
                    Ok(self.ast.push_expr(ExprKind::Call { func, args }, span))
                } else {
                    let span = func.span;
                    Ok(self.ast.push_expr(ExprKind::Var(func), span))
                }
            }
            Tok::LParen => self.parse_paren(),
            Tok::LBracket => self.parse_list(),
            Tok::LBrace => self.parse_object(),
            Tok::Kw(Kw::If) => self.parse_if(),
            Tok::Kw(Kw::Match) => self.parse_match(),
            Tok::Kw(Kw::Try) => self.parse_try(),
            Tok::Kw(Kw::Raise) => self.parse_raise(),
            Tok::Kw(Kw::Let) => self.parse_let_in(),
            Tok::Kw(Kw::For) => self.parse_for(),
            Tok::Kw(Kw::Query) => self.parse_query(),
            Tok::Kw(Kw::Fn) => self.parse_fn_lambda(),
            _ => Err(self.err_expected("expected expression")?),
        }
    }

    fn parse_text(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        let mut parts = Vec::new();
        loop {
            match self.peek_kind(0)? {
                Tok::StringChars(_) => {
                    if let Tok::StringChars(s) = self.bump()?.kind {
                        parts.push(TextPart::Literal(s));
                    }
                }
                Tok::InterpStart => {
                    self.bump()?;
                    if self.text_depth >= self.limits.max_text_depth {
                        return Err(self.err_here(
                            ParseErrorKind::TooDeep,
                            "text interpolation nesting too deep",
                        )?);
                    }
                    self.text_depth += 1;
                    let expr = self.parse_pipeline_fresh();
                    self.text_depth -= 1;
                    let expr = expr?;
                    self.expect(&Tok::InterpEnd, "expected '}'")?;
                    parts.push(TextPart::Expr(expr));
                }
                Tok::StringEnd => {
                    let end = self.bump()?.span.end;
                    return Ok(self
                        .ast
                        .push_expr(ExprKind::Text(parts), Span { start, end }));
                }
                _ => return Err(self.err_expected("expected string content or '\"'")?),
            }
        }
    }

    fn parse_funcname(&mut self) -> PResult<FuncName> {
        let first = self.expect_name("expected name")?;
        let start = first.span.start;
        let mut end = first.span.end;
        let (package, mut path) = if *self.peek_kind(0)? == Tok::Colon
            && matches!(self.peek_kind(1)?, Tok::Name(_))
            && *self.peek_kind(2)? == Tok::ColonColon
        {
            self.bump()?;
            let ns = self.expect_name("expected namespace name")?;
            self.expect(&Tok::ColonColon, "expected '::'")?;
            let (word, w_span) = self.expect_word()?;
            end = w_span.end;
            (Some(first.name), vec![ns.name, word])
        } else {
            (None, vec![first.name])
        };
        while *self.peek_kind(0)? == Tok::ColonColon {
            self.bump()?;
            let (word, w_span) = self.expect_word()?;
            end = w_span.end;
            path.push(word);
        }
        Ok(FuncName {
            package,
            path,
            span: Span { start, end },
        })
    }

    fn expect_word(&mut self) -> PResult<(String, Span)> {
        let tok = self.bump()?;
        let name = match tok.kind {
            Tok::Name(s) => s,
            Tok::Kw(Kw::Query) => "query".to_owned(),
            _ => return Err(self.err_tok(&tok, "expected function name")?),
        };
        Ok((name, tok.span))
    }

    fn parse_call_args(&mut self) -> PResult<(Vec<CallArg>, Pos)> {
        self.bump()?;
        self.skip_nli()?;
        let mut args = Vec::new();
        if *self.peek_kind(0)? != Tok::RParen {
            loop {
                self.enter_depth()?;
                let arg = self.parse_call_arg();
                self.depth -= 1;
                args.push(arg?);
                self.skip_nli()?;
                if *self.peek_kind(0)? != Tok::Comma {
                    break;
                }
                self.bump()?;
                self.skip_nli()?;
            }
        }
        let end = self.expect(&Tok::RParen, "expected ')'")?.span.end;
        Ok((args, end))
    }

    fn parse_call_arg(&mut self) -> PResult<CallArg> {
        if let Some(op) = implicit_op(self.peek_kind(0)?) {
            let start = self.bump()?.span.start;
            self.skip_nli()?;
            let rhs = self.parse_pipeline_fresh()?;
            let end = self.ast.expr_span(rhs).end;
            return Ok(CallArg::Implicit {
                op,
                rhs,
                span: Span { start, end },
            });
        }
        Ok(CallArg::Expr(self.parse_pipeline_fresh()?))
    }

    fn parse_paren_lambda(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        let mut params = Vec::new();
        if *self.peek_kind(0)? != Tok::RParen {
            loop {
                params.push(self.expect_name("expected parameter name")?);
                if *self.peek_kind(0)? != Tok::Comma {
                    break;
                }
                self.bump()?;
            }
        }
        self.expect(&Tok::RParen, "expected ')'")?;
        self.expect(&Tok::FatArrow, "expected '=>'")?;
        self.skip_nli()?;
        self.enter_depth()?;
        let body = self.parse_pipeline();
        self.depth -= 1;
        let body = body?;
        let end = self.ast.expr_span(body).end;
        Ok(self.ast.push_expr(
            ExprKind::Lambda {
                params,
                body: LambdaBody::Expr(body),
            },
            Span { start, end },
        ))
    }

    fn parse_paren(&mut self) -> PResult<ExprId> {
        let mut count = 0usize;
        let prev_forbid = self.forbid_in;
        let mut inner = loop {
            if self.is_paren_lambda()? {
                let lam = self.parse_paren_lambda()?;
                break if count > 0 {
                    self.finish_expr(lam)?
                } else {
                    lam
                };
            }
            let start = self.bump()?.span.start;
            if *self.peek_kind(0)? == Tok::RParen {
                let end = self.bump()?.span.end;
                let unit = self.ast.push_expr(ExprKind::Unit, Span { start, end });
                break if count > 0 {
                    self.finish_expr(unit)?
                } else {
                    unit
                };
            }
            self.enter_depth()?;
            self.forbid_in = false;
            count += 1;
            if *self.peek_kind(0)? != Tok::LParen {
                break self.parse_pipeline()?;
            }
        };
        while count > 0 {
            count -= 1;
            self.depth -= 1;
            self.expect(&Tok::RParen, "expected ')'")?;
            if count > 0 {
                inner = self.finish_expr(inner)?;
            }
        }
        self.forbid_in = prev_forbid;
        Ok(inner)
    }

    fn parse_list(&mut self) -> PResult<ExprId> {
        struct ListFrame {
            start: Pos,
            items: Vec<ListItem>,
            spread: bool,
        }
        let mut stack: Vec<ListFrame> = Vec::new();
        let mut start = self.bump()?.span.start;
        self.skip_nli()?;
        let mut items = Vec::new();
        let prev_forbid = self.forbid_in;
        self.forbid_in = false;
        loop {
            if *self.peek_kind(0)? != Tok::RBracket {
                self.enter_depth()?;
                let spread = if *self.peek_kind(0)? == Tok::Ellipsis {
                    self.bump()?;
                    true
                } else {
                    false
                };
                if *self.peek_kind(0)? == Tok::LBracket {
                    stack.push(ListFrame {
                        start,
                        items,
                        spread,
                    });
                    start = self.bump()?.span.start;
                    self.skip_nli()?;
                    items = Vec::new();
                    continue;
                }
                let expr = self.parse_pipeline()?;
                self.depth -= 1;
                items.push(if spread {
                    ListItem::Spread(expr)
                } else {
                    ListItem::Expr(expr)
                });
                self.skip_nli()?;
                if *self.peek_kind(0)? == Tok::Comma {
                    self.bump()?;
                    self.skip_nli()?;
                    if *self.peek_kind(0)? != Tok::RBracket {
                        continue;
                    }
                }
            }
            let end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
            let mut expr = self
                .ast
                .push_expr(ExprKind::List(items), Span { start, end });
            loop {
                let Some(frame) = stack.pop() else {
                    self.forbid_in = prev_forbid;
                    return Ok(expr);
                };
                self.depth -= 1;
                expr = self.finish_expr(expr)?;
                items = frame.items;
                items.push(if frame.spread {
                    ListItem::Spread(expr)
                } else {
                    ListItem::Expr(expr)
                });
                start = frame.start;
                self.skip_nli()?;
                if *self.peek_kind(0)? == Tok::Comma {
                    self.bump()?;
                    self.skip_nli()?;
                    if *self.peek_kind(0)? != Tok::RBracket {
                        break;
                    }
                }
                let end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
                expr = self
                    .ast
                    .push_expr(ExprKind::List(items), Span { start, end });
            }
        }
    }

    fn parse_object(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        self.skip_nli()?;
        let mut entries = Vec::new();
        if *self.peek_kind(0)? != Tok::RBrace {
            loop {
                entries.push(self.parse_object_entry()?);
                self.skip_nli()?;
                if *self.peek_kind(0)? != Tok::Comma {
                    break;
                }
                self.bump()?;
                self.skip_nli()?;
                if *self.peek_kind(0)? == Tok::RBrace {
                    break;
                }
            }
        }
        let end = self.expect(&Tok::RBrace, "expected '}'")?.span.end;
        Ok(self
            .ast
            .push_expr(ExprKind::Object(entries), Span { start, end }))
    }

    fn parse_object_entry(&mut self) -> PResult<ObjectEntry> {
        match self.peek_kind(0)? {
            Tok::Ellipsis => {
                self.bump()?;
                self.skip_nli()?;
                Ok(ObjectEntry::Spread(self.parse_pipeline_deep()?))
            }
            Tok::StringStart => {
                let start = self.bump()?.span.start;
                let tok = self.bump()?;
                let (key, end) = match tok.kind {
                    Tok::StringChars(s) => (
                        s,
                        self.expect(&Tok::StringEnd, "expected closing '\"'")?
                            .span
                            .end,
                    ),
                    Tok::StringEnd => (String::new(), tok.span.end),
                    _ => return Err(self.err_tok(&tok, "expected closing '\"'")?),
                };
                self.expect(&Tok::Colon, "expected ':'")?;
                self.skip_nli()?;
                let value = self.parse_pipeline_deep()?;
                Ok(ObjectEntry::KeyValue {
                    key,
                    key_span: Span { start, end },
                    value,
                })
            }
            Tok::Kw(_) => {
                let (key, key_span) = self.expect_segment()?;
                self.expect(&Tok::Colon, "expected ':'")?;
                self.skip_nli()?;
                let value = self.parse_pipeline_deep()?;
                Ok(ObjectEntry::KeyValue {
                    key,
                    key_span,
                    value,
                })
            }
            Tok::Name(_) => {
                let ident = self.expect_name("expected object key")?;
                if *self.peek_kind(0)? == Tok::Colon {
                    self.bump()?;
                    self.skip_nli()?;
                    let value = self.parse_pipeline_deep()?;
                    Ok(ObjectEntry::KeyValue {
                        key: ident.name,
                        key_span: ident.span,
                        value,
                    })
                } else {
                    Ok(ObjectEntry::Shorthand(ident))
                }
            }
            _ => Err(self.err_expected("expected object entry")?),
        }
    }

    fn parse_if(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        self.skip_nl()?;
        let cond = self.parse_pipeline_deep()?;
        self.skip_nl()?;
        self.expect(&Tok::Kw(Kw::Then), "expected 'then'")?;
        self.skip_nl()?;
        let then_branch = self.parse_pipeline_deep()?;
        let mut end = self.ast.expr_span(then_branch).end;
        self.skip_nl()?;
        let else_branch = if *self.peek_kind(0)? == Tok::Kw(Kw::Else) {
            self.bump()?;
            self.skip_nl()?;
            let e = self.parse_pipeline_deep()?;
            end = self.ast.expr_span(e).end;
            Some(e)
        } else {
            None
        };
        Ok(self.ast.push_expr(
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            },
            Span { start, end },
        ))
    }

    fn parse_match(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        let scrutinee = self.parse_pipeline_deep()?;
        let mut end = self.expect(&Tok::Colon, "expected ':'")?.span.end;
        let mut arms = Vec::new();
        let indented = *self.peek_kind(0)? == Tok::Nl && *self.peek_kind(1)? == Tok::Indent;
        if indented {
            self.skip_nl()?;
            self.bump()?;
        } else if *self.peek_kind(0)? == Tok::Nl {
            self.skip_nl()?;
        }
        while *self.peek_kind(0)? == Tok::Kw(Kw::When) {
            let arm = self.parse_arm()?;
            end = arm.span.end;
            arms.push(arm);
            if *self.peek_kind(0)? == Tok::Nl {
                self.skip_nl()?;
            }
        }
        if indented && *self.peek_kind(0)? == Tok::Dedent {
            self.bump()?;
        }
        Ok(self
            .ast
            .push_expr(ExprKind::Match { scrutinee, arms }, Span { start, end }))
    }

    fn parse_arm(&mut self) -> PResult<MatchArm> {
        let start = self.bump()?.span.start;
        let pattern = self.parse_pattern()?;
        self.expect(&Tok::FatArrow, "expected '=>'")?;
        self.skip_nl()?;
        let body = self.parse_pipeline_deep()?;
        let end = self.ast.expr_span(body).end;
        Ok(MatchArm {
            pattern,
            body,
            span: Span { start, end },
        })
    }

    fn parse_pattern(&mut self) -> PResult<Pattern> {
        if matches!(self.peek_kind(0)?, Tok::Name(s) if s == "_") {
            let span = self.bump()?.span;
            return Ok(Pattern::Wildcard(span));
        }
        if let Some(op) = implicit_op(self.peek_kind(0)?) {
            let start = self.bump()?.span.start;
            let value = self.parse_pattern_value()?;
            let end = value.span.end;
            return Ok(Pattern::Compare {
                op,
                value,
                span: Span { start, end },
            });
        }
        let first = self.parse_pattern_value()?;
        if *self.peek_kind(0)? == Tok::DotDot {
            self.bump()?;
            let second = self.parse_pattern_value()?;
            let span = Span {
                start: first.span.start,
                end: second.span.end,
            };
            return Ok(Pattern::Range {
                start: first,
                end: second,
                span,
            });
        }
        Ok(Pattern::Value(first))
    }

    fn parse_pattern_value(&mut self) -> PResult<PatternValue> {
        let mut neg = false;
        let mut start = self.peek(0)?.span.start;
        if *self.peek_kind(0)? == Tok::Minus {
            start = self.bump()?.span.start;
            neg = true;
        }
        let expr = self.parse_value()?;
        let end = self.ast.expr_span(expr).end;
        Ok(PatternValue {
            neg,
            expr,
            span: Span { start, end },
        })
    }

    fn parse_try(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        let body = self.parse_pipeline_deep()?;
        let mut end = self.ast.expr_span(body).end;
        let catch_branch = if *self.peek_kind(0)? == Tok::Kw(Kw::Catch) {
            self.bump()?;
            let c = self.parse_pipeline_deep()?;
            end = self.ast.expr_span(c).end;
            Some(c)
        } else {
            None
        };
        Ok(self
            .ast
            .push_expr(ExprKind::Try { body, catch_branch }, Span { start, end }))
    }

    fn parse_raise(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        self.skip_nl()?;
        let expr = self.parse_pipeline_deep()?;
        let end = self.ast.expr_span(expr).end;
        Ok(self
            .ast
            .push_expr(ExprKind::Raise(expr), Span { start, end }))
    }

    fn parse_let_in(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        let name = self.expect_name("expected variable name")?;
        self.expect(&Tok::Eq, "expected '='")?;
        self.skip_nli()?;
        self.enter_depth()?;
        let prev = self.forbid_in;
        self.forbid_in = true;
        let value = self.parse_pipeline();
        self.forbid_in = prev;
        self.depth -= 1;
        let value = value?;
        self.skip_nli()?;
        self.expect(&Tok::Kw(Kw::In), "expected 'in'")?;
        self.skip_nli()?;
        let body = self.parse_pipeline_deep()?;
        let end = self.ast.expr_span(body).end;
        Ok(self
            .ast
            .push_expr(ExprKind::LetIn { name, value, body }, Span { start, end }))
    }

    fn parse_for(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        self.skip_nl()?;
        let item = self.expect_name("expected loop variable")?;
        let index = if *self.peek_kind(0)? == Tok::Comma {
            self.bump()?;
            Some(self.expect_name("expected index variable")?)
        } else {
            None
        };
        self.expect(&Tok::Kw(Kw::In), "expected 'in'")?;
        self.skip_nl()?;
        let list = self.parse_pipeline_deep()?;
        self.expect(&Tok::Colon, "expected ':'")?;
        let (body, end) = if *self.peek_kind(0)? == Tok::Nl && *self.peek_kind(1)? == Tok::Indent {
            self.enter_depth()?;
            let prev = self.forbid_in;
            self.forbid_in = false;
            let res = self.parse_block(None);
            self.forbid_in = prev;
            self.depth -= 1;
            let (stmts, b_end) = res?;
            (LambdaBody::Block(stmts), b_end)
        } else {
            self.skip_nl()?;
            let expr = self.parse_pipeline_deep()?;
            (LambdaBody::Expr(expr), self.ast.expr_span(expr).end)
        };
        Ok(self.ast.push_expr(
            ExprKind::For {
                item,
                index,
                list,
                body,
            },
            Span { start, end },
        ))
    }

    fn parse_query(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        self.expect(&Tok::LParen, "expected '('")?;
        let expr = self.parse_pipeline_deep()?;
        let end = self.expect(&Tok::RParen, "expected ')'")?.span.end;
        Ok(self
            .ast
            .push_expr(ExprKind::Query(expr), Span { start, end }))
    }

    fn parse_fn_lambda(&mut self) -> PResult<ExprId> {
        let start = self.bump()?.span.start;
        self.expect(&Tok::LParen, "expected '('")?;
        self.skip_nl()?;
        let mut params = Vec::new();
        if *self.peek_kind(0)? != Tok::RParen {
            loop {
                params.push(self.expect_name("expected parameter name")?);
                self.skip_nl()?;
                if *self.peek_kind(0)? != Tok::Comma {
                    break;
                }
                self.bump()?;
                self.skip_nl()?;
                if *self.peek_kind(0)? == Tok::RParen {
                    break;
                }
            }
        }
        self.expect(&Tok::RParen, "expected ')'")?;
        self.enter_depth()?;
        let prev = self.forbid_in;
        self.forbid_in = false;
        let res = self.parse_body(None);
        self.forbid_in = prev;
        self.depth -= 1;
        let (body, end) = res?;
        Ok(self
            .ast
            .push_expr(ExprKind::Lambda { params, body }, Span { start, end }))
    }
}
