use crate::error::Error;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Int(i64),
    Float(f64),
    Text(Vec<Piece>),
    // The token span already points at the spelling in the original source.
    Name,
    Key(&'static str),
    Symbol(&'static str),
    EndOfLine,
    EndOfFile,
}

/// Part of a text literal: plain characters, or the place of the code inside `{ }`.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Plain(String),
    Code(Range<usize>),
}

const KEYS: [&str; 20] = [
    "and", "break", "const", "continue", "else", "false", "fn", "for", "if", "in", "let", "not", "or", "return",
    "reverse", "struct", "true", "try", "var", "while",
];

/// Longer symbols come first so that `<=` is not read as `<` and `=`.
const SYMBOLS: [&str; 28] = [
    "->", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "..", "<", ">", "+", "-", "*", "/", "%", "=", "(", ")", "[",
    "]", "{", "}", ",", ":", ";", ".",
];

pub fn lex(source: &str, range: Range<usize>) -> Result<Vec<(Token, Range<usize>)>, Error> {
    let mut lexer = Lexer { source, at: range.start, end: range.end };
    let mut tokens = Vec::new();
    // Line breaks inside ( ) and [ ] don't end anything.
    let mut open = 0usize;
    loop {
        lexer.skip_spaces();
        let start = lexer.at;
        let token = lexer.next()?;
        match token {
            Token::Symbol("(" | "[") => open += 1,
            Token::Symbol(")" | "]") => open = open.saturating_sub(1),
            Token::EndOfLine if open > 0 => continue,
            _ => {}
        }
        let done = token == Token::EndOfFile;
        tokens.push((token, start..lexer.at));
        if done {
            return Ok(tokens);
        }
    }
}

struct Lexer<'a> {
    source: &'a str,
    at: usize,
    end: usize,
}

impl Lexer<'_> {
    fn rest(&self) -> &str {
        &self.source[self.at..self.end]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> &str {
        let start = self.at;
        while let Some(c) = self.peek().filter(|c| keep(*c)) {
            self.at += c.len_utf8();
        }
        &self.source[start..self.at]
    }

    fn skip_spaces(&mut self) {
        self.take_while(|c| matches!(c, ' ' | '\t' | '\r' | '\u{feff}'));
        if self.peek() == Some('#') {
            self.take_while(|c| c != '\n');
        }
    }

    fn next(&mut self) -> Result<Token, Error> {
        let start = self.at;
        let Some(c) = self.peek() else { return Ok(Token::EndOfFile) };
        if c == '\n' {
            self.at += 1;
            return Ok(Token::EndOfLine);
        }
        if c == '"' {
            return self.text();
        }
        if c.is_ascii_digit() {
            return self.number();
        }
        if starts_name(c) {
            let name = self.take_while(|c| starts_name(c) || c.is_numeric());
            return Ok(match KEYS.iter().find(|k| **k == name) {
                Some(key) => Token::Key(key),
                None => Token::Name,
            });
        }
        if let Some(symbol) = SYMBOLS.iter().find(|s| self.rest().starts_with(**s)) {
            self.at += symbol.len();
            return Ok(Token::Symbol(symbol));
        }
        self.at += c.len_utf8();
        let error = Error::new("unknown-symbol", &(start..self.at), format!("`{c}` isn't part of the language"));
        Err(match c {
            '&' => error.hint("use `and`"),
            '|' => error.hint("use `or`"),
            '!' => error.hint("use `not`"),
            '?' => error.hint("choose between two values with `if a { b } else { c }`"),
            '\'' => error.hint("text uses double quotes: \"like this\""),
            _ => error,
        })
    }

    fn number(&mut self) -> Result<Token, Error> {
        let start = self.at;
        let digits = |c: char| c.is_ascii_digit() || c == '_';
        self.take_while(digits);
        let mut float = false;
        let mut after = self.rest().chars();
        if after.next() == Some('.') && after.next().is_some_and(|c| c.is_ascii_digit()) {
            float = true;
            self.at += 1;
            self.take_while(digits);
        }
        if let Some(exponent) = self.rest().strip_prefix(['e', 'E']) {
            let unsigned = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            if unsigned.starts_with(|c: char| c.is_ascii_digit()) {
                float = true;
                self.at = self.end - unsigned.len();
                self.take_while(digits);
            }
        }
        let span = start..self.at;
        if self.peek().is_some_and(starts_name) {
            return Err(Error::new("bad-name", &span, "a name can't start with a digit"));
        }
        let raw = &self.source[span.clone()];
        let cleaned;
        let text = if raw.contains('_') {
            cleaned = raw.replace('_', "");
            &cleaned
        } else {
            raw
        };
        if float {
            let value: f64 = text.parse().expect("checked above");
            if value.is_infinite() {
                let error = Error::new("number-too-big", &span, "this number is too big for a float");
                return Err(error.hint("the biggest float is about 1.8e308"));
            }
            Ok(Token::Float(value))
        } else {
            text.parse().map(Token::Int).map_err(|_| Error::new("number-too-big", &span, "this number is too big for an int"))
        }
    }

    fn text(&mut self) -> Result<Token, Error> {
        let start = self.at;
        self.at += 1;
        let mut pieces = Vec::new();
        let mut plain = String::new();
        loop {
            let at = self.at;
            let c = match self.peek() {
                Some(c) if c != '\n' => c,
                _ => return Err(Error::new("text-not-closed", &(start..self.at), "this text is never closed").hint("add a `\"`")),
            };
            self.at += c.len_utf8();
            match c {
                '"' => break,
                '\\' => {
                    let escaped = self.peek().unwrap_or('\n');
                    plain.push(match escaped {
                        'n' => '\n',
                        't' => '\t',
                        '"' | '\\' | '{' | '}' => escaped,
                        _ => {
                            let error = Error::new("bad-text", &(at..self.at), "`\\` must be followed by n, t, \", \\, { or }");
                            return Err(error.hint("write `\\\\` for a single backslash"));
                        }
                    });
                    self.at += 1;
                }
                '{' => {
                    let code = self.at;
                    // shortcut: no text literals inside { }, lift when maps with text keys arrive
                    self.take_while(|c| !matches!(c, '}' | '{' | '"' | '#' | '\n'));
                    if self.peek() != Some('}') {
                        let error = Error::new("bad-text", &(at..self.at), "this `{` needs a simple value and a `}`");
                        return Err(error.hint("write `\\{` for a plain brace"));
                    }
                    pieces.push(Piece::Plain(std::mem::take(&mut plain)));
                    pieces.push(Piece::Code(code..self.at));
                    self.at += 1;
                }
                _ => plain.push(c),
            }
        }
        pieces.push(Piece::Plain(plain));
        pieces.retain(|p| *p != Piece::Plain(String::new()));
        Ok(Token::Text(pieces))
    }
}

/// Letters of any language. Thai vowels and tone marks count as letters too.
fn starts_name(c: char) -> bool {
    c == '_' || c.is_alphabetic() || matches!(c, '\u{0e01}'..='\u{0e3a}' | '\u{0e40}'..='\u{0e4e}')
}
