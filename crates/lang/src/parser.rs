use crate::ast::*;
use crate::error::Error;
use crate::lexer::{Piece, Token, lex};

/// Limits that keep hostile source from overflowing the compiler's own stack.
const MAX_NESTING: u32 = 200;
const MAX_CHAIN: u32 = 500;
/// Cranelift stops at 65,535.
const MAX_PARAMS: usize = 255;

pub fn parse(source: &str) -> Result<Program, Error> {
    let tokens = lex(source, 0..source.len())?;
    // A type may name a struct defined further down.
    let structs: Vec<&str> = tokens
        .windows(2)
        .filter(|pair| pair[0].0 == Token::Key("struct") && pair[1].0 == Token::Name)
        .map(|pair| &source[pair[1].1.clone()])
        .collect();
    let mut parser = Parser { source, tokens, at: 0, nesting: 0, structs: &structs };
    let mut program = Program { structs: Vec::new(), consts: Vec::new(), functions: Vec::new(), main: Vec::new() };
    loop {
        parser.skip_empty_statements();
        match parser.peek() {
            Token::EndOfFile => return Ok(program),
            Token::Key("struct") => program.structs.push(parser.structure()?),
            Token::Key("const") => program.consts.push(parser.constant()?),
            Token::Key("fn") => program.functions.push(parser.function()?),
            _ => program.main.push(parser.statement()?),
        }
        if *parser.peek() != Token::EndOfFile {
            parser.end_of_statement()?;
        }
    }
}

struct Parser<'a> {
    source: &'a str,
    tokens: Vec<(Token, Span)>,
    at: usize,
    nesting: u32,
    structs: &'a [&'a str],
}

