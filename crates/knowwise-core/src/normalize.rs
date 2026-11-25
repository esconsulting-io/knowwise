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

fn normalize_newlines(input: &str) -> String {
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

/// Join two visual lines that were split at a hyphen.
///
/// A wrapped compound (`non-` + `breaching`) keeps the hyphen. A long
/// lowercase fragment (`liabil-` + `ity`) drops it, which is how English
/// syllable hyphenation is undone. A run of dashes, or a hyphen followed by
/// a digit (`21218-` + `2695`), is left untouched. Returns the joined line
/// without a break between the two sides.
pub fn join_hyphen_break(left: &str, right: &str) -> Option<String> {
    let left = left.trim_end();
    let right = right.trim_start();
    let left_bytes = left.as_bytes();
    if left_bytes.len() < 2 || !left.ends_with('-') || left.ends_with("--") {
        return None;
    }
    let before = left[..left.len() - 1].chars().next_back()?;
    if !before.is_alphabetic() {
        return None;
    }
    let after = right.chars().next()?;
    if !after.is_alphabetic() {
        return None;
    }
    let left_token = left[..left.len() - 1]
        .chars()
        .rev()
        .take_while(|c| c.is_alphabetic())
        .collect::<String>();
    let drop_hyphen = left_token.chars().count() >= 5
        && left_token.chars().all(|c| c.is_lowercase())
        && after.is_lowercase();
    let mut joined = String::with_capacity(left.len() + right.len());
    if drop_hyphen {
        joined.push_str(&left[..left.len() - 1]);
    } else {
        joined.push_str(left);
    }
    joined.push_str(right);
    Some(joined)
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

    #[test]
    fn hyphen_breaks_keep_compounds_and_drop_syllables() {
        assert_eq!(
            join_hyphen_break("the non-", "breaching party"),
            Some("the non-breaching party".into())
        );
        assert_eq!(
            join_hyphen_break("the liabil-", "ity cap"),
            Some("the liability cap".into())
        );
        assert_eq!(join_hyphen_break("21218-", "2695"), None);
        assert_eq!(join_hyphen_break("--------", "Name"), None);
        assert_eq!(
            join_hyphen_break("Sub-", "Investigator"),
            Some("Sub-Investigator".into())
        );
    }
}
