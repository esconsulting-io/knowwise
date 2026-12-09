//! Analyzers.
//!
//! `en-v1` is the prose stemmer. `code-v1` keeps a whole identifier and its
//! parts, with no stemming. `path_v2` splits a repo path so the file stem
//! matches. All three are registered on every index.

use tantivy::tokenizer::{Token, TokenStream, Tokenizer};

#[derive(Clone, Debug)]
pub struct UnicodeWordTokenizer;

pub struct UnicodeWordStream<'a> {
    words: Vec<(usize, &'a str)>,
    index: usize,
    token: Token,
}

impl Tokenizer for UnicodeWordTokenizer {
    type TokenStream<'a> = UnicodeWordStream<'a>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        use unicode_segmentation::UnicodeSegmentation;
        let words = text
            .unicode_word_indices()
            .filter(|(_, w)| w.chars().any(|c| c.is_alphanumeric()))
            .collect();
        UnicodeWordStream {
            words,
            index: 0,
            token: Token::default(),
        }
    }
}

impl TokenStream for UnicodeWordStream<'_> {
    fn advance(&mut self) -> bool {
        if self.index >= self.words.len() {
            return false;
        }
        let (offset, word) = self.words[self.index];
        self.token.offset_from = offset;
        self.token.offset_to = offset + word.len();
        self.token.position = self.index;
        self.token.position_length = 1;
        self.token.text.clear();
        self.token.text.push_str(word);
        self.index += 1;
        true
    }

    fn token(&self) -> &Token {
        &self.token
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.token
    }
}

pub fn english_analyzer() -> tantivy::tokenizer::TextAnalyzer {
    use tantivy::tokenizer::{AsciiFoldingFilter, Language, LowerCaser, Stemmer, TextAnalyzer};
    TextAnalyzer::builder(UnicodeWordTokenizer)
        .filter(LowerCaser)
        .filter(AsciiFoldingFilter)
        .filter(Stemmer::new(Language::English))
        .build()
}

pub fn path_analyzer() -> tantivy::tokenizer::TextAnalyzer {
    tantivy::tokenizer::TextAnalyzer::builder(PathTokenizer).build()
}

pub fn code_analyzer() -> tantivy::tokenizer::TextAnalyzer {
    tantivy::tokenizer::TextAnalyzer::builder(CodeTokenizer).build()
}

pub fn register(index: &tantivy::Index) {
    index
        .tokenizers()
        .register(crate::TOKENIZER_ID, english_analyzer());
    index
        .tokenizers()
        .register(crate::CODE_TOKENIZER_ID, code_analyzer());
    index
        .tokenizers()
        .register(crate::PATH_TOKENIZER_ID, path_analyzer());
    // Kept so a test or a leftover reader can still name the 0.3.0 path analyzer.
    index.tokenizers().register(
        "path_v1",
        tantivy::tokenizer::TextAnalyzer::builder(UnicodeWordTokenizer)
            .filter(tantivy::tokenizer::LowerCaser)
            .filter(tantivy::tokenizer::AsciiFoldingFilter)
            .build(),
    );
}

#[allow(dead_code)]
pub fn analyze(index: &tantivy::Index, tokenizer: &str, text: &str) -> Vec<String> {
    let Some(mut analyzer) = index.tokenizers().get(tokenizer) else {
        return Vec::new();
    };
    let mut stream = analyzer.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        out.push(stream.token().text.clone());
    }
    out
}

