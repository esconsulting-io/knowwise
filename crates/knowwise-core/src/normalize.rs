//! UTF-8 NFC, newline, ligature, and soft-hyphen normalization.

use unicode_normalization::UnicodeNormalization;

/// Normalize extracted text: drop soft hyphens, expand common Latin ligatures, NFC, `\n` newlines.
pub fn normalize_text(input: &str) -> String {
    let newlines = normalize_newlines(input);
    let mut expanded = String::with_capacity(newlines.len());
    for ch in newlines.chars() {
        match ch {
            '\u{00AD}' => {}
            '\u{FB00}' => expanded.push_str("ff"),
            '\u{FB01}' => expanded.push_str("fi"),
            '\u{FB02}' => expanded.push_str("fl"),
            '\u{FB03}' => expanded.push_str("ffi"),
            '\u{FB04}' => expanded.push_str("ffl"),
            other => expanded.push(other),
        }
    }
    expanded.nfc().collect()
}

pub(crate) fn normalize_newlines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Approximate token count: Unicode words that contain a letter or number.
pub fn token_count(text: &str) -> u32 {
    use unicode_segmentation::UnicodeSegmentation;
    text.unicode_words()
        .filter(|w| w.chars().any(|c| c.is_alphanumeric()))
        .count() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ligatures_soft_hyphen_nfc_and_newlines() {
        let raw = "ﬁscal\u{00AD} year\r\ncafe\u{0301}";
        let n = normalize_text(raw);
        assert_eq!(n, "fiscal year\ncafé");
        assert_eq!(token_count("one two three"), 3);
        assert_eq!(token_count("hello, world!"), 2);
    }
}
