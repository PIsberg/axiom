//! Blanking comments and string literals, by the rules of the language read.
//!
//! Every parser decides what is a declaration, and every edge what is a call,
//! from the text this returns. One reader used to serve all languages: `//` and
//! `/* */` opened a comment, a double quote a string, and nothing else did. A
//! quote it misread turned the rest of the file inside out, so one `/"/g` in
//! JavaScript, one raw string in Rust or Go, or one template literal hid every
//! declaration below it, and Python's `a // helper()` lost a call.

#[derive(Clone, Copy, PartialEq)]
enum Language {
    C,
    Go,
    Java,
    Kotlin,
    Python,
    Rust,
    Scala,
    Script,
}

/// What inside a string literal is code.
#[derive(Clone, Copy, PartialEq)]
enum Holes {
    None,
    /// `${expression}`
    Dollar,
    /// `{expression}`, with `{{` standing for a brace
    Brace,
}

/// How a string literal ends and what may be in it.
struct Literal<'a> {
    close: &'a str,
    /// A backslash takes the next character with it.
    escapes: bool,
    one_line: bool,
    holes: Holes,
}

struct Stripper {
    chars: Vec<char>,
    at: usize,
    out: String,
    /// The last character that was not blank, with `"` for a string.
    last: Option<char>,
    /// For each open parenthesis in a script, whether it holds the condition of
    /// an `if` or a loop, and whether the last one closed did.
    conditions: Vec<bool>,
    after_condition: bool,
    /// How many holes the code being read is inside of.
    depth: usize,
    /// Whether only the comments go.
    keeps_strings: bool,
    language: Language,
}

/// Stands before the end of a line in a string that is kept.
const IN_A_STRING: char = '\0';

/// Deeper than anybody nests strings in strings, and well inside the stack.
const DEEPEST_HOLE: usize = 32;

/// `content` with its comments and string literals blanked, and every line
/// still on its own line. Code inside a string, `${helper()}` in a template,
/// is kept. `ext` is the file's extension.
pub(crate) fn strip(content: &str, ext: &str) -> String {
    read(content, ext, false)
}

/// `content` with its comments blanked and its strings as they are, but for a mark at the end of
/// each line that ends inside of one.
pub(crate) fn without_comments(content: &str, ext: &str) -> String {
    read(content, ext, true)
}

