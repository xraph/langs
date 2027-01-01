//! Iterative expression/block parser and safe leftover diagnostics for DTL.

use crate::lexer::{Kw, Tok, Token, lex};
use crate::{
    Ast, BinOp, CallArg, CmpOp, ExprId, ExprKind, File, FuncName, Function, Hint, Ident,
    ImplicitOp, LambdaBody, ListItem, MatchArm, ObjectEntry, Param, ParseError, ParseErrorKind,
    ParseLimits, Pattern, PatternValue, PipeStage, Pos, RecordField, Span, Standalone, Stmt,
    StmtId, TextPart, TypeDef, TypeExpr, TypeId, UnaryOp,
};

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
    parse_standalone_inner(source, limits, bool_names, true)
}

pub(crate) fn parse_file_entry(source: &str, limits: &ParseLimits) -> Result<File, ParseError> {
    check_length(source, limits)?;
    parse_file_inner(source, limits, true)
}

fn parse_standalone_inner(
    source: &str,
    limits: &ParseLimits,
    bool_names: &[&str],
    allow_correction: bool,
) -> Result<Standalone, ParseError> {
    let mut p = Parser::new(source, limits, bool_names, allow_correction);
    p.skip_nl();
    let root = p.parse_expr(false)?;
    p.skip_nli();
    if *p.peek_kind(0) != Tok::Eof {
        return Err(p.leftover_error(Some(root), None, None));
    }
    Ok(Standalone { ast: p.ast, root })
}

