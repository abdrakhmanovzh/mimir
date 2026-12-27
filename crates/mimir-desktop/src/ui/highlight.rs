use std::ops::Range;

use rune::Color;

use super::theme::Syntax;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Keyword,
    Value,
    String,
    Comment,
}

impl Token {
    #[must_use]
    pub const fn color(self, syntax: &Syntax) -> Color {
        match self {
            Self::Keyword => syntax.keyword,
            Self::Value => syntax.value,
            Self::String => syntax.string,
            Self::Comment => syntax.comment,
        }
    }
}

const KEYWORDS: &[&str] = &[
    "abstract",
    "and",
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "def",
    "default",
    "defer",
    "do",
    "elif",
    "else",
    "end",
    "enum",
    "except",
    "export",
    "extends",
    "finally",
    "fn",
    "for",
    "from",
    "func",
    "function",
    "go",
    "if",
    "impl",
    "import",
    "in",
    "interface",
    "is",
    "lambda",
    "let",
    "local",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "new",
    "not",
    "or",
    "package",
    "pass",
    "private",
    "pub",
    "public",
    "raise",
    "ref",
    "return",
    "select",
    "self",
    "static",
    "struct",
    "super",
    "switch",
    "then",
    "this",
    "throw",
    "trait",
    "try",
    "type",
    "unsafe",
    "use",
    "var",
    "where",
    "while",
    "with",
    "yield",
    "SELECT",
    "FROM",
    "WHERE",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "JOIN",
    "ON",
    "ORDER",
    "GROUP",
    "BY",
    "LIMIT",
    "AND",
    "OR",
    "NOT",
    "AS",
];

const VALUES: &[&str] = &[
    "bool",
    "char",
    "f32",
    "f64",
    "false",
    "False",
    "float",
    "i128",
    "i16",
    "i32",
    "i64",
    "i8",
    "int",
    "isize",
    "nil",
    "None",
    "null",
    "NULL",
    "str",
    "string",
    "true",
    "True",
    "u128",
    "u16",
    "u32",
    "u64",
    "u8",
    "undefined",
    "usize",
    "void",
];

fn is_word(letter: char) -> bool {
    letter.is_alphanumeric() || letter == '_'
}

fn is_comment(rest: &str) -> bool {
    rest.starts_with("//")
        || rest.starts_with("/*")
        || rest.starts_with("-- ")
        || rest.starts_with("# ")
        || rest.starts_with("#!")
}

fn string_end(rest: &str, quote: char) -> Option<usize> {
    let mut is_escaped = false;
    for (at, letter) in rest.char_indices().skip(1) {
        if is_escaped {
            is_escaped = false;
        } else if letter == '\\' {
            is_escaped = true;
        } else if letter == quote {
            return Some(at + letter.len_utf8());
        }
    }
    None
}

#[must_use]
pub fn tokens(line: &str) -> Vec<(Range<usize>, Token)> {
    let mut found = Vec::new();
    let mut before = ' ';
    let mut at = 0;
    while let Some(letter) = line[at..].chars().next() {
        let rest = &line[at..];
        if is_comment(rest) && !is_word(before) && before != ':' {
            found.push((at..line.len(), Token::Comment));
            break;
        }
        let is_lifetime = letter == '\'' && matches!(before, '&' | '<');
        if matches!(letter, '"' | '\'' | '`')
            && !is_lifetime
            && !is_word(before)
            && let Some(length) = string_end(rest, letter)
        {
            found.push((at..at + length, Token::String));
            at += length;
            before = letter;
            continue;
        }
        if is_word(letter) {
            let length = rest.find(|next| !is_word(next)).unwrap_or(rest.len());
            let word = &rest[..length];
            let token = if letter.is_ascii_digit() || VALUES.contains(&word) {
                Some(Token::Value)
            } else {
                KEYWORDS
                    .contains(&word)
                    .then_some(Token::Keyword)
                    .filter(|_| before != '.')
            };
            found.extend(token.map(|token| (at..at + length, token)));
            before = word.chars().next_back().unwrap_or(letter);
            at += length;
            continue;
        }
        before = letter;
        at += letter.len_utf8();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{Token, tokens};

    #[test]
    fn code_is_split_into_words_strings_and_comments_without_mistaking_urls_or_lifetimes() {
        let cases: [(&str, &[(&str, Token)]); 7] = [
            (
                "    mut attempts: u32, // tries",
                &[
                    ("mut", Token::Keyword),
                    ("u32", Token::Value),
                    ("// tries", Token::Comment),
                ],
            ),
            (
                r#"let s = "a \" // b";"#,
                &[("let", Token::Keyword), (r#""a \" // b""#, Token::String)],
            ),
            (
                "fn f<'a>(x: &'a str) -> 'b'",
                &[
                    ("fn", Token::Keyword),
                    ("str", Token::Value),
                    ("'b'", Token::String),
                ],
            ),
            ("curl https://example.org/x", &[]),
            ("it's kept — naïve", &[]),
            ("#[derive(Debug)] item.match", &[]),
            ("# été", &[("# été", Token::Comment)]),
        ];
        for (line, expected) in cases {
            let found: Vec<_> = tokens(line)
                .into_iter()
                .map(|(range, token)| (&line[range], token))
                .collect();
            assert_eq!(found, expected, "{line}");
        }
    }
}