fn read(content: &str, ext: &str, keeps_strings: bool) -> String {
    let language = match ext {
        "go" => Language::Go,
        "java" => Language::Java,
        "kt" | "kts" => Language::Kotlin,
        "scala" | "sc" => Language::Scala,
        "py" => Language::Python,
        "rs" => Language::Rust,
        "ts" | "js" | "tsx" | "jsx" | "mjs" | "cjs" => Language::Script,
        _ => Language::C,
    };
    let mut stripper = Stripper {
        chars: content.chars().collect(),
        at: 0,
        out: String::with_capacity(content.len()),
        last: None,
        conditions: Vec::new(),
        after_condition: false,
        depth: 0,
        keeps_strings,
        language,
    };
    stripper.code(None);
    stripper.out
}

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Stripper {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn sees(&self, text: &str) -> bool {
        text.chars()
            .enumerate()
            .all(|(i, c)| self.peek(i) == Some(c))
    }

    fn before(&self, back: usize) -> Option<char> {
        self.at.checked_sub(back).map(|i| self.chars[i])
    }

    /// Step over `count` characters of a comment, leaving only their line breaks.
    fn blank(&mut self, count: usize) {
        self.pass(count, false);
    }

    /// The same for those of a string, which can be wanted.
    fn blank_string(&mut self, count: usize) {
        self.pass(count, self.keeps_strings);
    }

    fn pass(&mut self, count: usize, is_kept: bool) {
        for _ in 0..count {
            let Some(c) = self.peek(0) else { return };
            match c {
                // An empty line of a string is not one of the code. How a line ends is up to git.
                '\n' if is_kept => self.out.extend([IN_A_STRING, '\n']),
                '\r' if is_kept && self.peek(1) == Some('\n') => {}
                c if c == '\n' || is_kept => self.out.push(c),
                _ => self.out.push(' '),
            }
            self.at += 1;
        }
    }

    /// Read code to the end, or, in a hole of the string `within`, to the brace
    /// that closes the hole.
    fn code(&mut self, within: Option<&Literal>) {
        let mut depth = 0usize;
        while let Some(c) = self.peek(0) {
            if let Some(literal) = within {
                match c {
                    '{' | '(' | '[' => depth += 1,
                    '}' if depth == 0 => return,
                    '}' | ')' | ']' => depth = depth.saturating_sub(1),
                    // What follows the expression in an f-string is a format,
                    // in which a `#` is not a comment.
                    ':' if depth == 0 && literal.holes == Holes::Brace => {
                        return self.format(literal);
                    }
                    // Unfinished: a hole does not outlive its string.
                    '\n' if literal.one_line => return,
                    _ => {}
                }
            }
            if self.comment() || self.string() || self.regex() {
                continue;
            }
            if self.language == Language::Script {
                match c {
                    '(' => {
                        let condition = matches!(self.word(), "if" | "while" | "for" | "with");
                        self.conditions.push(condition);
                    }
                    ')' => self.after_condition = self.conditions.pop().unwrap_or(false),
                    _ => {}
                }
            }
            self.out.push(c);
            self.at += 1;
            if !c.is_whitespace() {
                self.last = Some(c);
            }
        }
    }

    /// The word the code read so far ends in, if it ends in one.
    fn word(&self) -> &str {
        if !self.last.is_some_and(in_name) {
            return "";
        }
        let code = self.out.trim_end();
        let start = code.char_indices().rev().find(|(_, c)| !in_name(*c));
        &code[start.map_or(0, |(i, c)| i + c.len_utf8())..]
    }

    /// The format after a `:` in an f-string's hole, up to the hole's end. It
    /// may have holes of its own.
    fn format(&mut self, literal: &Literal) {
        while let Some(c) = self.peek(0) {
            match c {
                '}' => return,
                '\n' if literal.one_line => return,
                _ if self.sees(literal.close) => return,
                '{' => self.hole(1, literal),
                _ => self.blank_string(1),
            }
        }
    }

    fn comment(&mut self) -> bool {
        let line = if self.language == Language::Python {
            "#"
        } else {
            "//"
        };
        if self.sees(line) {
            while self.peek(0).is_some_and(|c| c != '\n') {
                self.at += 1;
            }
            return true;
        }
        if self.language == Language::Python
            || !self.sees("/*")
            || !self.closes(2, "*/", false, false)
        {
            return false;
        }
        let nests = matches!(
            self.language,
            Language::Rust | Language::Kotlin | Language::Scala
        );
        let mut depth = 0usize;
        while self.peek(0).is_some() {
            if self.sees("/*") && (nests || depth == 0) {
                depth += 1;
                self.blank(2);
            } else if self.sees("*/") {
                depth -= 1;
                self.blank(2);
                if depth == 0 {
                    break;
                }
            } else {
                self.blank(1);
            }
        }
        true
    }

    fn string(&mut self) -> bool {
        let Some(quote) = self.peek(0) else {
            return false;
        };
        let raw = Literal {
            close: "",
            escapes: false,
            one_line: false,
            holes: Holes::None,
        };
        let line = |close, holes| Literal {
            close,
            escapes: true,
            one_line: true,
            holes,
        };
        match (self.language, quote) {
            (Language::Rust, 'r') if self.starts_a_prefix("bc") => {
                let hashes = (1..).take_while(|i| self.peek(*i) == Some('#')).count();
                if self.peek(hashes + 1) != Some('"') {
                    return false;
                }
                let close = format!("\"{}", "#".repeat(hashes));
                self.literal(
                    hashes + 2,
                    &Literal {
                        close: &close,
                        ..raw
                    },
                )
            }
            (Language::Rust, '"') => self.literal(
                1,
                &Literal {
                    close: "\"",
                    escapes: true,
                    ..raw
                },
            ),
            (Language::C, 'R') if self.sees("R\"") && self.starts_a_prefix("8uUL") => {
                let name: String = self.chars[self.at + 2..]
                    .iter()
                    .take(17)
                    .take_while(|c| **c != '(')
                    .collect();
                let open = name.chars().count() + 3;
                if self.peek(open - 1) != Some('(') {
                    return false;
                }
                let close = format!("){name}\"");
                self.literal(
                    open,
                    &Literal {
                        close: &close,
                        ..raw
                    },
                )
            }
            (Language::Go, '`') => self.literal(1, &Literal { close: "`", ..raw }),
            (Language::Script, '`') => self.literal(
                1,
                &Literal {
                    close: "`",
                    escapes: true,
                    holes: Holes::Dollar,
                    ..raw
                },
            ),
            (Language::Script, '"') => self.literal(1, &line("\"", Holes::None)),
            (Language::Script, '\'') => self.literal(1, &line("'", Holes::None)),
            (Language::Python, '"' | '\'') => {
                let holes = if self.is_python_template() {
                    Holes::Brace
                } else {
                    Holes::None
                };
                let (one, three) = if quote == '"' {
                    ("\"", "\"\"\"")
                } else {
                    ("'", "'''")
                };
                if !self.sees(three) {
                    return self.literal(1, &line(one, holes));
                }
                self.literal(
                    3,
                    &Literal {
                        close: three,
                        escapes: true,
                        one_line: false,
                        holes,
                    },
                )
            }
            (Language::Java, '"') if self.sees("\"\"\"") => self.literal(
                3,
                &Literal {
                    close: "\"\"\"",
                    escapes: true,
                    ..raw
                },
            ),
            (Language::Kotlin | Language::Scala, '"') if self.sees("\"\"\"") => {
                let holes = Holes::Dollar;
                let close = "\"\"\"";
                self.literal(
                    3,
                    &Literal {
                        close,
                        holes,
                        ..raw
                    },
                );
                // The last three quotes of a run close it.
                while self.peek(0) == Some('"') {
                    self.blank_string(1);
                }
                true
            }
            (Language::Kotlin | Language::Scala, '"') => {
                self.literal(1, &line("\"", Holes::Dollar))
            }
            // A name between backticks can hold a quote or a bracket.
            (Language::Kotlin | Language::Scala, '`') => self.literal(
                1,
                &Literal {
                    escapes: false,
                    ..line("`", Holes::None)
                },
            ),
            (_, '"') => self.literal(1, &line("\"", Holes::None)),
            (_, '\'') => self.character(),
            _ => false,
        }
    }

    /// Whether the character here starts a word, or follows one of `prefixes`
    /// that does, as the `r` of `br"..."` does.
    fn starts_a_prefix(&self, prefixes: &str) -> bool {
        match self.before(1) {
            Some(c) if prefixes.contains(c) => !self.before(2).is_some_and(in_name),
            before => !before.is_some_and(in_name),
        }
    }

    /// Whether the quote here opens an f-string or a t-string.
    fn is_python_template(&self) -> bool {
        let prefix: Vec<char> = (1..)
            .map_while(|back| self.before(back))
            .take_while(|c| in_name(*c))
            .take(3)
            .collect();
        prefix.len() < 3 && prefix.iter().any(|c| "fFtT".contains(*c))
    }

    /// Blank a string whose opening is `open` characters long. One that never
    /// closes, or not on its line where it has to, is a quote in a text, a JSX
    /// one say, and opens nothing.
    fn literal(&mut self, open: usize, literal: &Literal) -> bool {
        if !self.closes(open, literal.close, literal.escapes, literal.one_line) {
            return false;
        }
        self.blank_string(open);
        while let Some(c) = self.peek(0) {
            if self.sees(literal.close) {
                self.blank_string(literal.close.chars().count());
                break;
            }
            match (literal.holes, c) {
                (_, '\\') if literal.escapes => self.blank_string(self.escaped(0)),
                (Holes::Brace, '{') if self.sees("{{") => self.blank_string(2),
                (Holes::Dollar, '$') if self.sees("${") => self.hole(2, literal),
                (Holes::Brace, '{') => self.hole(1, literal),
                (_, '\n') if literal.one_line => break,
                _ => self.blank_string(1),
            }
        }
        self.last = Some('"');
        true
    }

    fn hole(&mut self, open: usize, literal: &Literal) {
        self.blank_string(open);
        if self.depth == DEEPEST_HOLE {
            return;
        }
        self.depth += 1;
        self.code(Some(literal));
        self.depth -= 1;
        if self.peek(0) == Some('}') {
            self.blank_string(1);
        }
    }

    /// How many characters a backslash and what it escapes are. The end of a line can
    /// be two.
    fn escaped(&self, ahead: usize) -> usize {
        match (self.peek(ahead + 1), self.peek(ahead + 2)) {
            (Some('\r'), Some('\n')) => 3,
            _ => 2,
        }
    }

    /// Whether `close` comes after the `open` characters here, and on the same
    /// line where it has to.
    fn closes(&self, open: usize, close: &str, escapes: bool, one_line: bool) -> bool {
        let first = close.chars().next();
        let mut ahead = open;
        while let Some(c) = self.peek(ahead) {
            if escapes && c == '\\' {
                ahead += self.escaped(ahead);
                continue;
            }
            if one_line && c == '\n' {
                return false;
            }
            if Some(c) == first
                && close
                    .chars()
                    .enumerate()
                    .all(|(i, c)| self.peek(ahead + i) == Some(c))
            {
                return true;
            }
            ahead += 1;
        }
        false
    }

    /// A character literal, `'a'` or `'\n'`. A Rust lifetime opens with the same
    /// mark and never closes, and is left as the punctuation it is.
    fn character(&mut self) -> bool {
        // Up to the longest escape there is: '\u{10FFFF}'.
        let close = match self.peek(1) {
            Some('\\') => (3..12).find(|i| self.peek(*i) == Some('\'')),
            Some(c) if c != '\'' && c != '\n' => Some(2),
            _ => None,
        };
        let Some(close) = close.filter(|i| self.peek(*i) == Some('\'')) else {
            return false;
        };
        self.blank_string(close + 1);
        self.last = Some('"');
        true
    }

    /// A JavaScript regular expression, which may hold any quote. A slash opens
    /// one where a value is expected and divides where one has just ended.
    fn regex(&mut self) -> bool {
        if self.language != Language::Script || self.peek(0) != Some('/') {
            return false;
        }
        let expected = match self.last {
            None => true,
            Some('>') => self.out.trim_end().ends_with("=>"),
            Some(')') => self.after_condition,
            // A block ended, if this starts a line. An object is divided on its
            // own line.
            Some('}') => self.out.trim_end_matches([' ', '\t']).ends_with('\n'),
            Some(c) if in_name(c) => matches!(
                self.word(),
                "await"
                    | "case"
                    | "delete"
                    | "do"
                    | "else"
                    | "in"
                    | "instanceof"
                    | "new"
                    | "of"
                    | "return"
                    | "throw"
                    | "typeof"
                    | "void"
                    | "yield"
            ),
            Some(c) => "(,=:[!&|?{;+-*%^~".contains(c),
        };
        if !expected {
            return false;
        }
        let mut in_class = false;
        let mut ahead = 1;
        while let Some(c) = self.peek(ahead) {
            match c {
                '\n' => return false,
                '\\' => ahead += 1,
                '[' => in_class = true,
                ']' => in_class = false,
                '/' if !in_class => {
                    self.blank_string(ahead + 1);
                    while self.peek(0).is_some_and(in_name) {
                        self.blank_string(1);
                    }
                    self.last = Some('"');
                    return true;
                }
                _ => {}
            }
            ahead += 1;
        }
        false
    }
}
