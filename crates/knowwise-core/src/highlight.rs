//! Snippets and Unicode-scalar highlight offsets.

/// Build a snippet and `[start, end)` character highlights for `terms` (already analyzed).
pub fn snippet_and_highlights(
    text: &str,
    terms: &[String],
    mode: crate::SnippetMode,
    include_code: bool,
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
                let hits = line_term_hits(&lines, terms, include_code);
                let (s, e) = crate::chunk::best_line_window(&lines, &hits, n);
                lines[s - 1..e].join("\n")
            }
        }
        crate::SnippetMode::Chars(max_chars) => center_chars(text, terms, max_chars, include_code),
    };
    let highlights = highlight_offsets(&snippet, terms, include_code);
    (snippet, highlights)
}

pub fn line_term_hits(lines: &[&str], terms: &[String], include_code: bool) -> Vec<Vec<bool>> {
    lines
        .iter()
        .map(|line| {
            let analyzed: Vec<String> = analyze_spans(line, include_code)
                .into_iter()
                .map(|s| s.2)
                .collect();
            terms.iter().map(|t| analyzed.contains(t)).collect()
        })
        .collect()
}

/// Run `text` through the en-v1 analyzer (the one the index uses) and return
/// each kept token as `(byte_start, byte_end, analyzed_term)`. Code chunks also
/// include code-v1 identifier tokens, because they are indexed in both fields. Matching
/// snippet words against query terms by equality on this output agrees with
/// search: `study` and `studies` both match `studi`, and the query `in` does
/// not light up `information`.
pub fn analyze_spans(text: &str, include_code: bool) -> Vec<(usize, usize, String)> {
    use std::cell::RefCell;
    use tantivy::tokenizer::{TextAnalyzer, TokenStream};
    thread_local! {
        static ANALYZER: RefCell<TextAnalyzer> =
            RefCell::new(crate::tokenize::english_analyzer());
        static CODE_ANALYZER: RefCell<TextAnalyzer> =
            RefCell::new(crate::tokenize::code_analyzer());
    }
    let collect = |cell: &RefCell<TextAnalyzer>| {
        let mut analyzer = cell.borrow_mut();
        let mut stream = analyzer.token_stream(text);
        let mut out = Vec::new();
        while stream.advance() {
            let token = stream.token();
            out.push((token.offset_from, token.offset_to, token.text.clone()));
        }
        out
    };
    let mut spans = ANALYZER.with(collect);
    if include_code {
        spans.extend(CODE_ANALYZER.with(collect));
    }
    spans
}

/// Character `[start, end)` of every word in `text` whose analyzed form is one of `terms`.
fn match_char_spans(text: &str, terms: &[String], include_code: bool) -> Vec<(usize, usize)> {
    if terms.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    // Code whole identifiers and parts overlap. Merge matching byte intervals
    // first so the scalar conversion can move strictly forwards.
    let byte_spans = analyze_spans(text, include_code)
        .into_iter()
        .filter(|(_, _, term)| terms.contains(term))
        .map(|(start, end, _)| (start, end))
        .collect();
    let byte_spans = if include_code {
        merge_spans(byte_spans)
    } else {
        byte_spans
    };
    let mut byte = 0usize;
    let mut chars = 0usize;
    let mut to_char = |target: usize| -> usize {
        if target > byte {
            chars += text[byte..target].chars().count();
            byte = target;
        }
        chars
    };
    for (start, end) in byte_spans {
        let s = to_char(start);
        let e = to_char(end);
        spans.push((s, e));
    }
    spans
}

