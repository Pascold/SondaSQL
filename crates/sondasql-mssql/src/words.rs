//! The tokens of a statement without space and comments, for reading
//! definitions.

use sondasql_core::sql::tokens::{tokenize_with, TokenKind};
use sondasql_core::sql::SqlSyntax;

pub(crate) struct Words<'a> {
    pub text: &'a str,
    list: Vec<(usize, usize, TokenKind)>,
}

impl<'a> Words<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        let list = tokenize_with(text, SqlSyntax::TSql)
            .into_iter()
            .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
            .map(|t| (t.start, t.end, t.kind))
            .collect();
        Self { text, list }
    }

    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }

    pub(crate) fn text(&self, k: usize) -> &'a str {
        self.list.get(k).map_or("", |(s, e, _)| &self.text[*s..*e])
    }

    pub(crate) fn is(&self, k: usize, word: &str) -> bool {
        self.text(k).eq_ignore_ascii_case(word)
    }

    pub(crate) fn any(&self, k: usize, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(k, w))
    }

    pub(crate) fn kind(&self, k: usize) -> Option<TokenKind> {
        self.list.get(k).map(|t| t.2)
    }

    /// Where token `k` starts, or the end of the text.
    pub(crate) fn start(&self, k: usize) -> usize {
        self.list.get(k).map_or(self.text.len(), |t| t.0)
    }

    pub(crate) fn end(&self, k: usize) -> usize {
        self.list.get(k).map_or(self.text.len(), |t| t.1)
    }

    /// The text of the tokens `from..to`.
    pub(crate) fn span(&self, from: usize, to: usize) -> &'a str {
        if from >= to || from >= self.len() {
            return "";
        }
        &self.text[self.start(from)..self.end((to - 1).min(self.len() - 1))]
    }

    /// The index after the parenthesis that closes the one at `open`.
    pub(crate) fn close(&self, open: usize) -> usize {
        let mut depth = 0usize;
        for k in open..self.len() {
            match self.text(k) {
                "(" => depth += 1,
                ")" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return k + 1;
                    }
                }
                _ => {}
            }
        }
        self.len()
    }

    /// What commas divide in `from..to`.
    pub(crate) fn items(&self, from: usize, to: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let (mut start, mut k) = (from, from);
        while k < to {
            match self.text(k) {
                "(" => {
                    k = self.close(k);
                    continue;
                }
                "," => {
                    out.push((start, k));
                    start = k + 1;
                }
                _ => {}
            }
            k += 1;
        }
        if start < to {
            out.push((start, to));
        }
        out
    }

    /// The index after a dotted name at `k`, and its last two parts.
    pub(crate) fn name(&self, mut k: usize) -> (usize, Option<String>, String) {
        let mut parts = vec![unquote(self.text(k))];
        while self.text(k + 1) == "." {
            k += 2;
            parts.push(unquote(self.text(k)));
        }
        let name = parts.pop().unwrap_or_default();
        (k + 1, parts.pop(), name)
    }

    /// The names in the parentheses at `open`.
    pub(crate) fn names(&self, open: usize) -> (usize, Vec<String>) {
        let end = self.close(open);
        let names = self
            .items(open + 1, end.saturating_sub(1))
            .into_iter()
            .map(|(s, _)| unquote(self.text(s)))
            .collect();
        (end, names)
    }
}

/// A name without its brackets or quotes.
pub(crate) fn unquote(word: &str) -> String {
    for (open, close) in [('[', ']'), ('"', '"')] {
        if let Some(inner) = word.strip_prefix(open).and_then(|w| w.strip_suffix(close)) {
            return inner.replace(&format!("{close}{close}"), &close.to_string());
        }
    }
    word.to_owned()
}

/// The text of a literal, also one of several parts put together, as
/// [`crate::sql::text_literal`] writes it; `None` for any other expression.
pub(crate) fn string_value(text: &str) -> Option<String> {
    let words = Words::new(text);
    let simple = |k: usize| {
        let word = words.text(k);
        let quoted = word.strip_prefix(['N', 'n']).unwrap_or(word);
        (words.kind(k) == Some(TokenKind::String) && quoted.len() >= 2).then(|| {
            quoted
                .get(1..quoted.len() - 1)
                .unwrap_or_default()
                .replace("''", "'")
        })
    };
    if words.len() == 1 {
        return simple(0);
    }
    if !(words.is(0, "(") && words.is(1, "CAST") && words.text(3) == "N''") {
        return None;
    }
    Some((4..words.len()).filter_map(simple).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_read_back() {
        for text in ["it's", "a\\\nb", "", "N'x'", "]["] {
            let literal = crate::sql::text_literal(text);
            assert_eq!(string_value(&literal).as_deref(), Some(text));
        }
        assert_eq!(string_value("(1)"), None);
        assert_eq!(string_value("getdate()"), None);
    }

    #[test]
    fn names_of_several_parts() {
        let words = Words::new("[a]]b] . dbo.[t] x");
        assert_eq!(words.name(0), (5, Some("dbo".into()), "t".into()));
        assert_eq!(unquote("[a]]b]"), "a]b");
    }
}