pub fn english_terms(text: &str) -> Vec<String> {
    use tantivy::tokenizer::TokenStream;
    let mut analyzer = english_analyzer();
    let mut stream = analyzer.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        out.push(stream.token().text.clone());
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenRole {
    Whole,
    Part,
}

#[derive(Debug, Clone)]
pub struct CodeToken {
    pub text: String,
    pub role: TokenRole,
    pub offset_from: usize,
    pub offset_to: usize,
    pub position: usize,
}

/// One surface token from a query, with the terms each field should see.
#[derive(Debug, Clone)]
pub struct QueryClause {
    pub surface: String,
    pub body_terms: Vec<String>,
    pub code_whole: Vec<String>,
    pub code_parts: Vec<String>,
    pub path_terms: Vec<String>,
    pub phrase: Vec<String>,
    pub boost: f32,
    pub identifier: bool,
}

const COMMON: &[&str] = &[
    "the", "a", "an", "of", "to", "and", "or", "in", "is", "it", "for", "on", "with", "as", "by",
    "at", "from", "this", "that", "be", "are", "was", "were", "not", "but", "if", "then", "than",
    "so", "we", "you", "they", "can", "could", "should", "would", "when", "which", "what", "how",
];

/// Cap long issue text. Identifier-shaped terms stay, and they are boosted.
pub fn plan_query(text: &str) -> (Vec<QueryClause>, Vec<String>) {
    let runs = identifier_runs(text);
    let mut clauses = Vec::new();
    for (offset, surface) in runs {
        let ident = is_identifier(&surface);
        let tokens = tokens_of_run(&surface, offset, 0);
        let mut whole = Vec::new();
        let mut parts = Vec::new();
        for token in tokens {
            match token.role {
                TokenRole::Whole => whole.push(token.text),
                TokenRole::Part => parts.push(token.text),
            }
        }
        let phrase = if ident && parts.len() >= 2 {
            parts.clone()
        } else {
            Vec::new()
        };
        let body = english_terms(&surface);
        let path_terms = path_terms_of(&surface);
        if whole.is_empty() && parts.is_empty() && body.is_empty() && path_terms.is_empty() {
            continue;
        }
        clauses.push(QueryClause {
            surface,
            body_terms: body,
            code_whole: whole,
            code_parts: parts,
            path_terms,
            phrase,
            boost: if ident { 2.5 } else { 1.0 },
            identifier: ident,
        });
    }
    if clauses.len() > 48 {
        let mut idents: Vec<_> = clauses.iter().filter(|c| c.identifier).cloned().collect();
        let mut rest: Vec<_> = clauses.into_iter().filter(|c| !c.identifier).collect();
        rest.sort_by_key(|c| std::cmp::Reverse(c.surface.len()));
        idents.truncate(32);
        for clause in rest {
            if idents.len() >= 48 {
                break;
            }
            if COMMON.contains(&clause.surface.to_ascii_lowercase().as_str()) {
                continue;
            }
            idents.push(clause);
        }
        clauses = idents;
    } else if clauses.len() > 12 {
        for clause in &mut clauses {
            if !clause.identifier && COMMON.contains(&clause.surface.to_ascii_lowercase().as_str())
            {
                clause.boost = 0.25;
            }
        }
    }
    let mut highlight = Vec::new();
    for clause in &clauses {
        for term in clause
            .body_terms
            .iter()
            .chain(clause.code_whole.iter())
            .chain(clause.code_parts.iter())
        {
            if !highlight.contains(term) {
                highlight.push(term.clone());
            }
        }
    }
    (clauses, highlight)
}

fn is_identifier(surface: &str) -> bool {
    let has_joiner = surface
        .chars()
        .any(|c| matches!(c, '_' | '.' | ':' | '/' | '-'));
    let camel =
        surface.chars().any(|c| c.is_lowercase()) && surface.chars().any(|c| c.is_uppercase());
    has_joiner || camel
}

pub fn code_terms(text: &str) -> Vec<CodeToken> {
    let mut out = Vec::new();
    let mut position = 0usize;
    for (offset, surface) in identifier_runs(text) {
        let tokens = tokens_of_run(&surface, offset, position);
        if let Some(last) = tokens.iter().map(|t| t.position).max() {
            position = last + 1;
        }
        out.extend(tokens);
    }
    out
}

pub fn path_terms_of(text: &str) -> Vec<String> {
    code_terms_as_strings(&path_pieces(text))
}

fn code_terms_as_strings(tokens: &[CodeToken]) -> Vec<String> {
    let mut out = Vec::new();
    for token in tokens {
        if !out.contains(&token.text) {
            out.push(token.text.clone());
        }
    }
    out
}

fn identifier_runs(text: &str) -> Vec<(usize, String)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !is_ident_char(chars[i].1) {
            i += 1;
            continue;
        }
        let start = chars[i].0;
        let mut j = i + 1;
        while j < chars.len() {
            if is_ident_char(chars[j].1) {
                j += 1;
                continue;
            }
            if is_joiner(chars[j].1) && joiner_continues(&chars, j) {
                j += 1;
                continue;
            }
            break;
        }
        let end = if j < chars.len() {
            chars[j].0
        } else {
            text.len()
        };
        let surface = text[start..end].trim_matches(is_joiner).to_string();
        if !surface.is_empty() {
            out.push((start, surface));
        }
        i = j;
    }
    out
}