fn center_chars(text: &str, terms: &[String], max_chars: usize, include_code: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars || max_chars == 0 {
        return text.to_string();
    }
    let matches = match_char_spans(text, terms, include_code);
    let (mut start, mut end) = match densest_window(&matches, max_chars) {
        Some((first, last)) => {
            // Center the matched run inside the budget.
            let used = last - first;
            let pad = (max_chars - used.min(max_chars)) / 2;
            let start = first.saturating_sub(pad);
            let end = (start + max_chars).min(chars.len());
            (end.saturating_sub(max_chars), end)
        }
        None => (0, max_chars),
    };
    // Do not start or stop inside a word, unless that word is the match.
    let first_match = matches.iter().map(|m| m.0).find(|&m| m >= start);
    if start > 0 && chars[start - 1].is_alphanumeric() && chars[start].is_alphanumeric() {
        let mut s = start;
        while s < end && chars[s].is_alphanumeric() {
            s += 1;
        }
        if first_match.is_none_or(|m| s <= m) {
            start = s;
        }
    }
    let last_match_end = matches.iter().map(|m| m.1).filter(|&m| m <= end).max();
    if end < chars.len() && chars[end - 1].is_alphanumeric() && chars[end].is_alphanumeric() {
        let mut e = end;
        while e > start && chars[e - 1].is_alphanumeric() {
            e -= 1;
        }
        if last_match_end.is_none_or(|m| e >= m) && e > start {
            end = e;
        }
    }
    let body: String = chars[start..end].iter().collect();
    let mut out = String::new();
    if start > 0 {
        out.push('…');
        out.push_str(body.trim_start());
    } else {
        out.push_str(&body);
    }
    if end < chars.len() {
        let trimmed = out.trim_end().len();
        out.truncate(trimmed);
        out.push('…');
    }
    out
}

/// The run of matches (first char, last char) that covers the most matches
/// within `max_chars`. `None` when nothing matched.
fn densest_window(matches: &[(usize, usize)], max_chars: usize) -> Option<(usize, usize)> {
    let mut best: Option<(usize, (usize, usize))> = None;
    let mut j = 0usize;
    for i in 0..matches.len() {
        if j < i {
            j = i;
        }
        while j + 1 < matches.len() && matches[j + 1].1 - matches[i].0 <= max_chars {
            j += 1;
        }
        let count = j - i + 1;
        if best.is_none_or(|(c, _)| count > c) {
            best = Some((count, (matches[i].0, matches[j].1)));
        }
    }
    best.map(|(_, span)| span)
}

/// Character offsets of analyzed term matches inside `snippet`. A word is
/// highlighted when an enabled indexed analyzer turns it into one of `terms`.
pub fn highlight_offsets(
    snippet: &str,
    terms: &[String],
    include_code: bool,
) -> Vec<(usize, usize)> {
    merge_spans(match_char_spans(snippet, terms, include_code))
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
        let spans = highlight_offsets(snippet, &["b".into()], false);
        assert_eq!(spans, vec![(2, 3)]);
        let snippet = "café liability";
        let spans = highlight_offsets(snippet, &["liabil".into()], false);
        let (s, e) = spans[0];
        let chars: Vec<char> = snippet.chars().collect();
        assert_eq!(chars[s..e].iter().collect::<String>(), "liability");
    }

    #[test]
    fn stems_match_by_equality() {
        let spans = highlight_offsets("A study of studies, in the city", &["studi".into()], false);
        assert_eq!(spans, vec![(2, 7), (11, 18)]);
        // A stopword term does not light up longer words that start with it.
        let spans = highlight_offsets("information in theory", &["in".into()], false);
        assert_eq!(spans, vec![(12, 14)]);
    }

    #[test]
    fn the_snippet_is_centered_on_a_late_match() {
        let text = format!("{} the liability clause applies here", "filler ".repeat(80));
        let (snippet, highlights) = snippet_and_highlights(
            &text,
            &["liabil".into()],
            crate::SnippetMode::Chars(240),
            false,
        );
        assert!(snippet.contains("liability"), "{snippet}");
        assert_eq!(highlights.len(), 1);
        assert!(snippet.starts_with('…'));
        assert!(snippet.chars().count() <= 242);
        let chars: Vec<char> = snippet.chars().collect();
        let (s, e) = highlights[0];
        assert_eq!(chars[s..e].iter().collect::<String>(), "liability");
    }

    #[test]
    fn default_window_is_bounded() {
        let text = "x".repeat(500);
        let (snippet, _) =
            snippet_and_highlights(&text, &["x".into()], crate::SnippetMode::Chars(240), false);
        assert!(snippet.chars().count() <= 242); // ellipsis on each side
    }
}
