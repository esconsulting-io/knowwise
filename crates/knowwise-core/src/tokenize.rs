//! English tokenizer: UAX #29 words, lowercase, ASCII fold, Snowball English stem.
//!
//! Registered with tantivy under [`crate::TOKENIZER_ID`] (`en-v1`). Stopwords are kept.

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
    use tantivy::tokenizer::{AsciiFoldingFilter, LowerCaser, TextAnalyzer};
    TextAnalyzer::builder(UnicodeWordTokenizer)
        .filter(LowerCaser)
        .filter(AsciiFoldingFilter)
        .build()
}

pub fn register(index: &tantivy::Index) {
    index
        .tokenizers()
        .register(crate::TOKENIZER_ID, english_analyzer());
    index.tokenizers().register("path_v1", path_analyzer());
}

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