fn parse_file_inner(
    source: &str,
    limits: &ParseLimits,
    allow_correction: bool,
) -> Result<File, ParseError> {
    let mut p = Parser::new(source, limits, &[], allow_correction);
    p.skip_nl();
    let mut typedefs = Vec::new();
    let mut functions = Vec::new();
    let mut last_was_fn = false;
    let mut last_expr_body: Option<(ExprId, usize)> = None;
    loop {
        match p.peek_kind(0) {
            Tok::Kw(Kw::Type) => {
                typedefs.push(p.parse_typedef()?);
                p.skip_nl();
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
                p.skip_nli();
                last_was_fn = true;
            }
            Tok::Eof => {
                if !last_was_fn {
                    return Err(p.err_cur("expected function"));
                }
                return Ok(File {
                    ast: p.ast,
                    typedefs,
                    functions,
                });
            }
            _ => {
                if let Some((expr_id, fn_idx)) = last_expr_body {
                    return Err(p.leftover_error(Some(expr_id), Some(fn_idx), None));
                }
                return Err(p.err_cur("expected 'type' or 'fn'"));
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

fn is_in_rhs(ast: &Ast, rhs: ExprId) -> bool {
    matches!(
        ast.expr(rhs),
        Some((
            ExprKind::List(_)
                | ExprKind::Object(_)
                | ExprKind::Var(_)
                | ExprKind::Field { .. }
                | ExprKind::Index { .. }
                | ExprKind::Call { .. }
                | ExprKind::Pipe { .. },
            _
        ))
    )
}

fn is_plain_condition(ast: &Ast, root: ExprId, bools: &[&str]) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        match ast.expr(id) {
            Some((ExprKind::Bool(_), _)) => {}
            Some((ExprKind::Compare { op, rhs, .. }, _)) => {
                if *op == CmpOp::In && !is_in_rhs(ast, *rhs) {
                    return false;
                }
            }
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
        Some((
            ExprKind::Compare {
                op: CmpOp::In, rhs, ..
            },
            _,
        )) => is_in_rhs(ast, *rhs),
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

fn safe_bool_params<'a>(ast: &Ast, func: &'a Function) -> Vec<&'a str> {
    let mut out = Vec::new();
    for p in &func.params {
        if p.rest || p.default.is_some() {
            continue;
        }
        let dup = func
            .params
            .iter()
            .filter(|q| q.name.name == p.name.name)
            .count()
            > 1;
        if dup {
            continue;
        }
        if matches!(ast.ty(p.ty), Some((TypeExpr::Named(n), _)) if n == "bool") {
            out.push(p.name.name.as_str());
        }
    }
    out
}

fn push_call_args(stack: &mut Vec<ExprId>, args: &[CallArg]) {
    for a in args {
        match a {
            CallArg::Expr(e) | CallArg::Implicit { rhs: e, .. } => stack.push(*e),
        }
    }
}

fn push_object_entries(stack: &mut Vec<ExprId>, entries: &[ObjectEntry], target: &str) -> bool {
    for en in entries {
        match en {
            ObjectEntry::KeyValue { value, .. } | ObjectEntry::Spread(value) => {
                stack.push(*value);
            }
            ObjectEntry::Shorthand(id) if id.name == target => return true,
            ObjectEntry::Shorthand(_) => {}
        }
    }
    false
}

fn push_children(stack: &mut Vec<ExprId>, kind: &ExprKind, target: &str) -> bool {
    match kind {
        ExprKind::Text(parts) => {
            for part in parts {
                if let TextPart::Expr(e) = part {
                    stack.push(*e);
                }
            }
        }
        ExprKind::Call { args, .. } => push_call_args(stack, args),
        ExprKind::Pipe { input, stage } => {
            stack.push(*input);
            match stage {
                PipeStage::Expr(e) => stack.push(*e),
                PipeStage::Call { args, .. } => push_call_args(stack, args),
            }
        }
        ExprKind::Binary { lhs, rhs, .. }
        | ExprKind::Compare { lhs, rhs, .. }
        | ExprKind::Index {
            base: lhs,
            index: rhs,
            ..
        } => {
            stack.push(*lhs);
            stack.push(*rhs);
        }
        ExprKind::LetIn {
            name, value, body, ..
        } => {
            stack.push(*value);
            if name.name != target {
                stack.push(*body);
            }
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Field { base: expr, .. }
        | ExprKind::Raise(expr)
        | ExprKind::Query(expr) => stack.push(*expr),
        ExprKind::List(items) => {
            for it in items {
                match it {
                    ListItem::Expr(e) | ListItem::Spread(e) => stack.push(*e),
                }
            }
        }
        ExprKind::Object(entries) => return push_object_entries(stack, entries, target),
        ExprKind::Lambda {
            params,
            body: LambdaBody::Expr(e),
        } => {
            if !params.iter().any(|p| p.name == target) {
                stack.push(*e);
            }
        }
        ExprKind::For {
            item,
            index,
            list,
            body,
        } => {
            stack.push(*list);
            if let LambdaBody::Expr(e) = body
                && item.name != target
                && index.as_ref().is_none_or(|i| i.name != target)
            {
                stack.push(*e);
            }
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            stack.push(*cond);
            stack.push(*then_branch);
            if let Some(e) = else_branch {
                stack.push(*e);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            stack.push(*scrutinee);
            for arm in arms {
                stack.push(arm.body);
            }
        }
        ExprKind::Try { body, catch_branch } => {
            stack.push(*body);
            if let Some(c) = catch_branch {
                stack.push(*c);
            }
        }
        _ => {}
    }
    false
}

fn expr_refs_name(ast: &Ast, root: ExprId, target: &str) -> bool {
    let mut stack = vec![root];
    while let Some((kind, _)) = stack.pop().and_then(|id| ast.expr(id)) {
        if let ExprKind::Var(name) = kind
            && name.package.is_none()
            && name.path.len() == 1
            && name.path[0] == target
        {
            return true;
        }
        if push_children(&mut stack, kind, target) {
            return true;
        }
    }
    false
}

fn stmt_let_used<'a>(ast: &'a Ast, stmts: &[StmtId], start: usize, target: &'a str) -> bool {
    let mut tainted = vec![target];
    let count = stmts.len().saturating_sub(start);
    for (i, (stmt, _)) in stmts
        .iter()
        .skip(start)
        .filter_map(|&sid| ast.stmt(sid))
        .enumerate()
    {
        match stmt {
            Stmt::Return { value, .. } => {
                return tainted.iter().any(|n| expr_refs_name(ast, *value, n));
            }
            Stmt::Expr(e) => {
                if i + 1 == count {
                    return tainted.iter().any(|n| expr_refs_name(ast, *e, n));
                }
            }
            Stmt::Let { name, value, .. } => {
                let uses = tainted.iter().any(|n| expr_refs_name(ast, *value, n));
                tainted.retain(|&n| n != name.name);
                if uses {
                    tainted.push(name.name.as_str());
                }
                if tainted.is_empty() {
                    return false;
                }
            }
            Stmt::Use { .. } => {}
        }
    }
    false
}

fn block_target(ast: &Ast, stmts: &[StmtId], si: usize, bools: &mut Vec<&str>) -> Option<ExprId> {
    for (stmt, _) in stmts.iter().take(si).filter_map(|&sid| ast.stmt(sid)) {
        match stmt {
            Stmt::Return { .. } => return None,
            Stmt::Let { name, .. } => bools.retain(|&n| n != name.name),
            Stmt::Expr(_) | Stmt::Use { .. } => {}
        }
    }
    let mut chosen = None;
    for (stmt, _) in stmts
        .iter()
        .skip(si)
        .take(1)
        .filter_map(|&sid| ast.stmt(sid))
    {
        chosen = match stmt {
            Stmt::Return { value, .. } => Some(*value),
            Stmt::Expr(id) if si + 1 == stmts.len() => Some(*id),
            Stmt::Let { name, value, .. } if stmt_let_used(ast, stmts, si + 1, &name.name) => {
                Some(*value)
            }
            _ => None,
        };
    }
    chosen
}

fn correction_target(
    file: &File,
    fi: usize,
    stmt_idx: Option<usize>,
) -> Option<(Vec<&str>, ExprId)> {
    let mut target = None;
    for func in file.functions.iter().skip(fi).take(1) {
        let mut bools = safe_bool_params(&file.ast, func);
        let id = match &func.body {
            LambdaBody::Expr(id) => Some(*id),
            LambdaBody::Block(stmts) => {
                stmt_idx.and_then(|si| block_target(&file.ast, stmts, si, &mut bools))
            }
        };
        target = id.map(|t| (bools, t));
    }
    target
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

fn bin_op(kind: &Tok) -> Option<(u8, BinOp)> {
    Some(match kind {
        Tok::Coalesce => (2, BinOp::Coalesce),
        Tok::Kw(Kw::Or) | Tok::OrOr => (3, BinOp::Or),
        Tok::Kw(Kw::And) | Tok::AndAnd => (4, BinOp::And),
        Tok::Plus => (7, BinOp::Add),
        Tok::Minus => (7, BinOp::Sub),
        Tok::Concat => (7, BinOp::Concat),
        Tok::Star => (8, BinOp::Mul),
        Tok::Slash => (8, BinOp::Div),
        Tok::Percent => (8, BinOp::Rem),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExprState {
    Normal,
    AfterCmp,
    AfterPipe,
}

#[derive(Clone, Copy)]
struct Ctx {
    ops_base: usize,
    allow_pipe: bool,
    forbid_in: bool,
    state: ExprState,
}

impl Ctx {
    const fn fresh(ops_base: usize, forbid_in: bool) -> Self {
        Self {
            ops_base,
            allow_pipe: true,
            forbid_in,
            state: ExprState::Normal,
        }
    }
}

enum Op {
    Bin { op: BinOp, lhs: ExprId, prec: u8 },
    Cmp { op: CmpOp, lhs: ExprId },
    Not(Pos),
    Neg(Pos),
    Bang(Pos),
}

impl Op {
    const fn prec(&self) -> u8 {
        match self {
            Self::Bin { prec, .. } => *prec,
            Self::Cmp { .. } => 6,
            Self::Not(_) => 5,
            Self::Neg(_) | Self::Bang(_) => 9,
        }
    }
}

enum ObjKey {
    Kv { key: String, key_span: Span },
    Spread,
}

enum BlockKind {
    TopFn,
    FnLambda {
        start: Pos,
        params: Vec<Ident>,
    },
    For {
        start: Pos,
        item: Ident,
        index: Option<Ident>,
        list: ExprId,
    },
}

enum StmtWait {
    Expr,
    Let { start: Pos, name: Ident },
    Return { start: Pos },
}

struct MatchHead {
    start: Pos,
    scrutinee: ExprId,
    arms: Vec<MatchArm>,
    indented: bool,
    arm_start: Pos,
}

enum PatState {
    Compare {
        op: ImplicitOp,
        op_start: Pos,
        neg: bool,
        pv_start: Pos,
    },
    First {
        neg: bool,
        pv_start: Pos,
    },
    RangeEnd {
        first: PatternValue,
        neg: bool,
        pv_start: Pos,
    },
}

enum MatchFrame {
    Scrut { start: Pos },
    PatVal { head: MatchHead, state: PatState },
    Arm { head: MatchHead, pattern: Pattern },
}

#[derive(Clone, Copy)]
enum BranchFrame {
    IfCond {
        start: Pos,
    },
    IfThen {
        start: Pos,
        cond: ExprId,
    },
    IfElse {
        start: Pos,
        cond: ExprId,
        then_branch: ExprId,
    },
    TryBody {
        start: Pos,
    },
    TryCatch {
        start: Pos,
        body: ExprId,
    },
    Raise {
        start: Pos,
    },
}

enum BindFrame {
    LetVal {
        start: Pos,
        name: Ident,
    },
    LetBody {
        start: Pos,
        name: Ident,
        value: ExprId,
    },
    ForList {
        start: Pos,
        item: Ident,
        index: Option<Ident>,
    },
    ForExpr {
        start: Pos,
        item: Ident,
        index: Option<Ident>,
        list: ExprId,
    },
    Query {
        start: Pos,
    },
    Lambda {
        start: Pos,
        params: Vec<Ident>,
    },
    Block {
        block: BlockFrame,
        wait: StmtWait,
    },
}

enum FrameKind {
    Paren {
        depth_added: usize,
    },
    List {
        start: Pos,
        items: Vec<ListItem>,
        spread: bool,
    },
    Object {
        start: Pos,
        entries: Vec<ObjectEntry>,
        key: ObjKey,
    },
    CallArg {
        pipe_lhs: Option<ExprId>,
        func: FuncName,
        args: Vec<CallArg>,
        implicit: Option<(ImplicitOp, Pos)>,
    },
    PipeExpr {
        input: ExprId,
    },
    Index {
        base: ExprId,
        optional: bool,
    },
    Text {
        start: Pos,
        parts: Vec<TextPart>,
    },
    Match(MatchFrame),
    Branch(BranchFrame),
    Bind(BindFrame),
}

struct Frame {
    saved: Ctx,
    kind: FrameKind,
}

struct BlockFrame {
    saved: Ctx,
    kind: BlockKind,
    stmts: Vec<StmtId>,
    fallback_end: Pos,
    has_end: bool,
    fn_idx: Option<usize>,
    depth_added: usize,
}

enum Step {
    WantExpr,
    GotExpr(ExprId, bool),
    WantStmt(BlockFrame),
    WantObjectEntry {
        start: Pos,
        entries: Vec<ObjectEntry>,
    },
    WantText {
        start: Pos,
        parts: Vec<TextPart>,
        resumed: bool,
    },
    WantPatternVal {
        saved: Ctx,
        head: MatchHead,
        state: PatState,
    },
    WantMatchArm {
        saved: Ctx,
        head: MatchHead,
        pattern: Pattern,
    },
}

struct Machine {
    ops: Vec<Op>,
    frames: Vec<Frame>,
    ctx: Ctx,
    step: Step,
    top_block: Option<(Vec<StmtId>, Pos)>,
}

impl Machine {
    fn new(forbid_in: bool) -> Self {
        Self {
            ops: Vec::new(),
            frames: Vec::new(),
            ctx: Ctx::fresh(0, forbid_in),
            step: Step::WantExpr,
            top_block: None,
        }
    }
}

struct Parser<'a> {
    source: &'a str,
    tokens: Vec<Token>,
    sentinel: Token,
    lex_err: Option<ParseError>,
    pos: usize,
    ast: Ast,
    limits: &'a ParseLimits,
    depth: usize,
    text_depth: usize,
    just_dedented: bool,
    allow_correction: bool,
    bool_names: &'a [&'a str],
}

impl<'a> Parser<'a> {
    fn new(
        source: &'a str,
        limits: &'a ParseLimits,
        bool_names: &'a [&'a str],
        allow_correction: bool,
    ) -> Self {
        let lexed = lex(source);
        Self {
            source,
            tokens: lexed.tokens,
            sentinel: lexed.sentinel,
            lex_err: lexed.err,
            pos: 0,
            ast: Ast::new(),
            limits,
            depth: 0,
            text_depth: 0,
            just_dedented: false,
            allow_correction,
            bool_names,
        }
    }

    fn peek(&self, idx: usize) -> &Token {
        self.tokens.get(self.pos + idx).unwrap_or(&self.sentinel)
    }

    fn peek_kind(&self, idx: usize) -> &Tok {
        &self.peek(idx).kind
    }

    fn peek_past_nl(&self) -> (usize, &Tok) {
        let mut i = 0;
        while *self.peek_kind(i) == Tok::Nl {
            i += 1;
        }
        (i, self.peek_kind(i))
    }

    fn bump(&mut self) -> Token {
        let tok = if let Some(slot) = self.tokens.get_mut(self.pos) {
            self.pos += 1;
            let kind = std::mem::replace(&mut slot.kind, Tok::Eof);
            Token {
                kind,
                span: slot.span,
            }
        } else {
            self.sentinel.clone()
        };
        self.just_dedented = tok.kind == Tok::Dedent;
        tok
    }

    fn expect(&mut self, expected: &Tok, msg: &str) -> Result<Token, ParseError> {
        if self.peek_kind(0) == expected {
            Ok(self.bump())
        } else {
            Err(self.err_cur(msg))
        }
    }

    fn err_cur(&self, msg: &str) -> ParseError {
        self.err_tok(self.peek(0), self.peek_kind(1), msg)
    }

    fn err_tok(&self, tok: &Token, next: &Tok, msg: &str) -> ParseError {
        if tok.kind == Tok::Err
            && let Some(err) = &self.lex_err
        {
            return err.clone();
        }
        ParseError {
            kind: ParseErrorKind::Syntax,
            pos: err_pos(tok),
            message: msg.to_owned(),
            correction: None,
            hint: token_hint(&tok.kind, next),
        }
    }

    fn enter_depth(&mut self) -> Result<(), ParseError> {
        if self.depth + 1 >= self.limits.max_depth {
            return Err(ParseError {
                kind: ParseErrorKind::TooDeep,
                pos: err_pos(self.peek(0)),
                message: "nesting too deep".to_owned(),
                correction: None,
                hint: None,
            });
        }
        self.depth += 1;
        Ok(())
    }

    fn push_same_depth_frame(&mut self, m: &mut Machine, kind: FrameKind) {
        self.depth += 1;
        m.frames.push(Frame { saved: m.ctx, kind });
        m.ctx = Ctx::fresh(m.ops.len(), false);
        m.step = Step::WantExpr;
    }

    fn push_expr_frame(
        &mut self,
        m: &mut Machine,
        kind: FrameKind,
        forbid_in: bool,
    ) -> Result<(), ParseError> {
        self.enter_depth()?;
        m.frames.push(Frame { saved: m.ctx, kind });
        m.ctx = Ctx::fresh(m.ops.len(), forbid_in);
        m.step = Step::WantExpr;
        Ok(())
    }

    fn skip_nl(&mut self) {
        while *self.peek_kind(0) == Tok::Nl {
            self.bump();
        }
    }

    fn skip_nli(&mut self) {
        while matches!(self.peek_kind(0), Tok::Nl | Tok::Indent | Tok::Dedent) {
            self.bump();
        }
    }

    fn match_nl(&mut self) -> bool {
        if *self.peek_kind(0) == Tok::Nl {
            self.skip_nl();
            return true;
        }
        if self.just_dedented {
            self.just_dedented = false;
            return true;
        }
        false
    }

    fn expect_end(&mut self) {
        if *self.peek_kind(0) == Tok::Dedent {
            self.bump();
        }
    }

    fn take_name(&mut self) -> Option<Ident> {
        let slot = self.tokens.get_mut(self.pos)?;
        let Tok::Name(s) = &mut slot.kind else {
            return None;
        };
        let name = std::mem::take(s);
        let span = slot.span;
        self.pos += 1;
        self.just_dedented = false;
        Some(Ident { name, span })
    }

    fn take_string_chars(&mut self) -> Option<String> {
        let slot = self.tokens.get_mut(self.pos)?;
        let Tok::StringChars(s) = &mut slot.kind else {
            return None;
        };
        let text = std::mem::take(s);
        self.pos += 1;
        self.just_dedented = false;
        Some(text)
    }

    fn leftover_error(
        &self,
        prev_expr: Option<ExprId>,
        fn_idx: Option<usize>,
        stmt_idx: Option<usize>,
    ) -> ParseError {
        let tok0 = self.peek(0);
        if tok0.kind == Tok::Err
            && let Some(err) = &self.lex_err
        {
            return err.clone();
        }
        let tok1 = self.peek(1);
        let pos = err_pos(tok0);
        let lexeme = &self.source[tok0.span.start.offset..tok0.span.end.offset];
        let message = format!("unexpected {lexeme:?} after expression");
        let prev_not = prev_expr.and_then(|id| ident_not_span(&self.ast, id));
        if is_not_in_pair(&tok0.kind, &tok1.kind) || (prev_not.is_some() && is_in_word(&tok0.kind))
        {
            return ParseError {
                kind: ParseErrorKind::Syntax,
                pos,
                message,
                correction: None,
                hint: Some(Hint::NoNotIn),
            };
        }
        let mut hint = None;
        let mut candidate: Option<(Span, &'static str)> = None;
        if let Tok::Name(s) = &tok0.kind
            && let Some(lower) = lowercase_op(s)
        {
            hint = Some(Hint::LowercaseOperators);
            candidate = Some((tok0.span, lower));
        } else if let Some(span) = prev_not {
            hint = Some(Hint::LowercaseOperators);
            candidate = Some((span, "not"));
        }
        let correction = if self.allow_correction
            && let Some(prev_id) = prev_expr
            && let Some((span, lower)) = candidate
        {
            let target_span = self.ast.expr_span(prev_id);
            self.try_correction(span, lower, fn_idx, stmt_idx, target_span)
        } else {
            None
        };
        ParseError {
            kind: ParseErrorKind::Syntax,
            pos,
            message,
            correction,
            hint,
        }
    }

    fn try_correction(
        &self,
        span: Span,
        lower: &'static str,
        fn_idx: Option<usize>,
        stmt_idx: Option<usize>,
        target_span: Span,
    ) -> Option<String> {
        let mut replaced = String::with_capacity(self.source.len());
        replaced.push_str(&self.source[..span.start.offset]);
        replaced.push_str(lower);
        replaced.push_str(&self.source[span.end.offset..]);
        let Some(fi) = fn_idx else {
            let standalone =
                parse_standalone_inner(&replaced, self.limits, self.bool_names, false).ok()?;
            return is_target_condition(&standalone.ast, standalone.root, self.bool_names)
                .then(|| lower.to_owned());
        };
        let file = parse_file_inner(&replaced, self.limits, false).ok()?;
        let (bools, target_id) = correction_target(&file, fi, stmt_idx)?;
        let reparsed_span = file.ast.expr_span(target_id);
        let ok = reparsed_span.start.offset == target_span.start.offset
            && reparsed_span.end.offset >= target_span.end.offset
            && is_target_condition(&file.ast, target_id, &bools);
        ok.then(|| lower.to_owned())
    }

    fn expect_name(&mut self, msg: &str) -> Result<Ident, ParseError> {
        let tok = self.bump();
        if let Tok::Name(name) = tok.kind {
            return Ok(Ident {
                name,
                span: tok.span,
            });
        }
        Err(self.err_tok(&tok, self.peek_kind(0), msg))
    }

    fn expect_pname(&mut self, msg: &str) -> Result<Ident, ParseError> {
        let tok = self.bump();
        let name = match tok.kind {
            Tok::Name(s) => s,
            Tok::Kw(Kw::Type) => "type".to_owned(),
            _ => return Err(self.err_tok(&tok, self.peek_kind(0), msg)),
        };
        Ok(Ident {
            name,
            span: tok.span,
        })
    }

    fn expect_segment(&mut self) -> Result<(String, Span), ParseError> {
        let tok = self.bump();
        let text = match tok.kind {
            Tok::Name(s) => s,
            Tok::Kw(k) => k.as_str().to_owned(),
            _ => return Err(self.err_tok(&tok, self.peek_kind(0), "expected name or keyword")),
        };
        Ok((text, tok.span))
    }

    fn expect_word(&mut self) -> Result<(String, Span), ParseError> {
        let tok = self.bump();
        let name = match tok.kind {
            Tok::Name(s) => s,
            Tok::Kw(Kw::Query) => "query".to_owned(),
            _ => return Err(self.err_tok(&tok, self.peek_kind(0), "expected function name")),
        };
        Ok((name, tok.span))
    }

    fn eat_comma_before(&mut self, close: &Tok) -> bool {
        self.skip_nl();
        if *self.peek_kind(0) == Tok::Comma {
            self.bump();
            self.skip_nl();
            return self.peek_kind(0) != close;
        }
        false
    }

    fn eat_nli_comma_before(&mut self, close: &Tok) -> bool {
        self.skip_nli();
        if *self.peek_kind(0) == Tok::Comma {
            self.bump();
            self.skip_nli();
            return self.peek_kind(0) != close;
        }
        false
    }

    fn parse_typedef(&mut self) -> Result<TypeDef, ParseError> {
        let start = self.bump().span.start;
        let name = self.expect_name("expected type name")?;
        self.expect(&Tok::Eq, "expected '='")?;
        self.skip_nl();
        let ty = self.parse_type()?;
        let end = self.ast.ty_span(ty).end;
        Ok(TypeDef {
            name,
            ty,
            span: Span { start, end },
        })
    }

    fn parse_type(&mut self) -> Result<TypeId, ParseError> {
        let (kind, mut span) = if *self.peek_kind(0) == Tok::Kw(Kw::Record) {
            self.parse_record()?
        } else {
            let id = self.expect_name("expected type")?;
            (TypeExpr::Named(id.name), id.span)
        };
        let mut id = self.ast.push_type(kind, span);
        if *self.peek_kind(0) == Tok::LBracket {
            self.bump();
            span.end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
            id = self.ast.push_type(TypeExpr::List(id), span);
        }
        Ok(id)
    }

    fn parse_record_field_head(&mut self) -> Result<(Ident, bool), ParseError> {
        let f_name = self.expect_pname("expected field name")?;
        let optional = *self.peek_kind(0) == Tok::Question;
        if optional {
            self.bump();
        }
        self.expect(&Tok::Colon, "expected ':'")?;
        self.skip_nl();
        self.enter_depth()?;
        Ok((f_name, optional))
    }

    fn push_record_field(
        &mut self,
        fields: &mut Vec<RecordField>,
        name: Ident,
        optional: bool,
        ty: TypeId,
    ) {
        let span = Span {
            start: name.span.start,
            end: self.ast.ty_span(ty).end,
        };
        fields.push(RecordField {
            name,
            optional,
            ty,
            span,
        });
    }

    fn parse_record(&mut self) -> Result<(TypeExpr, Span), ParseError> {
        struct RecFrame {
            start: Pos,
            fields: Vec<RecordField>,
            name: Ident,
            optional: bool,
        }
        let mut stack: Vec<RecFrame> = Vec::new();
        let mut start = self.bump().span.start;
        self.expect(&Tok::LBrace, "expected '{'")?;
        self.skip_nl();
        let mut fields = Vec::new();
        loop {
            if *self.peek_kind(0) != Tok::RBrace {
                let (name, optional) = self.parse_record_field_head()?;
                if *self.peek_kind(0) == Tok::Kw(Kw::Record) {
                    stack.push(RecFrame {
                        start,
                        fields,
                        name,
                        optional,
                    });
                    start = self.bump().span.start;
                    self.expect(&Tok::LBrace, "expected '{'")?;
                    self.skip_nl();
                    fields = Vec::new();
                    continue;
                }
                let ty = self.parse_type()?;
                self.depth -= 1;
                self.push_record_field(&mut fields, name, optional, ty);
                if self.eat_comma_before(&Tok::RBrace) {
                    continue;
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
                if *self.peek_kind(0) == Tok::LBracket {
                    self.bump();
                    span.end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
                    ty = self.ast.push_type(TypeExpr::List(ty), span);
                }
                self.depth -= 1;
                fields = frame.fields;
                self.push_record_field(&mut fields, frame.name, frame.optional, ty);
                start = frame.start;
                if self.eat_comma_before(&Tok::RBrace) {
                    break;
                }
                span = Span {
                    start,
                    end: self.expect(&Tok::RBrace, "expected '}'")?.span.end,
                };
                cur_kind = TypeExpr::Record(fields);
            }
        }
    }

    fn parse_param(&mut self) -> Result<Param, ParseError> {
        let start = self.peek(0).span.start;
        let rest = *self.peek_kind(0) == Tok::Ellipsis;
        if rest {
            self.bump();
        }
        let name = self.expect_pname("expected parameter name")?;
        self.expect(&Tok::Colon, "expected ':'")?;
        let ty = self.parse_type()?;
        let (default, end) = if *self.peek_kind(0) == Tok::Eq {
            self.bump();
            let expr = self.parse_expr(false)?;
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

    fn parse_function(&mut self, fn_idx: usize) -> Result<Function, ParseError> {
        let start = self.bump().span.start;
        let name = self.expect_name("expected function name")?;
        self.expect(&Tok::LParen, "expected '('")?;
        self.skip_nli();
        let mut params = Vec::new();
        while *self.peek_kind(0) != Tok::RParen {
            params.push(self.parse_param()?);
            if !self.eat_nli_comma_before(&Tok::RParen) {
                break;
            }
        }
        self.expect(&Tok::RParen, "expected ')'")?;
        self.expect(&Tok::Arrow, "expected '->'")?;
        let ret = self.parse_type()?;
        self.skip_nl();
        let (body, end) = match self.peek_kind(0) {
            Tok::FatArrow => {
                self.bump();
                if *self.peek_kind(0) == Tok::Nl && *self.peek_kind(1) == Tok::Indent {
                    self.skip_nl();
                    let fallback = self.bump().span.end;
                    let (stmts, end) = self.parse_top_block(fallback, true, Some(fn_idx))?;
                    (LambdaBody::Block(stmts), end)
                } else {
                    self.skip_nl();
                    let expr = self.parse_expr(false)?;
                    (LambdaBody::Expr(expr), self.ast.expr_span(expr).end)
                }
            }
            Tok::Colon => {
                let colon_end = self.bump().span.end;
                let (fallback, has_end) =
                    if *self.peek_kind(0) == Tok::Nl && *self.peek_kind(1) == Tok::Indent {
                        self.skip_nl();
                        (self.bump().span.end, true)
                    } else if *self.peek_kind(0) == Tok::Nl {
                        self.skip_nl();
                        (colon_end, true)
                    } else {
                        (colon_end, false)
                    };
                let (stmts, end) = self.parse_top_block(fallback, has_end, Some(fn_idx))?;
                (LambdaBody::Block(stmts), end)
            }
            _ => return Err(self.err_cur("expected '=>' or ':'")),
        };
        Ok(Function {
            name,
            params,
            ret,
            body,
            span: Span { start, end },
        })
    }

    fn parse_top_block(
        &mut self,
        fallback_end: Pos,
        has_end: bool,
        fn_idx: Option<usize>,
    ) -> Result<(Vec<StmtId>, Pos), ParseError> {
        let mut m = Machine::new(false);
        m.step = Step::WantStmt(BlockFrame {
            saved: m.ctx,
            kind: BlockKind::TopFn,
            stmts: Vec::new(),
            fallback_end,
            has_end,
            fn_idx,
            depth_added: 0,
        });
        self.drive(&mut m)?;
        Ok(m.top_block.unwrap_or((Vec::new(), fallback_end)))
    }

    fn parse_expr(&mut self, forbid_in: bool) -> Result<ExprId, ParseError> {
        let mut m = Machine::new(forbid_in);
        self.drive(&mut m)
    }

    fn drive(&mut self, m: &mut Machine) -> Result<ExprId, ParseError> {
        loop {
            match std::mem::replace(&mut m.step, Step::WantExpr) {
                Step::WantStmt(block) => {
                    if let Some(done) = self.step_want_stmt(m, block)? {
                        return Ok(done);
                    }
                }
                Step::WantObjectEntry { start, entries } => {
                    self.enter_object_entry(m, start, entries)?;
                }
                Step::WantText {
                    start,
                    parts,
                    resumed,
                } => {
                    self.advance_text(m, start, parts, resumed)?;
                }
                Step::WantPatternVal { saved, head, state } => {
                    m.frames.push(Frame {
                        saved,
                        kind: FrameKind::Match(MatchFrame::PatVal { head, state }),
                    });
                    m.ctx = Ctx::fresh(m.ops.len(), false);
                    self.step_value_primary(m)?;
                }
                Step::WantMatchArm {
                    saved,
                    head,
                    pattern,
                } => {
                    self.expect(&Tok::FatArrow, "expected '=>'")?;
                    self.skip_nl();
                    m.frames.push(Frame {
                        saved,
                        kind: FrameKind::Match(MatchFrame::Arm { head, pattern }),
                    });
                    m.ctx = Ctx::fresh(m.ops.len(), false);
                    m.step = Step::WantExpr;
                }
                Step::WantExpr => self.step_want_expr(m)?,
                Step::GotExpr(expr, blocky) => {
                    if let Some(done) = self.step_got_expr(m, expr, blocky)? {
                        return Ok(done);
                    }
                }
            }
        }
    }

    fn parse_use_stmt(&mut self) -> Result<(StmtId, Pos), ParseError> {
        let start = self.bump().span.start;
        let (first, mut seg_span) = self.expect_segment()?;
        let mut segments = vec![first];
        while matches!(self.peek_kind(0), Tok::Dot | Tok::Minus) {
            let sep = self.bump().kind;
            let (seg, s_span) = self.expect_segment()?;
            seg_span = s_span;
            if sep == Tok::Dot {
                segments.push(seg);
            } else {
                let last = segments.len() - 1;
                segments[last].push('-');
                segments[last].push_str(&seg);
            }
        }
        let span = Span {
            start,
            end: seg_span.end,
        };
        let sid = self.ast.push_stmt(Stmt::Use { segments, span }, span);
        Ok((sid, span.end))
    }

    fn step_want_stmt(
        &mut self,
        m: &mut Machine,
        mut block: BlockFrame,
    ) -> Result<Option<ExprId>, ParseError> {
        self.skip_nl();
        if matches!(self.peek_kind(0), Tok::Dedent | Tok::RParen | Tok::Eof) {
            return Ok(self.finish_block(m, block));
        }
        let mut saw_prefix = false;
        while matches!(self.peek_kind(0), Tok::Kw(Kw::Let | Kw::Use)) {
            saw_prefix = true;
            if *self.peek_kind(0) == Tok::Kw(Kw::Let) {
                let start = self.bump().span.start;
                let name = self.expect_name("expected variable name")?;
                self.expect(&Tok::Eq, "expected '='")?;
                self.skip_nl();
                let saved = block.saved;
                m.frames.push(Frame {
                    saved,
                    kind: FrameKind::Bind(BindFrame::Block {
                        block,
                        wait: StmtWait::Let { start, name },
                    }),
                });
                m.ctx = Ctx::fresh(m.ops.len(), false);
                m.step = Step::WantExpr;
                return Ok(None);
            }
            let (sid, end) = self.parse_use_stmt()?;
            block.stmts.push(sid);
            block.fallback_end = end;
        }
        if *self.peek_kind(0) == Tok::Kw(Kw::Return) {
            let start = self.bump().span.start;
            let saved = block.saved;
            m.frames.push(Frame {
                saved,
                kind: FrameKind::Bind(BindFrame::Block {
                    block,
                    wait: StmtWait::Return { start },
                }),
            });
            m.ctx = Ctx::fresh(m.ops.len(), false);
            m.step = Step::WantExpr;
            return Ok(None);
        }
        if !saw_prefix {
            let saved = block.saved;
            m.frames.push(Frame {
                saved,
                kind: FrameKind::Bind(BindFrame::Block {
                    block,
                    wait: StmtWait::Expr,
                }),
            });
            m.ctx = Ctx::fresh(m.ops.len(), false);
            m.step = Step::WantExpr;
            return Ok(None);
        }
        if self.match_nl() || matches!(self.peek_kind(0), Tok::Dedent | Tok::RParen | Tok::Eof) {
            m.step = Step::WantStmt(block);
            return Ok(None);
        }
        Err(self.leftover_error(None, block.fn_idx, Some(block.stmts.len() - 1)))
    }

    fn finish_block(&mut self, m: &mut Machine, block: BlockFrame) -> Option<ExprId> {
        if block.has_end {
            self.expect_end();
        }
        self.depth -= block.depth_added;
        m.ctx = block.saved;
        match block.kind {
            BlockKind::TopFn => {
                m.top_block = Some((block.stmts, block.fallback_end));
                Some(ExprId(0))
            }
            BlockKind::FnLambda { start, params } => {
                let id = self.ast.push_expr(
                    ExprKind::Lambda {
                        params,
                        body: LambdaBody::Block(block.stmts),
                    },
                    Span {
                        start,
                        end: block.fallback_end,
                    },
                );
                m.step = Step::GotExpr(id, block.has_end);
                None
            }
            BlockKind::For {
                start,
                item,
                index,
                list,
            } => {
                let id = self.ast.push_expr(
                    ExprKind::For {
                        item,
                        index,
                        list,
                        body: LambdaBody::Block(block.stmts),
                    },
                    Span {
                        start,
                        end: block.fallback_end,
                    },
                );
                m.step = Step::GotExpr(id, true);
                None
            }
        }
    }

    fn step_want_expr(&mut self, m: &mut Machine) -> Result<(), ParseError> {
        let mut can_not = m.ops.len() == m.ctx.ops_base
            || matches!(m.ops.last(), Some(Op::Not(_) | Op::Bin { prec: 2..=4, .. }));
        loop {
            match self.peek_kind(0) {
                Tok::Kw(Kw::Not) if can_not => {
                    self.enter_depth()?;
                    m.ops.push(Op::Not(self.bump().span.start));
                }
                Tok::Bang => {
                    self.enter_depth()?;
                    let start = self.bump().span.start;
                    m.ops.push(if can_not {
                        Op::Not(start)
                    } else {
                        Op::Bang(start)
                    });
                }
                Tok::Minus => {
                    self.enter_depth()?;
                    m.ops.push(Op::Neg(self.bump().span.start));
                    can_not = false;
                }
                _ => break,
            }
        }
        if *self.peek_kind(1) == Tok::FatArrow
            && let Some(param) = self.take_name()
        {
            let start = param.span.start;
            self.bump();
            self.skip_nli();
            let forbid_in = m.ctx.forbid_in;
            return self.push_expr_frame(
                m,
                FrameKind::Bind(BindFrame::Lambda {
                    start,
                    params: vec![param],
                }),
                forbid_in,
            );
        }
        self.step_value_primary(m)
    }

    fn step_value_primary(&mut self, m: &mut Machine) -> Result<(), ParseError> {
        if let Some(first) = self.take_name() {
            let func = self.parse_funcname(first)?;
            if *self.peek_kind(0) == Tok::LParen {
                self.push_call(m, None, func)?;
            } else {
                let span = func.span;
                m.step = Step::GotExpr(self.ast.push_expr(ExprKind::Var(func), span), false);
            }
            return Ok(());
        }
        self.step_primary_delim(m)
    }

    fn push_call(
        &mut self,
        m: &mut Machine,
        pipe_lhs: Option<ExprId>,
        func: FuncName,
    ) -> Result<(), ParseError> {
        self.bump();
        self.skip_nli();
        if *self.peek_kind(0) == Tok::RParen {
            let end = self.bump().span.end;
            let id = self.finish_call(pipe_lhs, func, Vec::new(), end);
            m.step = Step::GotExpr(id, false);
            return Ok(());
        }
        let implicit = implicit_op(self.peek_kind(0)).map(|op| {
            let start = self.bump().span.start;
            self.skip_nli();
            (op, start)
        });
        self.push_expr_frame(
            m,
            FrameKind::CallArg {
                pipe_lhs,
                func,
                args: Vec::new(),
                implicit,
            },
            false,
        )
    }

    fn finish_call(
        &mut self,
        pipe_lhs: Option<ExprId>,
        func: FuncName,
        args: Vec<CallArg>,
        end: Pos,
    ) -> ExprId {
        if let Some(input) = pipe_lhs {
            let span = Span {
                start: func.span.start,
                end,
            };
            let start = self.ast.expr_span(input).start;
            self.ast.push_expr(
                ExprKind::Pipe {
                    input,
                    stage: PipeStage::Call { func, args, span },
                },
                Span { start, end },
            )
        } else {
            let start = func.span.start;
            self.ast
                .push_expr(ExprKind::Call { func, args }, Span { start, end })
        }
    }

    fn step_primary_delim(&mut self, m: &mut Machine) -> Result<(), ParseError> {
        match self.peek_kind(0) {
            Tok::Int(_) | Tok::Float { .. } | Tok::Kw(Kw::True | Kw::False | Kw::Null) => {
                let tok = self.bump();
                let kind = match tok.kind {
                    Tok::Int(n) => ExprKind::Int(n),
                    Tok::Float { value, raw } => ExprKind::Float { value, raw },
                    Tok::Kw(Kw::True) => ExprKind::Bool(true),
                    Tok::Kw(Kw::False) => ExprKind::Bool(false),
                    _ => ExprKind::Null,
                };
                m.step = Step::GotExpr(self.ast.push_expr(kind, tok.span), false);
                Ok(())
            }
            Tok::StringStart => {
                let start = self.bump().span.start;
                m.step = Step::WantText {
                    start,
                    parts: Vec::new(),
                    resumed: false,
                };
                Ok(())
            }
            Tok::LParen => self.enter_paren(m),
            Tok::LBracket => {
                let start = self.bump().span.start;
                self.skip_nli();
                if *self.peek_kind(0) == Tok::RBracket {
                    let end = self.bump().span.end;
                    let id = self
                        .ast
                        .push_expr(ExprKind::List(Vec::new()), Span { start, end });
                    m.step = Step::GotExpr(id, false);
                    return Ok(());
                }
                let spread = *self.peek_kind(0) == Tok::Ellipsis;
                if spread {
                    self.bump();
                }
                self.push_expr_frame(
                    m,
                    FrameKind::List {
                        start,
                        items: Vec::new(),
                        spread,
                    },
                    false,
                )
            }
            Tok::LBrace => {
                let start = self.bump().span.start;
                self.skip_nli();
                if *self.peek_kind(0) == Tok::RBrace {
                    let end = self.bump().span.end;
                    let id = self
                        .ast
                        .push_expr(ExprKind::Object(Vec::new()), Span { start, end });
                    m.step = Step::GotExpr(id, false);
                    return Ok(());
                }
                m.step = Step::WantObjectEntry {
                    start,
                    entries: Vec::new(),
                };
                Ok(())
            }
            _ => self.step_primary_kw(m),
        }
    }

    fn step_primary_kw(&mut self, m: &mut Machine) -> Result<(), ParseError> {
        match self.peek_kind(0) {
            Tok::Kw(Kw::If) => {
                let start = self.bump().span.start;
                self.skip_nl();
                self.push_expr_frame(m, FrameKind::Branch(BranchFrame::IfCond { start }), false)
            }
            Tok::Kw(Kw::Match) => {
                let start = self.bump().span.start;
                self.push_expr_frame(m, FrameKind::Match(MatchFrame::Scrut { start }), false)
            }
            Tok::Kw(Kw::Try) => {
                let start = self.bump().span.start;
                self.push_expr_frame(m, FrameKind::Branch(BranchFrame::TryBody { start }), false)
            }
            Tok::Kw(Kw::Raise) => {
                let start = self.bump().span.start;
                self.skip_nl();
                self.push_expr_frame(m, FrameKind::Branch(BranchFrame::Raise { start }), false)
            }
            Tok::Kw(Kw::Let) => {
                let start = self.bump().span.start;
                let name = self.expect_name("expected variable name")?;
                self.expect(&Tok::Eq, "expected '='")?;
                self.skip_nli();
                self.push_expr_frame(m, FrameKind::Bind(BindFrame::LetVal { start, name }), true)
            }
            Tok::Kw(Kw::For) => {
                let start = self.bump().span.start;
                self.skip_nl();
                let item = self.expect_name("expected loop variable")?;
                let index = if *self.peek_kind(0) == Tok::Comma {
                    self.bump();
                    Some(self.expect_name("expected index variable")?)
                } else {
                    None
                };
                self.expect(&Tok::Kw(Kw::In), "expected 'in'")?;
                self.skip_nl();
                self.push_expr_frame(
                    m,
                    FrameKind::Bind(BindFrame::ForList { start, item, index }),
                    false,
                )
            }
            Tok::Kw(Kw::Query) => {
                let start = self.bump().span.start;
                self.expect(&Tok::LParen, "expected '('")?;
                self.push_expr_frame(m, FrameKind::Bind(BindFrame::Query { start }), false)
            }
            Tok::Kw(Kw::Fn) => self.enter_fn_lambda(m),
            _ => Err(self.err_cur("expected expression")),
        }
    }

    fn enter_paren(&mut self, m: &mut Machine) -> Result<(), ParseError> {
        let mut depth_added = 0usize;
        let saved = m.ctx;
        loop {
            if self.is_paren_lambda() {
                let start = self.bump().span.start;
                let mut params = Vec::new();
                while let Some(param) = self.take_name() {
                    params.push(param);
                    if *self.peek_kind(0) != Tok::Comma {
                        break;
                    }
                    self.bump();
                }
                self.bump();
                self.bump();
                self.skip_nli();
                self.enter_depth()?;
                let keep_forbid = depth_added == 0 && saved.forbid_in;
                let lam_saved = if depth_added > 0 {
                    m.frames.push(Frame {
                        saved,
                        kind: FrameKind::Paren { depth_added },
                    });
                    Ctx::fresh(m.ops.len(), keep_forbid)
                } else {
                    saved
                };
                m.frames.push(Frame {
                    saved: lam_saved,
                    kind: FrameKind::Bind(BindFrame::Lambda { start, params }),
                });
                m.ctx = Ctx::fresh(m.ops.len(), keep_forbid);
                m.step = Step::WantExpr;
                return Ok(());
            }
            let start = self.bump().span.start;
            if *self.peek_kind(0) == Tok::RParen {
                let end = self.bump().span.end;
                let unit = self.ast.push_expr(ExprKind::Unit, Span { start, end });
                if depth_added > 0 {
                    m.frames.push(Frame {
                        saved,
                        kind: FrameKind::Paren { depth_added },
                    });
                    m.ctx = Ctx::fresh(m.ops.len(), false);
                }
                m.step = Step::GotExpr(unit, false);
                return Ok(());
            }
            self.enter_depth()?;
            depth_added += 1;
            if *self.peek_kind(0) != Tok::LParen {
                m.frames.push(Frame {
                    saved,
                    kind: FrameKind::Paren { depth_added },
                });
                m.ctx = Ctx::fresh(m.ops.len(), false);
                m.step = Step::WantExpr;
                return Ok(());
            }
        }
    }

    fn enter_fn_lambda(&mut self, m: &mut Machine) -> Result<(), ParseError> {
        let start = self.bump().span.start;
        self.expect(&Tok::LParen, "expected '('")?;
        self.skip_nl();
        let mut params = Vec::new();
        while *self.peek_kind(0) != Tok::RParen {
            params.push(self.expect_name("expected parameter name")?);
            if !self.eat_comma_before(&Tok::RParen) {
                break;
            }
        }
        self.expect(&Tok::RParen, "expected ')'")?;
        match self.peek_kind(0) {
            Tok::FatArrow => {
                self.bump();
                if *self.peek_kind(0) == Tok::Nl && *self.peek_kind(1) == Tok::Indent {
                    self.skip_nl();
                    let fallback_end = self.bump().span.end;
                    self.enter_depth()?;
                    let saved = m.ctx;
                    m.ctx = Ctx::fresh(m.ops.len(), false);
                    m.step = Step::WantStmt(BlockFrame {
                        saved,
                        kind: BlockKind::FnLambda { start, params },
                        stmts: Vec::new(),
                        fallback_end,
                        has_end: true,
                        fn_idx: None,
                        depth_added: 1,
                    });
                    Ok(())
                } else {
                    self.skip_nl();
                    let forbid_in = m.ctx.forbid_in;
                    self.push_expr_frame(
                        m,
                        FrameKind::Bind(BindFrame::Lambda { start, params }),
                        forbid_in,
                    )
                }
            }
            Tok::Colon => {
                let colon_end = self.bump().span.end;
                let (fallback_end, has_end) =
                    if *self.peek_kind(0) == Tok::Nl && *self.peek_kind(1) == Tok::Indent {
                        self.skip_nl();
                        (self.bump().span.end, true)
                    } else {
                        (colon_end, false)
                    };
                self.enter_depth()?;
                let saved = m.ctx;
                m.ctx = Ctx::fresh(m.ops.len(), false);
                m.step = Step::WantStmt(BlockFrame {
                    saved,
                    kind: BlockKind::FnLambda { start, params },
                    stmts: Vec::new(),
                    fallback_end,
                    has_end,
                    fn_idx: None,
                    depth_added: 1,
                });
                Ok(())
            }
            _ => Err(self.err_cur("expected '=>' or ':'")),
        }
    }

    fn enter_object_entry(
        &mut self,
        m: &mut Machine,
        start: Pos,
        mut entries: Vec<ObjectEntry>,
    ) -> Result<(), ParseError> {
        loop {
            if let Some(ident) = self.take_name() {
                if *self.peek_kind(0) == Tok::Colon {
                    self.bump();
                    self.skip_nli();
                    let key = ObjKey::Kv {
                        key: ident.name,
                        key_span: ident.span,
                    };
                    return self.push_expr_frame(
                        m,
                        FrameKind::Object {
                            start,
                            entries,
                            key,
                        },
                        false,
                    );
                }
                entries.push(ObjectEntry::Shorthand(ident));
                if self.eat_nli_comma_before(&Tok::RBrace) {
                    continue;
                }
                let end = self.expect(&Tok::RBrace, "expected '}'")?.span.end;
                let id = self
                    .ast
                    .push_expr(ExprKind::Object(entries), Span { start, end });
                m.step = Step::GotExpr(id, false);
                return Ok(());
            }
            let key = match self.peek_kind(0) {
                Tok::Kw(k) => {
                    let key = k.as_str().to_owned();
                    let key_span = self.bump().span;
                    self.expect(&Tok::Colon, "expected ':'")?;
                    self.skip_nli();
                    ObjKey::Kv { key, key_span }
                }
                Tok::Ellipsis => {
                    self.bump();
                    self.skip_nli();
                    ObjKey::Spread
                }
                Tok::StringStart => {
                    let k_start = self.bump().span.start;
                    let tok = self.bump();
                    let (key, k_end) = match tok.kind {
                        Tok::StringChars(s) => (
                            s,
                            self.expect(&Tok::StringEnd, "expected closing '\"'")?
                                .span
                                .end,
                        ),
                        Tok::StringEnd => (String::new(), tok.span.end),
                        _ => {
                            return Err(self.err_tok(
                                &tok,
                                self.peek_kind(0),
                                "expected closing '\"'",
                            ));
                        }
                    };
                    self.expect(&Tok::Colon, "expected ':'")?;
                    self.skip_nli();
                    ObjKey::Kv {
                        key,
                        key_span: Span {
                            start: k_start,
                            end: k_end,
                        },
                    }
                }
                _ => return Err(self.err_cur("expected object entry")),
            };
            return self.push_expr_frame(
                m,
                FrameKind::Object {
                    start,
                    entries,
                    key,
                },
                false,
            );
        }
    }

    fn advance_text(
        &mut self,
        m: &mut Machine,
        start: Pos,
        mut parts: Vec<TextPart>,
        dec_depth: bool,
    ) -> Result<(), ParseError> {
        if dec_depth {
            self.text_depth -= 1;
        }
        loop {
            if let Some(s) = self.take_string_chars() {
                parts.push(TextPart::Literal(s));
                continue;
            }
            match self.peek_kind(0) {
                Tok::InterpStart => {
                    self.bump();
                    if self.text_depth >= self.limits.max_text_depth {
                        return Err(ParseError {
                            kind: ParseErrorKind::TooDeep,
                            pos: err_pos(self.peek(0)),
                            message: "text interpolation nesting too deep".to_owned(),
                            correction: None,
                            hint: None,
                        });
                    }
                    self.text_depth += 1;
                    m.frames.push(Frame {
                        saved: m.ctx,
                        kind: FrameKind::Text { start, parts },
                    });
                    m.ctx = Ctx::fresh(m.ops.len(), false);
                    m.step = Step::WantExpr;
                    return Ok(());
                }
                Tok::StringEnd => {
                    let end = self.bump().span.end;
                    let id = self
                        .ast
                        .push_expr(ExprKind::Text(parts), Span { start, end });
                    m.step = Step::GotExpr(id, false);
                    return Ok(());
                }
                _ => return Err(self.err_cur("expected string content or '\"'")),
            }
        }
    }

    fn step_got_expr(
        &mut self,
        m: &mut Machine,
        mut expr: ExprId,
        blocky: bool,
    ) -> Result<Option<ExprId>, ParseError> {
        if matches!(
            m.frames.last(),
            Some(Frame {
                kind: FrameKind::Match(MatchFrame::PatVal { .. }),
                ..
            })
        ) {
            return self.pop_frame(m, expr);
        }
        if m.ctx.state != ExprState::AfterPipe {
            let Some(next) = self.parse_postfix_after(m, expr)? else {
                return Ok(None);
            };
            expr = next;
        }
        if blocky && *self.peek_kind(0) == Tok::Nl {
            let (n, after) = self.peek_past_nl();
            let cont_bin = bin_op(after).is_some();
            let cont_cmp = m.ctx.state != ExprState::AfterCmp
                && cmp_op(after).is_some_and(|op| !(m.ctx.forbid_in && op == CmpOp::In));
            let cont_pipe = m.ctx.allow_pipe && *after == Tok::Pipe;
            if cont_bin || cont_cmp || cont_pipe {
                self.pos += n;
            }
        }
        let kind = self.peek_kind(0);
        if m.ctx.state != ExprState::AfterPipe {
            if let Some((prec, op)) = bin_op(kind) {
                expr = self.reduce_ops(m, expr, prec);
                m.ctx.state = ExprState::Normal;
                self.bump();
                self.skip_nl();
                m.ops.push(Op::Bin {
                    op,
                    lhs: expr,
                    prec,
                });
                m.step = Step::WantExpr;
                return Ok(None);
            }
            if let Some(op) = cmp_op(kind)
                && !(m.ctx.forbid_in && op == CmpOp::In)
            {
                let reduced = self.reduce_ops(m, expr, 6);
                if m.ctx.state == ExprState::AfterCmp {
                    expr = reduced;
                } else {
                    self.bump();
                    self.skip_nl();
                    m.ops.push(Op::Cmp { op, lhs: reduced });
                    m.step = Step::WantExpr;
                    return Ok(None);
                }
            }
        }
        expr = self.reduce_ops(m, expr, 0);
        if m.ctx.allow_pipe && *self.peek_kind(0) == Tok::Pipe {
            return self.step_pipe(m, expr);
        }
        self.pop_frame(m, expr)
    }

    fn step_pipe(&mut self, m: &mut Machine, expr: ExprId) -> Result<Option<ExprId>, ParseError> {
        self.bump();
        self.skip_nl();
        if let Some(first) = self.take_name() {
            let func = self.parse_funcname(first)?;
            if *self.peek_kind(0) == Tok::LParen {
                m.ctx.state = ExprState::AfterPipe;
                self.push_call(m, Some(expr), func)?;
                return Ok(None);
            }
            let span = func.span;
            let start = self.ast.expr_span(expr).start;
            let piped = self.ast.push_expr(
                ExprKind::Pipe {
                    input: expr,
                    stage: PipeStage::Call {
                        func,
                        args: Vec::new(),
                        span,
                    },
                },
                Span {
                    start,
                    end: span.end,
                },
            );
            m.ctx.state = ExprState::AfterPipe;
            m.step = Step::GotExpr(piped, false);
            return Ok(None);
        }
        m.frames.push(Frame {
            saved: m.ctx,
            kind: FrameKind::PipeExpr { input: expr },
        });
        m.ctx = Ctx {
            ops_base: m.ops.len(),
            allow_pipe: false,
            forbid_in: false,
            state: ExprState::Normal,
        };
        m.step = Step::WantExpr;
        Ok(None)
    }

    fn reduce_ops(&mut self, m: &mut Machine, mut rhs: ExprId, min_prec: u8) -> ExprId {
        let mut split = m.ops.len();
        while split > m.ctx.ops_base && m.ops[split - 1].prec() >= min_prec {
            split -= 1;
        }
        for op in m.ops.drain(split..).rev() {
            let end = self.ast.expr_span(rhs).end;
            match op {
                Op::Bin { op, lhs, .. } => {
                    let start = self.ast.expr_span(lhs).start;
                    rhs = self
                        .ast
                        .push_expr(ExprKind::Binary { op, lhs, rhs }, Span { start, end });
                    m.ctx.state = ExprState::Normal;
                }
                Op::Cmp { op, lhs } => {
                    let start = self.ast.expr_span(lhs).start;
                    rhs = self
                        .ast
                        .push_expr(ExprKind::Compare { op, lhs, rhs }, Span { start, end });
                    m.ctx.state = ExprState::AfterCmp;
                }
                Op::Not(start) => {
                    self.depth -= 1;
                    rhs = self.ast.push_expr(
                        ExprKind::Unary {
                            op: UnaryOp::Not,
                            expr: rhs,
                        },
                        Span { start, end },
                    );
                    m.ctx.state = ExprState::Normal;
                }
                Op::Neg(start) => {
                    self.depth -= 1;
                    rhs = self.ast.push_expr(
                        ExprKind::Unary {
                            op: UnaryOp::Neg,
                            expr: rhs,
                        },
                        Span { start, end },
                    );
                }
                Op::Bang(start) => {
                    self.depth -= 1;
                    rhs = self.ast.push_expr(
                        ExprKind::Unary {
                            op: UnaryOp::Bang,
                            expr: rhs,
                        },
                        Span { start, end },
                    );
                }
            }
        }
        rhs
    }

    fn parse_postfix_after(
        &mut self,
        m: &mut Machine,
        mut base: ExprId,
    ) -> Result<Option<ExprId>, ParseError> {
        loop {
            match self.peek_kind(0) {
                Tok::Dot | Tok::OptDot => {
                    let optional = self.bump().kind == Tok::OptDot;
                    if optional && *self.peek_kind(0) == Tok::LBracket {
                        self.bump();
                        self.push_expr_frame(
                            m,
                            FrameKind::Index {
                                base,
                                optional: true,
                            },
                            false,
                        )?;
                        return Ok(None);
                    }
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
                Tok::LBracket => {
                    self.bump();
                    self.push_expr_frame(
                        m,
                        FrameKind::Index {
                            base,
                            optional: false,
                        },
                        false,
                    )?;
                    return Ok(None);
                }
                _ => return Ok(Some(base)),
            }
        }
    }

    fn pop_frame(&mut self, m: &mut Machine, expr: ExprId) -> Result<Option<ExprId>, ParseError> {
        let Some(frame) = m.frames.pop() else {
            return Ok(Some(expr));
        };
        let saved = frame.saved;
        match frame.kind {
            FrameKind::Paren { depth_added } => {
                self.expect(&Tok::RParen, "expected ')'")?;
                self.depth -= 1;
                if depth_added > 1 {
                    m.frames.push(Frame {
                        saved,
                        kind: FrameKind::Paren {
                            depth_added: depth_added - 1,
                        },
                    });
                    m.ctx = Ctx::fresh(m.ops.len(), false);
                } else {
                    m.ctx = saved;
                }
                m.step = Step::GotExpr(expr, false);
            }
            FrameKind::List {
                start,
                items,
                spread,
            } => self.pop_list(m, saved, start, items, spread, expr)?,
            FrameKind::Object {
                start,
                entries,
                key,
            } => self.pop_object(m, saved, start, entries, key, expr)?,
            FrameKind::CallArg {
                pipe_lhs,
                func,
                args,
                implicit,
            } => self.pop_call_arg(m, saved, pipe_lhs, func, args, implicit, expr)?,
            FrameKind::PipeExpr { input } => {
                let start = self.ast.expr_span(input).start;
                let end = self.ast.expr_span(expr).end;
                let id = self.ast.push_expr(
                    ExprKind::Pipe {
                        input,
                        stage: PipeStage::Expr(expr),
                    },
                    Span { start, end },
                );
                m.ctx = saved;
                m.ctx.state = ExprState::AfterPipe;
                m.step = Step::GotExpr(id, false);
            }
            FrameKind::Index { base, optional } => {
                let end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
                self.depth -= 1;
                let start = self.ast.expr_span(base).start;
                let id = self.ast.push_expr(
                    ExprKind::Index {
                        base,
                        index: expr,
                        optional,
                    },
                    Span { start, end },
                );
                m.ctx = saved;
                m.step = Step::GotExpr(id, false);
            }
            FrameKind::Text { start, mut parts } => {
                self.expect(&Tok::InterpEnd, "expected '}'")?;
                parts.push(TextPart::Expr(expr));
                m.ctx = saved;
                m.step = Step::WantText {
                    start,
                    parts,
                    resumed: true,
                };
            }
            FrameKind::Branch(branch) => self.pop_branch_frame(m, saved, branch, expr)?,
            FrameKind::Bind(bind) => self.pop_bind_frame(m, saved, bind, expr)?,
            FrameKind::Match(mf) => {
                let end = self.ast.expr_span(expr).end;
                self.pop_match_frame(m, saved, mf, expr, end)?;
            }
        }
        Ok(None)
    }

    fn pop_list(
        &mut self,
        m: &mut Machine,
        saved: Ctx,
        start: Pos,
        mut items: Vec<ListItem>,
        spread: bool,
        expr: ExprId,
    ) -> Result<(), ParseError> {
        self.depth -= 1;
        items.push(if spread {
            ListItem::Spread(expr)
        } else {
            ListItem::Expr(expr)
        });
        m.ctx = saved;
        if self.eat_nli_comma_before(&Tok::RBracket) {
            let spread = *self.peek_kind(0) == Tok::Ellipsis;
            if spread {
                self.bump();
            }
            self.push_same_depth_frame(
                m,
                FrameKind::List {
                    start,
                    items,
                    spread,
                },
            );
            return Ok(());
        }
        let end = self.expect(&Tok::RBracket, "expected ']'")?.span.end;
        let id = self
            .ast
            .push_expr(ExprKind::List(items), Span { start, end });
        m.step = Step::GotExpr(id, false);
        Ok(())
    }

    fn pop_object(
        &mut self,
        m: &mut Machine,
        saved: Ctx,
        start: Pos,
        mut entries: Vec<ObjectEntry>,
        key: ObjKey,
        expr: ExprId,
    ) -> Result<(), ParseError> {
        self.depth -= 1;
        entries.push(match key {
            ObjKey::Kv { key, key_span } => ObjectEntry::KeyValue {
                key,
                key_span,
                value: expr,
            },
            ObjKey::Spread => ObjectEntry::Spread(expr),
        });
        m.ctx = saved;
        if self.eat_nli_comma_before(&Tok::RBrace) {
            m.step = Step::WantObjectEntry { start, entries };
            return Ok(());
        }
        let end = self.expect(&Tok::RBrace, "expected '}'")?.span.end;
        let id = self
            .ast
            .push_expr(ExprKind::Object(entries), Span { start, end });
        m.step = Step::GotExpr(id, false);
        Ok(())
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "call frame continuation carries pipe, callee, args, and implicit op state"
    )]
    fn pop_call_arg(
        &mut self,
        m: &mut Machine,
        saved: Ctx,
        pipe_lhs: Option<ExprId>,
        func: FuncName,
        mut args: Vec<CallArg>,
        implicit: Option<(ImplicitOp, Pos)>,
        expr: ExprId,
    ) -> Result<(), ParseError> {
        self.depth -= 1;
        args.push(if let Some((op, start)) = implicit {
            let end = self.ast.expr_span(expr).end;
            CallArg::Implicit {
                op,
                rhs: expr,
                span: Span { start, end },
            }
        } else {
            CallArg::Expr(expr)
        });
        m.ctx = saved;
        self.skip_nli();
        if *self.peek_kind(0) == Tok::Comma {
            self.bump();
            self.skip_nli();
            let next_imp = implicit_op(self.peek_kind(0)).map(|op| {
                let start = self.bump().span.start;
                self.skip_nli();
                (op, start)
            });
            self.push_same_depth_frame(
                m,
                FrameKind::CallArg {
                    pipe_lhs,
                    func,
                    args,
                    implicit: next_imp,
                },
            );
            return Ok(());
        }
        let end = self.expect(&Tok::RParen, "expected ')'")?.span.end;
        let id = self.finish_call(pipe_lhs, func, args, end);
        m.step = Step::GotExpr(id, false);
        Ok(())
    }

    fn finish_pop(&mut self, m: &mut Machine, saved: Ctx, kind: ExprKind, start: Pos, end: Pos) {
        self.depth -= 1;
        let id = self.ast.push_expr(kind, Span { start, end });
        m.ctx = saved;
        m.step = Step::GotExpr(id, false);
    }

    fn pop_branch_frame(
        &mut self,
        m: &mut Machine,
        saved: Ctx,
        kind: BranchFrame,
        expr: ExprId,
    ) -> Result<(), ParseError> {
        let end = self.ast.expr_span(expr).end;
        match kind {
            BranchFrame::IfCond { start } => {
                self.skip_nl();
                self.expect(&Tok::Kw(Kw::Then), "expected 'then'")?;
                self.skip_nl();
                m.frames.push(Frame {
                    saved,
                    kind: FrameKind::Branch(BranchFrame::IfThen { start, cond: expr }),
                });
                m.ctx = Ctx::fresh(m.ops.len(), false);
                m.step = Step::WantExpr;
            }
            BranchFrame::IfThen { start, cond } => {
                let (nl_count, after) = self.peek_past_nl();
                if *after == Tok::Kw(Kw::Else) {
                    self.pos += nl_count;
                    self.bump();
                    self.skip_nl();
                    m.frames.push(Frame {
                        saved,
                        kind: FrameKind::Branch(BranchFrame::IfElse {
                            start,
                            cond,
                            then_branch: expr,
                        }),
                    });
                    m.ctx = Ctx::fresh(m.ops.len(), false);
                    m.step = Step::WantExpr;
                } else {
                    self.depth -= 1;
                    let id = self.ast.push_expr(
                        ExprKind::If {
                            cond,
                            then_branch: expr,
                            else_branch: None,
                        },
                        Span { start, end },
                    );
                    m.ctx = saved;
                    m.step = Step::GotExpr(id, true);
                }
            }
            BranchFrame::IfElse {
                start,
                cond,
                then_branch,
            } => self.finish_pop(
                m,
                saved,
                ExprKind::If {
                    cond,
                    then_branch,
                    else_branch: Some(expr),
                },
                start,
                end,
            ),
            BranchFrame::TryBody { start } => {
                if *self.peek_kind(0) == Tok::Kw(Kw::Catch) {
                    self.bump();
                    m.frames.push(Frame {
                        saved,
                        kind: FrameKind::Branch(BranchFrame::TryCatch { start, body: expr }),
                    });
                    m.ctx = Ctx::fresh(m.ops.len(), false);
                    m.step = Step::WantExpr;
                } else {
                    self.finish_pop(
                        m,
                        saved,
                        ExprKind::Try {
                            body: expr,
                            catch_branch: None,
                        },
                        start,
                        end,
                    );
                }
            }
            BranchFrame::TryCatch { start, body } => self.finish_pop(
                m,
                saved,
                ExprKind::Try {
                    body,
                    catch_branch: Some(expr),
                },
                start,
                end,
            ),
            BranchFrame::Raise { start } => {
                self.finish_pop(m, saved, ExprKind::Raise(expr), start, end);
            }
        }
        Ok(())
    }

    fn pop_bind_frame(
        &mut self,
        m: &mut Machine,
        saved: Ctx,
        kind: BindFrame,
        expr: ExprId,
    ) -> Result<(), ParseError> {
        let end = self.ast.expr_span(expr).end;
        match kind {
            BindFrame::LetVal { start, name } => {
                self.skip_nli();
                self.expect(&Tok::Kw(Kw::In), "expected 'in'")?;
                self.skip_nli();
                m.frames.push(Frame {
                    saved,
                    kind: FrameKind::Bind(BindFrame::LetBody {
                        start,
                        name,
                        value: expr,
                    }),
                });
                m.ctx = Ctx::fresh(m.ops.len(), false);
                m.step = Step::WantExpr;
            }
            BindFrame::LetBody { start, name, value } => {
                self.finish_pop(
                    m,
                    saved,
                    ExprKind::LetIn {
                        name,
                        value,
                        body: expr,
                    },
                    start,
                    end,
                );
            }
            BindFrame::ForList { start, item, index } => {
                self.pop_for_list(m, saved, start, item, index, expr)?;
            }
            BindFrame::ForExpr {
                start,
                item,
                index,
                list,
            } => self.finish_pop(
                m,
                saved,
                ExprKind::For {
                    item,
                    index,
                    list,
                    body: LambdaBody::Expr(expr),
                },
                start,
                end,
            ),
            BindFrame::Query { start } => {
                let q_end = self.expect(&Tok::RParen, "expected ')'")?.span.end;
                self.finish_pop(m, saved, ExprKind::Query(expr), start, q_end);
            }
            BindFrame::Lambda { start, params } => self.finish_pop(
                m,
                saved,
                ExprKind::Lambda {
                    params,
                    body: LambdaBody::Expr(expr),
                },
                start,
                end,
            ),
            BindFrame::Block { block, wait } => {
                self.pop_block_stmt(m, block, wait, expr, end)?;
            }
        }
        Ok(())
    }

    fn pop_match_frame(
        &mut self,
        m: &mut Machine,
        saved: Ctx,
        kind: MatchFrame,
        expr: ExprId,
        end: Pos,
    ) -> Result<(), ParseError> {
        let (head, match_end) = match kind {
            MatchFrame::Scrut { start } => {
                let colon_end = self.expect(&Tok::Colon, "expected ':'")?.span.end;
                let indented = *self.peek_kind(0) == Tok::Nl && *self.peek_kind(1) == Tok::Indent;
                if indented {
                    self.skip_nl();
                    self.bump();
                } else {
                    let (n, after) = self.peek_past_nl();
                    if *after == Tok::Kw(Kw::When) {
                        self.pos += n;
                    }
                }
                let head = MatchHead {
                    start,
                    scrutinee: expr,
                    arms: Vec::new(),
                    indented,
                    arm_start: colon_end,
                };
                (head, colon_end)
            }
            MatchFrame::PatVal { head, state } => {
                self.pop_pattern_val(m, saved, head, state, expr, end);
                return Ok(());
            }
            MatchFrame::Arm { mut head, pattern } => {
                head.arms.push(MatchArm {
                    pattern,
                    body: expr,
                    span: Span {
                        start: head.arm_start,
                        end,
                    },
                });
                (head, end)
            }
        };
        self.advance_match(m, saved, head, match_end);
        Ok(())
    }

    fn pop_pattern_val(
        &mut self,
        m: &mut Machine,
        saved: Ctx,
        head: MatchHead,
        state: PatState,
        expr: ExprId,
        end: Pos,
    ) {
        let pattern = match state {
            PatState::Compare {
                op,
                op_start,
                neg,
                pv_start,
            } => Pattern::Compare {
                op,
                value: PatternValue {
                    neg,
                    expr,
                    span: Span {
                        start: pv_start,
                        end,
                    },
                },
                span: Span {
                    start: op_start,
                    end,
                },
            },
            PatState::First { neg, pv_start } => {
                let first = PatternValue {
                    neg,
                    expr,
                    span: Span {
                        start: pv_start,
                        end,
                    },
                };
                if *self.peek_kind(0) == Tok::DotDot {
                    self.bump();
                    let (neg, pv_start) = self.take_pattern_prefix();
                    m.step = Step::WantPatternVal {
                        saved,
                        head,
                        state: PatState::RangeEnd {
                            first,
                            neg,
                            pv_start,
                        },
                    };
                    return;
                }
                Pattern::Value(first)
            }
            PatState::RangeEnd {
                first,
                neg,
                pv_start,
            } => {
                let second = PatternValue {
                    neg,
                    expr,
                    span: Span {
                        start: pv_start,
                        end,
                    },
                };
                let span = Span {
                    start: first.span.start,
                    end: second.span.end,
                };
                Pattern::Range {
                    start: first,
                    end: second,
                    span,
                }
            }
        };
        m.step = Step::WantMatchArm {
            saved,
            head,
            pattern,
        };
    }

    fn pop_for_list(
        &mut self,
        m: &mut Machine,
        saved: Ctx,
        start: Pos,
        item: Ident,
        index: Option<Ident>,
        list: ExprId,
    ) -> Result<(), ParseError> {
        self.expect(&Tok::Colon, "expected ':'")?;
        if *self.peek_kind(0) == Tok::Nl && *self.peek_kind(1) == Tok::Indent {
            self.skip_nl();
            let fallback_end = self.bump().span.end;
            m.ctx = Ctx::fresh(m.ops.len(), false);
            m.step = Step::WantStmt(BlockFrame {
                saved,
                kind: BlockKind::For {
                    start,
                    item,
                    index,
                    list,
                },
                stmts: Vec::new(),
                fallback_end,
                has_end: true,
                fn_idx: None,
                depth_added: 1,
            });
        } else {
            self.skip_nl();
            m.frames.push(Frame {
                saved,
                kind: FrameKind::Bind(BindFrame::ForExpr {
                    start,
                    item,
                    index,
                    list,
                }),
            });
            m.ctx = Ctx::fresh(m.ops.len(), false);
            m.step = Step::WantExpr;
        }
        Ok(())
    }

    fn pop_block_stmt(
        &mut self,
        m: &mut Machine,
        mut block: BlockFrame,
        wait: StmtWait,
        expr: ExprId,
        end: Pos,
    ) -> Result<(), ParseError> {
        let is_let = matches!(wait, StmtWait::Let { .. });
        let sid = match wait {
            StmtWait::Expr => {
                let span = self.ast.expr_span(expr);
                self.ast.push_stmt(Stmt::Expr(expr), span)
            }
            StmtWait::Let { start, name } => {
                let span = Span { start, end };
                self.ast.push_stmt(
                    Stmt::Let {
                        name,
                        value: expr,
                        span,
                    },
                    span,
                )
            }
            StmtWait::Return { start } => {
                let span = Span { start, end };
                self.ast.push_stmt(Stmt::Return { value: expr, span }, span)
            }
        };
        block.stmts.push(sid);
        let stmt_idx = block.stmts.len() - 1;
        block.fallback_end = end;
        if is_let && matches!(self.peek_kind(0), Tok::Kw(Kw::Let | Kw::Use | Kw::Return)) {
            m.step = Step::WantStmt(block);
            return Ok(());
        }
        if self.match_nl() || matches!(self.peek_kind(0), Tok::Dedent | Tok::RParen | Tok::Eof) {
            m.step = Step::WantStmt(block);
            return Ok(());
        }
        Err(self.leftover_error(Some(expr), block.fn_idx, Some(stmt_idx)))
    }

    fn take_pattern_prefix(&mut self) -> (bool, Pos) {
        let start = self.peek(0).span.start;
        let neg = *self.peek_kind(0) == Tok::Minus;
        if neg {
            self.bump();
        }
        (neg, start)
    }

    fn advance_match(&mut self, m: &mut Machine, saved: Ctx, mut head: MatchHead, end: Pos) {
        let (nl_count, after) = self.peek_past_nl();
        if *after == Tok::Kw(Kw::When) {
            self.pos += nl_count;
            head.arm_start = self.bump().span.start;
            if matches!(self.peek_kind(0), Tok::Name(s) if s == "_") {
                let pattern = Pattern::Wildcard(self.bump().span);
                m.step = Step::WantMatchArm {
                    saved,
                    head,
                    pattern,
                };
                return;
            }
            let state = if let Some(op) = implicit_op(self.peek_kind(0)) {
                let op_start = self.bump().span.start;
                let (neg, pv_start) = self.take_pattern_prefix();
                PatState::Compare {
                    op,
                    op_start,
                    neg,
                    pv_start,
                }
            } else {
                let (neg, pv_start) = self.take_pattern_prefix();
                PatState::First { neg, pv_start }
            };
            m.step = Step::WantPatternVal { saved, head, state };
            return;
        }
        if head.indented && *after == Tok::Dedent {
            self.pos += nl_count;
            self.bump();
        }
        self.depth -= 1;
        let id = self.ast.push_expr(
            ExprKind::Match {
                scrutinee: head.scrutinee,
                arms: head.arms,
            },
            Span {
                start: head.start,
                end,
            },
        );
        m.ctx = saved;
        m.step = Step::GotExpr(id, true);
    }

    fn parse_funcname(&mut self, first: Ident) -> Result<FuncName, ParseError> {
        let start = first.span.start;
        let mut end = first.span.end;
        let (package, mut path) = if *self.peek_kind(0) == Tok::Colon
            && matches!(self.peek_kind(1), Tok::Name(_))
            && *self.peek_kind(2) == Tok::ColonColon
        {
            self.bump();
            let ns = self.take_name();
            self.bump();
            let (word, w_span) = self.expect_word()?;
            end = w_span.end;
            let path = ns
                .into_iter()
                .map(|id| id.name)
                .chain(std::iter::once(word))
                .collect();
            (Some(first.name), path)
        } else {
            (None, vec![first.name])
        };
        while *self.peek_kind(0) == Tok::ColonColon {
            self.bump();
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

    fn is_paren_lambda(&self) -> bool {
        let mut idx = 1usize;
        if *self.peek_kind(idx) == Tok::RParen {
            return *self.peek_kind(idx + 1) == Tok::FatArrow;
        }
        loop {
            if !matches!(self.peek_kind(idx), Tok::Name(_)) {
                return false;
            }
            idx += 1;
            match self.peek_kind(idx) {
                Tok::Comma => idx += 1,
                Tok::RParen => return *self.peek_kind(idx + 1) == Tok::FatArrow,
                _ => return false,
            }
        }
    }
}
