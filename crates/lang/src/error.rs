use crate::topics::topic;
use std::ops::Range;

/// A mistake in the source, with the place it happened.
#[derive(Debug)]
pub struct Error {
    /// The name of one of the `TOPICS`.
    pub code: &'static str,
    pub message: String,
    hint: Option<String>,
    pub span: Range<usize>,
    // Checker errors come in batches. Index the source once before rendering.
    pub(crate) line: Option<u32>,
}

impl Error {
    pub(crate) fn new(code: &'static str, span: &Range<usize>, message: impl Into<String>) -> Self {
        Error { code, message: message.into(), hint: None, span: span.clone(), line: None }
    }

    /// Something that only went wrong because of a mistake already reported.
    pub(crate) fn echo() -> Self {
        Error::new("", &(0..0), "")
    }

    pub(crate) fn is_echo(&self) -> bool {
        self.code.is_empty()
    }

    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// What to do about it.
    pub fn help(&self) -> &str {
        self.hint.as_deref().unwrap_or(topic(self.code).tip)
    }

    /// The message as shown in a terminal: place, source line, and a marker under the mistake.
    pub fn render(&self, file: &str, source: &str) -> String {
        let place = Place::of(&self.span, source, self.line);
        let line = place.line;
        let gap = " ".repeat(line.to_string().len());
        let before = &source[place.line_start..self.span.start];
        let indent: String =
            before.chars().filter(|c| !is_zero_width(*c)).map(|c| if c == '\t' { '\t' } else { ' ' }).collect();
        let marked = &source[self.span.start..self.span.end.min(place.line_end).max(self.span.start)];
        let marker = "^".repeat(marked.chars().filter(|c| !is_zero_width(*c)).count().max(1));
        format!(
            "error[{code}]: {message}\n{gap}--> {file}:{line}:{column}\n{gap} |\n{line} | {text}\n{gap} | {indent}{marker}\n\
             {gap} = help: {help}\n{gap} = learn: tuktuk explain {code}\n",
            code = self.code,
            message = self.message,
            column = place.column,
            text = place.text,
            help = self.help(),
        )
    }

    /// Everything a tool or an AI needs to understand and fix the mistake, as a JSON object.
    pub fn to_json(&self, file: &str, source: &str) -> String {
        let place = Place::of(&self.span, source, self.line);
        let topic = topic(self.code);
        let texts = [
            ("code", self.code),
            ("message", &self.message),
            ("help", self.help()),
            ("file", file),
            ("source", place.text),
            ("why", topic.why),
            ("wrong", topic.wrong),
            ("right", topic.right),
        ];
        let texts = texts.map(|(key, value)| format!("\"{key}\": {}", json_text(value)));
        format!("{{{}, \"line\": {}, \"column\": {}}}", texts.join(", "), place.line, place.column)
    }
}

/// Where a mistake is, as people count: lines and columns start at 1.
struct Place<'a> {
    line: u32,
    column: usize,
    line_start: usize,
    line_end: usize,
    text: &'a str,
}

impl<'a> Place<'a> {
    fn of(span: &Range<usize>, source: &'a str, line: Option<u32>) -> Self {
        let line_start = source[..span.start].rfind('\n').map_or(0, |i| i + 1);
        let line_end = source[span.start..].find('\n').map_or(source.len(), |i| span.start + i);
        Place {
            line: line.unwrap_or_else(|| source[..span.start].matches('\n').count() as u32 + 1),
            column: source[line_start..span.start].chars().count() + 1,
            line_start,
            line_end,
            text: source[line_start..line_end].trim_end(),
        }
    }
}

/// `text` in quotes, with everything special escaped.
pub fn json_text(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            c if c < ' ' => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Where the lines of a source begin, to find the line of any place without reading it again.
pub(crate) struct Lines(Vec<usize>);

impl Lines {
    pub(crate) fn of(source: &str) -> Self {
        Lines(source.match_indices('\n').map(|(at, _)| at).collect())
    }

    pub(crate) fn line(&self, at: usize) -> u32 {
        self.0.partition_point(|end| *end < at) as u32 + 1
    }
}

/// Thai vowels and tone marks that sit above or below a letter take no column of their own.
fn is_zero_width(c: char) -> bool {
    matches!(c, '\u{feff}' | '\u{0e31}' | '\u{0e34}'..='\u{0e3a}' | '\u{0e47}'..='\u{0e4e}')
}