fn joiner_continues(chars: &[(usize, char)], j: usize) -> bool {
    let mut k = j;
    while k < chars.len() && is_joiner(chars[k].1) {
        k += 1;
    }
    k < chars.len() && is_ident_char(chars[k].1)
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_joiner(c: char) -> bool {
    matches!(c, '.' | ':' | '/' | '-')
}

fn tokens_of_run(surface: &str, offset: usize, position: usize) -> Vec<CodeToken> {
    let mut out = Vec::new();
    let end = offset + surface.len();
    for (n, suffix) in suffixes(surface).into_iter().enumerate() {
        out.push(CodeToken {
            text: suffix,
            role: TokenRole::Whole,
            offset_from: offset,
            offset_to: end,
            position: position + n.min(1),
        });
    }
    // The whole token sits at `position`. Suffixes share it. Parts follow,
    // so a phrase of the parts matches in order.
    let base = position;
    if let Some(first) = out.first_mut() {
        first.position = base;
    }
    for token in out.iter_mut().skip(1) {
        token.position = base;
    }
    let mut part_pos = base;
    for part in split_parts(surface) {
        if out
            .iter()
            .any(|t| t.role == TokenRole::Whole && t.text == part)
            && part_pos == base
        {
            // A one-piece identifier is already the whole token.
        }
        if out.iter().any(|t| t.text == part) {
            continue;
        }
        out.push(CodeToken {
            text: part,
            role: TokenRole::Part,
            offset_from: offset,
            offset_to: end,
            position: part_pos,
        });
        part_pos += 1;
    }
    out
}

fn suffixes(token: &str) -> Vec<String> {
    let lower = token.to_lowercase();
    let mut out = vec![lower.clone()];
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let sep = if bytes[i] == b'.' || bytes[i] == b'/' {
            1
        } else if bytes[i] == b':' && bytes.get(i + 1) == Some(&b':') {
            2
        } else {
            i += 1;
            continue;
        };
        let rest = lower[i + sep..].trim_matches(|c: char| is_joiner(c) || c == '_');
        if rest.chars().count() >= 3 && !out.iter().any(|s| s == rest) {
            out.push(rest.to_string());
        }
        i += sep;
    }
    out
}

fn split_parts(token: &str) -> Vec<String> {
    let mut raw = Vec::new();
    let mut buf = String::new();
    for ch in token.chars() {
        if is_joiner(ch) || ch == '_' || ch == ':' {
            if !buf.is_empty() {
                raw.push(std::mem::take(&mut buf));
            }
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        raw.push(buf);
    }
    let mut parts = Vec::new();
    for piece in raw {
        parts.extend(split_camel(&piece));
    }
    parts
        .into_iter()
        .map(|p| p.to_lowercase())
        .filter(|p| p.chars().count() > 2)
        .take(8)
        .collect()
}

fn split_camel(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut start = 0;
    for i in 1..chars.len() {
        let prev = chars[i - 1];
        let cur = chars[i];
        let next = chars.get(i + 1).copied();
        let boundary = (prev.is_lowercase() && cur.is_uppercase())
            || (prev.is_ascii_digit() != cur.is_ascii_digit())
            || (prev.is_uppercase()
                && cur.is_uppercase()
                && next.is_some_and(|n| n.is_lowercase()));
        if boundary {
            parts.push(chars[start..i].iter().collect());
            start = i;
        }
    }
    parts.push(chars[start..].iter().collect());
    parts
}

fn path_pieces(text: &str) -> Vec<CodeToken> {
    let mut out = Vec::new();
    let mut position = 0usize;
    for (offset, surface) in identifier_runs(&text.replace('\\', "/")) {
        let mut tokens = tokens_of_run(&surface, offset, position);
        let file = surface
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(surface.as_str());
        if let Some((stem, _)) = file.rsplit_once('.') {
            let stem_l = stem.to_lowercase();
            if stem_l.chars().count() >= 3 && !tokens.iter().any(|t| t.text == stem_l) {
                tokens.insert(
                    1,
                    CodeToken {
                        text: stem_l,
                        role: TokenRole::Whole,
                        offset_from: offset,
                        offset_to: offset + surface.len(),
                        position,
                    },
                );
            }
        }
        if let Some(last) = tokens.iter().map(|t| t.position).max() {
            position = last + 1;
        }
        out.extend(tokens);
    }
    out
}

#[derive(Clone)]
struct CodeTokenizer;

struct OwnedStream {
    tokens: Vec<CodeToken>,
    index: usize,
    token: Token,
}

impl Tokenizer for CodeTokenizer {
    type TokenStream<'a> = OwnedStream;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        OwnedStream {
            tokens: code_terms(text),
            index: 0,
            token: Token::default(),
        }
    }
}