impl Parser<'_> {
    fn peek(&self) -> &Token {
        &self.tokens[self.at].0
    }

    fn span(&self) -> Span {
        self.tokens[self.at].1.clone()
    }

    fn previous_end(&self) -> usize {
        self.tokens[self.at.saturating_sub(1)].1.end
    }

    /// The last token is always `EndOfFile`, and it is never passed.
    fn advance(&mut self) -> Token {
        // The only backtracking over tokens is over line breaks before an
        // optional else. Keep those; take ownership of text instead of cloning it.
        let token = &mut self.tokens[self.at].0;
        match token {
            Token::EndOfFile => Token::EndOfFile,
            Token::EndOfLine => {
                self.at += 1;
                Token::EndOfLine
            }
            _ => {
                self.at += 1;
                std::mem::replace(token, Token::EndOfFile)
            }
        }
    }

    fn accept(&mut self, token: Token) -> bool {
        let found = *self.peek() == token;
        if found {
            self.advance();
        }
        found
    }

    fn expect(&mut self, symbol: &'static str, why: &str) -> Result<(), Error> {
        if self.accept(Token::Symbol(symbol)) {
            return Ok(());
        }
        Err(self.unexpected(&format!("expected `{symbol}` {why}")))
    }

    fn unexpected(&self, message: &str) -> Error {
        let found = match self.peek() {
            Token::EndOfFile => "the code ends here".to_string(),
            Token::EndOfLine => "the line ends here".to_string(),
            _ => format!("found `{}`", &self.source[self.span()]),
        };
        Error::new("syntax", &self.span(), format!("{message}, but {found}"))
    }

    fn skip_lines(&mut self) {
        while self.accept(Token::EndOfLine) {}
    }

    fn skip_empty_statements(&mut self) {
        while self.accept(Token::EndOfLine) || self.accept(Token::Symbol(";")) {}
    }

    fn end_of_statement(&mut self) -> Result<(), Error> {
        match self.peek() {
            Token::EndOfLine | Token::Symbol(";") => Ok(()),
            _ => Err(self.unexpected("expected a new line").hint("put one statement on each line, or use `;`")),
        }
    }

    fn name(&mut self, what: &str) -> Result<(String, Span), Error> {
        let span = self.span();
        match self.peek() {
            Token::Name => {
                let name = self.source[span.clone()].to_owned();
                self.advance();
                Ok((name, span))
            }
            _ => Err(self.unexpected(&format!("expected a name for {what}"))),
        }
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        self.nesting += 1;
        if self.nesting > MAX_NESTING {
            return Err(Error::new("too-complex", &self.span(), "this code is nested too deeply"));
        }
        let result = parse(self)?;
        self.nesting -= 1;
        Ok(result)
    }

    // ---- definitions and statements

    fn constant(&mut self) -> Result<Const, Error> {
        let (name, span, ty, value) = self.definition("the const")?;
        Ok(Const { name, span, ty, value })
    }

    /// What `let`, `var` and `const` share: `name: type = value`, with the type left out or not.
    fn definition(&mut self, what: &str) -> Result<(String, Span, Option<Type>, Expr), Error> {
        self.advance();
        let (name, span) = self.name(what)?;
        let ty = if self.accept(Token::Symbol(":")) { Some(self.ty()?) } else { None };
        self.expect("=", "and a value")?;
        self.skip_lines();
        Ok((name, span, ty, self.expr()?))
    }

    fn structure(&mut self) -> Result<StructDef, Error> {
        self.advance();
        let (name, span) = self.name("the struct")?;
        self.expect("{", "to start the fields")?;
        let mut fields = Vec::new();
        let mut separated = true;
        loop {
            separated |= *self.peek() == Token::EndOfLine;
            self.skip_lines();
            if self.accept(Token::Symbol("}")) {
                break;
            }
            if !separated {
                return Err(self.unexpected("expected `,` or a new line between fields"));
            }
            let (field, field_span) = self.name("the field")?;
            if fields.len() == MAX_PARAMS {
                let message = format!("a struct can't have more than {MAX_PARAMS} fields");
                return Err(Error::new("too-complex", &field_span, message).hint("keep many values in a list"));
            }
            self.expect(":", "and a type after the field name")?;
            fields.push(Param { name: field, span: field_span, ty: self.ty()?, can_change: false });
            separated = self.accept(Token::Symbol(","));
        }
        if fields.is_empty() {
            return Err(Error::new("syntax", &span, "a struct needs at least one field").hint("for example `struct Road { to: int }`"));
        }
        Ok(StructDef { name, span, fields })
    }

    fn function(&mut self) -> Result<Function, Error> {
        self.advance();
        let (name, span) = self.name("the function")?;
        self.expect("(", "after the function name")?;
        let mut params = Vec::new();
        while *self.peek() != Token::Symbol(")") {
            let can_change = self.accept(Token::Key("var"));
            let (name, span) = self.name("the parameter")?;
            if params.len() == MAX_PARAMS {
                let message = format!("a function can't have more than {MAX_PARAMS} parameters");
                return Err(Error::new("too-complex", &span, message).hint("pass many values in a list"));
            }
            self.expect(":", "and a type after the parameter name")?;
            params.push(Param { name, span, ty: self.ty()?, can_change });
            if !self.accept(Token::Symbol(",")) {
                break;
            }
        }
        self.expect(")", "after the parameters")?;
        let returns = if self.accept(Token::Symbol("->")) { self.plain_ty()? } else { Type::Nothing };
        let fails = self.accept(Token::Key("or"));
        if fails {
            if !self.at_name("error") {
                return Err(self.unexpected("expected `error` after `or`").hint("a function that can fail gives for example `int or error`"));
            }
            self.advance();
        }
        Ok(Function { name, span, params, returns, fails, body: self.block()? })
    }

    fn at_name(&self, name: &str) -> bool {
        *self.peek() == Token::Name && &self.source[self.span()] == name
    }

    /// The type of something that holds a value. An error isn't one: it is handled where it happens.
    fn ty(&mut self) -> Result<Type, Error> {
        let ty = self.plain_ty()?;
        if *self.peek() == Token::Key("or") {
            return Err(Error::new("syntax", &self.span(), "only the result of a function can be `or error`")
                .hint("say what happens next to the call, for example `let n = read() else 0`"));
        }
        Ok(ty)
    }

    fn plain_ty(&mut self) -> Result<Type, Error> {
        let span = self.span();
        match self.advance() {
            Token::Symbol("[") => {
                let item = self.nested(Self::ty)?;
                self.expect("]", "after the list's type")?;
                Ok(Type::List(Box::new(item)))
            }
            Token::Name => {
                let name = &self.source[span.clone()];
                match name {
                    "int" => Ok(Type::Int),
                    "float" => Ok(Type::Float),
                    "bool" => Ok(Type::Bool),
                    "text" => Ok(Type::Text),
                    _ if self.structs.contains(&name) => Ok(Type::Struct(name.to_owned())),
                    _ => Err(Error::new("unknown-type", &span, format!("there is no type `{name}`"))
                        .hint("the types are int, float, bool, text, lists such as [int], and the structs in this file")),
                }
            }
            _ => Err(Error::new("syntax", &span, "expected a type").hint("for example int, text or [int]")),
        }
    }

    fn open_block(&mut self) -> Result<(), Error> {
        if *self.peek() == Token::Symbol("=") {
            return Err(Error::new("assign-in-condition", &self.span(), "`=` changes a variable").hint("use `==` to compare"));
        }
        if *self.peek() == Token::Key("else") {
            let error = self.unexpected("expected `{` to start a block");
            return Err(error.hint("put parentheses around the whole value: `if (ready() else false) { }`"));
        }
        self.expect("{", "to start a block")
    }

    fn block(&mut self) -> Result<Vec<Stmt>, Error> {
        let open = self.span();
        self.open_block()?;
        self.nested(|p| {
            let mut body = Vec::new();
            loop {
                p.skip_empty_statements();
                match p.peek() {
                    Token::Symbol("}") => break,
                    Token::EndOfFile => return Err(Error::new("block-not-closed", &open, "this `{` has no matching `}`")),
                    _ => body.push(p.statement()?),
                }
                if !matches!(p.peek(), Token::Symbol("}") | Token::EndOfFile) {
                    p.end_of_statement()?;
                }
            }
            p.advance();
            Ok(body)
        })
    }

    fn statement(&mut self) -> Result<Stmt, Error> {
        let stmt = self.plain_statement()?;
        let has_value = matches!(stmt.kind, StmtKind::Define { .. } | StmtKind::Assign { .. } | StmtKind::Expr(_));
        // Anything else after `else` was a value, and is in the statement.
        if !has_value || !self.accept(Token::Key("else")) {
            return Ok(stmt);
        }
        let problem = if *self.peek() == Token::Name { Some(self.name("the problem")?) } else { None };
        let span = stmt.span.clone();
        Ok(Stmt { kind: StmtKind::Handled { stmt: Box::new(stmt), problem, body: self.block()? }, span })
    }

    fn plain_statement(&mut self) -> Result<Stmt, Error> {
        if *self.peek() == Token::Key("else") {
            let error = self.unexpected("expected a statement");
            return Err(error.hint("put `else` on the line of the call it belongs to, or after the `}` of an `if`"));
        }
        let start = self.span();
        let Token::Key(key) = *self.peek() else { return self.simple_statement() };
        let kind = match key {
            "let" | "var" => {
                let (name, span, ty, value) = self.definition("the variable")?;
                return Ok(Stmt { kind: StmtKind::Define { name, can_change: key == "var", ty, value }, span });
            }
            "if" => self.if_statement()?,
            "while" => {
                self.advance();
                StmtKind::While { condition: self.before_block()?, body: self.block()? }
            }
            "for" => {
                self.advance();
                let (name, span) = self.name("the loop variable")?;
                if !self.accept(Token::Key("in")) {
                    return Err(self.unexpected("expected `in`").hint("for example `for i in 0..10 { }`"));
                }
                let reverse = self.accept(Token::Key("reverse"));
                let first = self.before_block()?;
                let kind = if self.accept(Token::Symbol("..")) {
                    let to = self.before_block()?;
                    // `step` isn't reserved: only this place gives the word a meaning.
                    let has_step = self.at_name("step");
                    let step = if has_step {
                        self.advance();
                        Some(self.before_block()?)
                    } else {
                        None
                    };
                    StmtKind::ForRange { name, from: first, to, step, reverse, body: self.block()? }
                } else if reverse {
                    return Err(self.unexpected("expected `..`").hint("`reverse` needs a range, for example `reverse 0..10`"));
                } else {
                    StmtKind::ForEach { name, list: first, body: self.block()? }
                };
                return Ok(Stmt { kind, span });
            }
            "return" => {
                self.advance();
                let empty = matches!(self.peek(), Token::EndOfLine | Token::EndOfFile | Token::Symbol("}" | ";"));
                StmtKind::Return(if empty { None } else { Some(self.expr()?) })
            }
            "break" => {
                self.advance();
                StmtKind::Break
            }
            "continue" => {
                self.advance();
                StmtKind::Continue
            }
            "const" => return Err(Error::new("const-in-block", &start, "a const can't be defined inside a block")),
            "struct" => return Err(Error::new("struct-in-block", &start, "a struct can't be defined inside a block")),
            "fn" => return Err(Error::new("function-in-block", &start, "functions can't be defined inside a block")),
            _ => return self.simple_statement(),
        };
        Ok(Stmt { kind, span: start })
    }

    fn if_statement(&mut self) -> Result<StmtKind, Error> {
        self.advance();
        let condition = self.before_block()?;
        let then = self.block()?;
        // `else` may start on the next line.
        let after_block = self.at;
        self.skip_lines();
        let otherwise = if !self.accept(Token::Key("else")) {
            self.at = after_block;
            Vec::new()
        } else if *self.peek() == Token::Key("if") {
            let span = self.span();
            vec![Stmt { kind: self.nested(Self::if_statement)?, span }]
        } else {
            self.block()?
        };
        Ok(StmtKind::If { condition, then, otherwise })
    }

    fn simple_statement(&mut self) -> Result<Stmt, Error> {
        let in_parentheses = *self.peek() == Token::Symbol("(");
        let target = self.expr()?;
        let span = target.span.clone();
        let op = match self.peek() {
            Token::Symbol("=") => None,
            Token::Symbol("+=") => Some(Op::Add),
            Token::Symbol("-=") => Some(Op::Sub),
            Token::Symbol("*=") => Some(Op::Mul),
            Token::Symbol("/=") => Some(Op::Div),
            _ => return Ok(Stmt { kind: StmtKind::Expr(target), span }),
        };
        match target.kind {
            ExprKind::Name(_) if in_parentheses => {
                let error = Error::new("bad-target", &span, "a variable is changed without parentheses around it");
                return Err(error.hint("write `x = 5`, not `(x) = 5`"));
            }
            ExprKind::Name(_) | ExprKind::Index(..) | ExprKind::Field(..) => {}
            _ => return Err(Error::new("bad-target", &span, "only a variable, a list item or a field can be changed")),
        }
        self.advance();
        self.skip_lines();
        let value = self.expr()?;
        Ok(Stmt { kind: StmtKind::Assign { target, op, value }, span })
    }

    // ---- expressions

    fn expr(&mut self) -> Result<Expr, Error> {
        let start = self.span().start;
        let mut last = self.before_block()?;
        let mut first = Vec::new();
        while *self.peek() == Token::Key("else") && !self.at_handler() {
            if first.len() as u32 == MAX_CHAIN {
                return Err(Error::new("too-complex", &self.span(), "this expression is too long").hint("split it with `let`"));
            }
            self.advance();
            let value = if *self.peek() == Token::Key("if") { self.nested(Self::if_value)? } else { self.unary()? };
            // `f() else 0 + 1` could mean two things, so it means neither.
            if (0..6).any(|level| self.operator(level).is_some()) {
                return Err(self.unexpected("expected only one value after `else`")
                    .hint("put parentheses around `(call else value)`, or around everything after `else`"));
            }
            first.push(std::mem::replace(&mut last, value));
        }
        while let Some(call) = first.pop() {
            last = Expr { kind: ExprKind::Else(Box::new(call), Box::new(last)), span: start..self.previous_end() };
        }
        Ok(last)
    }

    /// `else {` or `else name {`, which belongs to the statement.
    fn at_handler(&self) -> bool {
        let next = |n: usize| self.tokens.get(self.at + n).map(|(token, _)| token);
        next(1) == Some(&Token::Symbol("{")) || next(1) == Some(&Token::Name) && next(2) == Some(&Token::Symbol("{"))
    }

    /// A value with a block after it. There, one with `else` needs parentheses.
    fn before_block(&mut self) -> Result<Expr, Error> {
        self.nested(|p| if *p.peek() == Token::Key("if") { p.if_value() } else { p.binary(0) })
    }

    /// An `if` that chooses a value. It takes the whole expression, so inside a longer one
    /// it needs parentheses.
    fn if_value(&mut self) -> Result<Expr, Error> {
        let start = self.span();
        self.advance();
        let condition = self.before_block()?;
        let then = self.side()?;
        // `else` may start on the next line.
        self.skip_lines();
        if !self.accept(Token::Key("else")) {
            return Err(Error::new("missing-else", &start, "this `if` gives no value when the condition is false"));
        }
        let otherwise = if *self.peek() == Token::Key("if") { self.nested(Self::if_value)? } else { self.side()? };
        let kind = ExprKind::If(Box::new(condition), Box::new(then), Box::new(otherwise));
        Ok(Expr { kind, span: start.start..self.previous_end() })
    }

    /// `{ value }`
    fn side(&mut self) -> Result<Expr, Error> {
        self.open_block()?;
        self.skip_lines();
        let value = self.expr()?;
        self.skip_lines();
        if !self.accept(Token::Symbol("}")) {
            let error = self.unexpected("expected `}` after the value");
            return Err(error.hint("each side of an `if` that gives a value holds just that value"));
        }
        Ok(value)
    }

    /// Levels are those of `Op::level`; `not` sits at level 2, between `and` and the comparisons.
    fn binary(&mut self, level: u8) -> Result<Expr, Error> {
        let start = self.span().start;
        if level == 2 {
            if self.accept(Token::Key("not")) {
                let inner = self.nested(|p| p.binary(2))?;
                return Ok(Expr { kind: ExprKind::Not(Box::new(inner)), span: start..self.previous_end() });
            }
            return self.binary(3);
        }
        if level == 6 {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        let mut chain = 0;
        while let Some(op) = self.operator(level) {
            chain += 1;
            if chain > MAX_CHAIN {
                return Err(Error::new("too-complex", &self.span(), "this expression is too long").hint("split it with `let`"));
            }
            if chain > 1 && level == 3 {
                return Err(Error::new("chained-comparison", &self.span(), "only two values can be compared at a time")
                    .hint("join comparisons with `and`"));
            }
            self.advance();
            self.skip_lines();
            let right = self.binary(level + 1)?;
            let kind = ExprKind::Binary(op, Box::new(left), Box::new(right));
            left = Expr { kind, span: start..self.previous_end() };
        }
        Ok(left)
    }

    fn operator(&self, level: u8) -> Option<Op> {
        let (Token::Symbol(text) | Token::Key(text)) = self.peek() else { return None };
        Op::ALL.iter().find(|(symbol, op)| symbol == text && op.level() == level).map(|(_, op)| *op)
    }

    fn unary(&mut self) -> Result<Expr, Error> {
        let start = self.span().start;
        if self.accept(Token::Symbol("-")) {
            let inner = self.nested(Self::unary)?;
            return Ok(Expr { kind: ExprKind::Negate(Box::new(inner)), span: start..self.previous_end() });
        }
        let mut value = self.primary()?;
        let mut chain = 0;
        while matches!(self.peek(), Token::Symbol("[" | ".")) {
            chain += 1;
            if chain > MAX_CHAIN {
                return Err(Error::new("too-complex", &self.span(), "this expression is too long"));
            }
            let kind = if self.accept(Token::Symbol("[")) {
                let index = self.expr()?;
                self.expect("]", "after the index")?;
                ExprKind::Index(Box::new(value), Box::new(index))
            } else {
                self.advance();
                ExprKind::Field(Box::new(value), self.name("the field")?.0)
            };
            value = Expr { kind, span: start..self.previous_end() };
        }
        Ok(value)
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        let start = self.span();
        if self.accept(Token::Key("try")) {
            if *self.peek() == Token::Symbol("{") {
                let error = self.unexpected("expected a call after `try`");
                return Err(error.hint("there is no `catch`: write `call else problem { ... }` for each call that can fail"));
            }
            // Only as far as the call: in `try read()[0]` the item is one of what it gives.
            let call = self.nested(Self::primary)?;
            return Ok(Expr { kind: ExprKind::Try(Box::new(call)), span: start.start..self.previous_end() });
        }
        if matches!(self.peek(), Token::EndOfLine | Token::EndOfFile) {
            return Err(self.unexpected("expected a value"));
        }
        let kind = match self.advance() {
            Token::Int(n) => ExprKind::Int(n),
            Token::Float(n) => ExprKind::Float(n),
            Token::Key("true") => ExprKind::Bool(true),
            Token::Key("false") => ExprKind::Bool(false),
            Token::Text(pieces) => ExprKind::Text(self.text(pieces)?),
            Token::Name if self.accept(Token::Symbol("(")) => {
                ExprKind::Call(self.source[start.clone()].to_owned(), self.values(")", "after the arguments")?)
            }
            Token::Name => ExprKind::Name(self.source[start.clone()].to_owned()),
            Token::Symbol("(") => {
                let inner = self.expr()?;
                self.expect(")", "to match the `(`")?;
                return Ok(inner);
            }
            Token::Symbol("[") => self.list()?,
            unexpected => {
                self.at -= 1;
                let inner_if = unexpected == Token::Key("if");
                self.tokens[self.at].0 = unexpected;
                let error = self.unexpected("expected a value");
                return Err(if inner_if { error.hint("put the whole `if` in parentheses: `(if a { b } else { c })`") } else { error });
            }
        };
        Ok(Expr { kind, span: start.start..self.previous_end() })
    }

    fn list(&mut self) -> Result<ExprKind, Error> {
        if self.accept(Token::Symbol("]")) {
            return Ok(ExprKind::List(Vec::new()));
        }
        let first = self.expr()?;
        if self.accept(Token::Symbol(";")) {
            let count = self.expr()?;
            self.expect("]", "after the count")?;
            return Ok(ExprKind::Repeat(Box::new(first), Box::new(count)));
        }
        let mut items = vec![first];
        if self.accept(Token::Symbol(",")) {
            items.extend(self.values("]", "after the list")?);
        } else {
            self.expect("]", "after the list")?;
        }
        Ok(ExprKind::List(items))
    }

    /// Values separated by commas, up to and including `close`.
    fn values(&mut self, close: &'static str, why: &str) -> Result<Vec<Expr>, Error> {
        let mut values = Vec::new();
        while *self.peek() != Token::Symbol(close) {
            let start = self.span().start;
            let named = *self.peek() == Token::Name && self.tokens[self.at + 1].0 == Token::Symbol(":");
            values.push(if named {
                let (name, _) = self.name("the field")?;
                self.advance();
                let value = self.expr()?;
                Expr { kind: ExprKind::Named(name, Box::new(value)), span: start..self.previous_end() }
            } else if self.accept(Token::Key("var")) {
                let place = self.expr()?;
                Expr { kind: ExprKind::Var(Box::new(place)), span: start..self.previous_end() }
            } else {
                self.expr()?
            });
            if !self.accept(Token::Symbol(",")) {
                break;
            }
        }
        self.expect(close, why)?;
        Ok(values)
    }

    fn text(&self, pieces: Vec<Piece>) -> Result<Vec<TextPart>, Error> {
        let part = |piece| match piece {
            Piece::Plain(text) => Ok(TextPart::Plain(text)),
            Piece::Code(range) => {
                let tokens = lex(self.source, range)?;
                let mut inner = Parser { source: self.source, tokens, at: 0, nesting: self.nesting, structs: self.structs };
                let value = inner.expr()?;
                match inner.peek() {
                    Token::EndOfFile => Ok(TextPart::Value(value)),
                    _ => Err(inner.unexpected("expected `}` after the value")),
                }
            }
        };
        pieces.into_iter().map(part).collect()
    }
}
