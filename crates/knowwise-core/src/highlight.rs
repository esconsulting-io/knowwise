//! Snippets and Unicode-scalar highlight offsets.

use unicode_segmentation::UnicodeSegmentation;

/// Build a snippet and `[start, end)` character highlights for `terms` (already analyzed).
pub fn snippet_and_highlights(
    text: &str,
    terms: &[String],
    mode: crate::SnippetMode,
) -> (String, Vec<(usize, usize)>) {
    let snippet = match mode {
        crate::SnippetMode::FullChunk => text.to_string(),
        crate::SnippetMode::Lines(n) => {
            let lines: Vec<&str> = if text.is_empty() {
                Vec::new()
            } else {
                text.split('\n').collect()
            };
            if lines.is_empty() {
                String::new()
            } else {
                let hits = line_term_hits(&lines, terms);
                let (s, e) = crate::chunk::best_line_window(&lines, &hits, n);
                lines[s - 1..e].join("\n")
            }
        }
        crate::SnippetMode::Chars(max_chars) => center_chars(text, terms, max_chars),
    };
    let highlights = highlight_offsets(&snippet, terms);
    (snippet, highlights)
}

pub fn line_term_hits(lines: &[&str], terms: &[String]) -> Vec<Vec<bool>> {
    lines
        .iter()
        .map(|line| {
            let folded = analyze_loose(line);
            terms
                .iter()
                .map(|t| folded.iter().any(|w| w == t || w.starts_with(t.as_str())))
                .collect()
        })
        .collect()
}

/// Lowercase + ASCII-fold word split used when the tantivy analyzer is not in hand.
/// Search itself uses the real analyzer; this helper is for line windows inside a chunk
/// after terms have already been stemmed. Callers pass stemmed terms and we stem here too.
pub fn analyze_loose(text: &str) -> Vec<String> {
    // The search path passes already-stemmed terms and compares against
    // `engine::analyze`, which uses tantivy. This function is the fallback for
    // tests of the highlighter: it lowercases and ASCII-folds, and the tests
    // pass already-normalized terms.
    text.unicode_words()
        .map(|w| ascii_fold(&w.to_lowercase()))
        .filter(|w| w.chars().any(|c| c.is_alphanumeric()))
        .collect()
}

fn ascii_fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'à'..='å' | 'ā' | 'ă' | 'ą' => out.push('a'),
            'ç' | 'ć' | 'č' => out.push('c'),
            'è'..='ë' | 'ē' | 'ě' => out.push('e'),
            'ì'..='ï' | 'ī' => out.push('i'),
            'ñ' | 'ń' => out.push('n'),
            'ò'..='ö' | 'ō' => out.push('o'),
            'ù'..='ü' | 'ū' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'ß' => out.push_str("ss"),
            other => out.push(other),
        }
    }
    out
}

fn center_chars(text: &str, terms: &[String], max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars || max_chars == 0 {
        return text.to_string();
    }
    let best = best_char_pos(text, terms);
    let mut start = best.saturating_sub(max_chars / 2);
    let end = (start + max_chars).min(chars.len());
    if end - start < max_chars {
        start = end.saturating_sub(max_chars);
    }
    // Snap outward to a word boundary when it stays inside the budget.
    while start > 0 && !chars[start - 1].is_whitespace() && chars[start].is_alphanumeric() {
        start -= 1;
        if end - start > max_chars {
            start += 1;
            break;
        }
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(chars[start..end].iter().copied());
    if end < chars.len() {
        out.push('…');
    }
    out
}

fn best_char_pos(text: &str, terms: &[String]) -> usize {
    let lower_terms: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
    let mut best = 0usize;
    let mut best_score = 0usize;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    // Slide a window of ~80 chars and pick the densest.
    let window = 80usize;
    if chars.is_empty() {
        return 0;
    }
    let mut i = 0;
    while i < chars.len() {
        let end = (i + window).min(chars.len());
        let slice: String = chars[i..end].iter().map(|(_, c)| *c).collect();
        let words = analyze_loose(&slice);
        let score = words
            .iter()
            .filter(|w| lower_terms.iter().any(|t| t == *w))
            .count();
        if score > best_score {
            best_score = score;
            best = i;
        }
        if end == chars.len() {
            break;
        }
        i += 20;
    }
    best
}

/// Character offsets of analyzed term matches inside `snippet`.
///
/// `terms` must be the analyzed query terms. Matching is done on lowercased
/// ASCII-folded words, then confirmed against `terms` by equality OR by the
/// term being a prefix of the word (so a stem like `liabil` highlights `liability`).
pub fn highlight_offsets(snippet: &str, terms: &[String]) -> Vec<(usize, usize)> {
    if terms.is_empty() || snippet.is_empty() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut char_pos = 0usize;
    let mut byte_pos = 0usize;
    for word in snippet.split_word_bound_indices() {
        let (byte_index, token) = word;
        // split_word_bound_indices yields every boundary, including gaps.
        while byte_pos < byte_index {
            let ch = snippet[byte_pos..].chars().next().unwrap();
            byte_pos += ch.len_utf8();
            char_pos += 1;
        }
        let folded = ascii_fold(&token.to_lowercase());
        let matches = folded.chars().any(|c| c.is_alphanumeric())
            && terms
                .iter()
                .any(|t| folded == *t || folded.starts_with(t.as_str()));
        let nchars = token.chars().count();
        if matches {
            spans.push((char_pos, char_pos + nchars));
        }
        char_pos += nchars;
        byte_pos = byte_index + token.len();
    }
    merge_spans(spans)
}

fn merge_spans(mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if spans.is_empty() {
        return spans;
    }
    spans.sort_unstable();
    let mut out = vec![spans[0]];
    for (s, e) in spans.into_iter().skip(1) {
        let last = out.last_mut().unwrap();
        if s <= last.1 {
            last.1 = last.1.max(e);
        } else {
            out.push((s, e));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_and_combining_offsets_are_scalar_values() {
        // "b" is the third scalar: a, emoji, b.
        let snippet = "a😀b";
        let spans = highlight_offsets(snippet, &["b".into()]);
        assert_eq!(spans, vec![(2, 3)]);
        let snippet = "café liability";
        let spans = highlight_offsets(snippet, &["liabil".into()]);
        let (s, e) = spans[0];
        let chars: Vec<char> = snippet.chars().collect();
        assert_eq!(chars[s..e].iter().collect::<String>(), "liability");
    }

    #[test]
    fn default_window_is_bounded() {
        let text = "x".repeat(500);
        let (snippet, _) =
            snippet_and_highlights(&text, &["x".into()], crate::SnippetMode::Chars(240));
        assert!(snippet.chars().count() <= 242); // ellipsis on each side
    }
}
