//! The syntax tree, exactly as written. Nothing here has been checked yet.

use std::fmt;
use std::ops::Range;

pub type Span = Range<usize>;

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Int,
    Float,
    Bool,
    Text,
    List(Box<Type>),
    /// Named by a `struct` somewhere in the file.
    Struct(String),
    /// What a function without `->` gives back.
    Nothing,
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Type::Int => f.write_str("int"),
            Type::Float => f.write_str("float"),
            Type::Bool => f.write_str("bool"),
            Type::Text => f.write_str("text"),
            Type::List(item) => write!(f, "[{item}]"),
            Type::Struct(name) => f.write_str(name),
            Type::Nothing => f.write_str("nothing"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    And,
    Or,
}

impl Op {
    pub const ALL: [(&str, Op); 13] = [
        ("+", Op::Add),
        ("-", Op::Sub),
        ("*", Op::Mul),
        ("/", Op::Div),
        ("%", Op::Rem),
        ("==", Op::Equal),
        ("!=", Op::NotEqual),
        ("<", Op::Less),
        ("<=", Op::LessEqual),
        (">", Op::Greater),
        (">=", Op::GreaterEqual),
        ("and", Op::And),
        ("or", Op::Or),
    ];

    pub fn symbol(self) -> &'static str {
        Op::ALL.iter().find(|(_, op)| *op == self).expect("every Op is listed").0
    }

    /// How tightly it binds: 0 is the loosest.
    pub fn level(self) -> u8 {
        match self {
            Op::Or => 0,
            Op::And => 1,
            Op::Equal | Op::NotEqual | Op::Less | Op::LessEqual | Op::Greater | Op::GreaterEqual => 3,
            Op::Add | Op::Sub => 4,
            Op::Mul | Op::Div | Op::Rem => 5,
        }
    }
}

pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(Vec<TextPart>),
    Name(String),
    Negate(Box<Expr>),
    Not(Box<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    /// `value.field`
    Field(Box<Expr>, String),
    /// `field: value`, only among the values of a call.
    Named(String, Box<Expr>),
    /// `var place`, only among the values of a call: the function may change it.
    Var(Box<Expr>),
    List(Vec<Expr>),
    /// `[value; count]`
    Repeat(Box<Expr>, Box<Expr>),
    /// `if condition { value } else { value }`
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    /// `try call`: when it fails, so does the function around it.
    Try(Box<Expr>),
    /// `call else value`: the value is for when the call fails.
    Else(Box<Expr>, Box<Expr>),
}

pub enum TextPart {
    Plain(String),
    Value(Expr),
}

pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

pub enum StmtKind {
    /// `let` or `var`; the span covers the name.
    Define { name: String, can_change: bool, ty: Option<Type>, value: Expr },
    /// `target = value`, or `target op= value`.
    Assign { target: Expr, op: Option<Op>, value: Expr },
    Expr(Expr),
    If { condition: Expr, then: Vec<Stmt>, otherwise: Vec<Stmt> },
    While { condition: Expr, body: Vec<Stmt> },
    /// `reverse` visits the same numbers, last one first.
    ForRange { name: String, from: Expr, to: Expr, step: Option<Expr>, reverse: bool, body: Vec<Stmt> },
    ForEach { name: String, list: Expr, body: Vec<Stmt> },
    Return(Option<Expr>),
    Break,
    Continue,
    /// `statement else name { ... }`: the block is for when the call that gives its value fails.
    Handled { stmt: Box<Stmt>, problem: Option<(String, Span)>, body: Vec<Stmt> },
}

pub struct Param {
    pub name: String,
    pub ty: Type,
    pub span: Span,
    /// Written with `var`: a change reaches the caller's value.
    pub can_change: bool,
}

pub struct Function {
    pub name: String,
    pub span: Span,
    pub params: Vec<Param>,
    pub returns: Type,
    /// Written with `or error`.
    pub fails: bool,
    pub body: Vec<Stmt>,
}

/// One value written out, visible everywhere in the file.
pub struct Const {
    pub name: String,
    pub span: Span,
    pub ty: Option<Type>,
    pub value: Expr,
}

/// `struct Name { field: type, ... }`
pub struct StructDef {
    pub name: String,
    pub span: Span,
    pub fields: Vec<Param>,
}

pub struct Program {
    pub structs: Vec<StructDef>,
    pub consts: Vec<Const>,
    pub functions: Vec<Function>,
    /// Statements outside any function, in order.
    pub main: Vec<Stmt>,
}