#[derive(Clone)]
struct PathTokenizer;

impl Tokenizer for PathTokenizer {
    type TokenStream<'a> = OwnedStream;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        OwnedStream {
            tokens: path_pieces(text),
            index: 0,
            token: Token::default(),
        }
    }
}

impl TokenStream for OwnedStream {
    fn advance(&mut self) -> bool {
        if self.index >= self.tokens.len() {
            return false;
        }
        let token = &self.tokens[self.index];
        self.token.offset_from = token.offset_from;
        self.token.offset_to = token.offset_to;
        self.token.position = token.position;
        self.token.position_length = 1;
        self.token.text.clone_from(&token.text);
        self.index += 1;
        true
    }
    fn token(&self) -> &Token {
        &self.token
    }
    fn token_mut(&mut self) -> &mut Token {
        &mut self.token
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(role: TokenRole, text: &str) -> Vec<String> {
        code_terms(text)
            .into_iter()
            .filter(|t| t.role == role)
            .map(|t| t.text)
            .collect()
    }

    #[test]
    fn whole_identifier_and_camel_parts_are_not_stemmed() {
        let whole = texts(TokenRole::Whole, "UsdGeom.Xform.AddTranslateOp");
        assert!(whole.iter().any(|t| t == "usdgeom.xform.addtranslateop"));
        assert!(whole.iter().any(|t| t == "addtranslateop"), "{whole:?}");
        let parts = texts(TokenRole::Part, "AddTranslateOp");
        assert!(parts.contains(&"add".into()), "{parts:?}");
        assert!(parts.contains(&"translate".into()), "{parts:?}");
        assert!(!parts.iter().any(|p| p == "op"), "{parts:?}");
        assert!(!parts
            .iter()
            .any(|p| p.contains("translat") && p != "translate"));
    }

    #[test]
    fn snake_case_keeps_the_whole_name_and_the_parts() {
        let whole = texts(TokenRole::Whole, "pthread_create");
        assert!(whole.iter().any(|t| t == "pthread_create"));
        let parts = texts(TokenRole::Part, "pthread_create");
        assert!(parts.contains(&"pthread".into()));
        assert!(parts.contains(&"create".into()));
        let stem = texts(TokenRole::Whole, "getPrimAtPath");
        assert!(stem.iter().any(|t| t == "getprimatpath"));
        let parts = texts(TokenRole::Part, "getPrimAtPath");
        assert!(parts.contains(&"get".into()));
        assert!(parts.contains(&"prim".into()));
        assert!(parts.contains(&"path".into()));
        assert!(!parts.iter().any(|p| p == "at"));
    }

    #[test]
    fn path_stem_matches_query_utils() {
        let terms = path_terms_of("django/db/models/query_utils.py");
        assert!(terms.iter().any(|t| t == "query_utils"), "{terms:?}");
        assert!(terms.iter().any(|t| t == "query"), "{terms:?}");
        assert!(terms.iter().any(|t| t == "utils"), "{terms:?}");
    }
}
