//! Line-oriented symbol scanner. No parser and no extra dependencies.
//!
//! Boundaries are indentation or brace depth. Nested definitions are
//! best-effort. Every symbol is tagged `scanner` by callers so a result is
//! not presented as parser-grade.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub line_start: u32,
    pub line_end: u32,
    pub signature: String,
    pub parent: Option<String>,
    pub doc: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Indent,
    Brace,
}

pub fn scan(source: &str, language: Option<&str>) -> Vec<Symbol> {
    let lines: Vec<&str> = source.split('\n').collect();
    let family = family_of(language);
    let mut symbols = match family {
        Family::Indent => scan_indent(&lines, language.unwrap_or("python")),
        Family::Brace => scan_braces(&lines, language.unwrap_or("generic")),
    };
    if symbols.is_empty() && language.is_some() {
        symbols = scan_braces(&lines, "generic");
        if symbols.is_empty() {
            symbols = scan_indent(&lines, "generic");
        }
    }
    symbols
}

fn family_of(language: Option<&str>) -> Family {
    match language {
        Some("python" | "ruby" | "yaml" | "yml") => Family::Indent,
        _ => Family::Brace,
    }
}

fn scan_indent(lines: &[&str], language: &str) -> Vec<Symbol> {
    let mut starts = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let Some(hit) = indent_start(line, language) else {
            continue;
        };
        let indent = indent_of(line);
        let decor_from = decorator_start(lines, idx, indent);
        starts.push((idx, decor_from, indent, hit));
    }
    let mut symbols = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    for (n, &(idx, decor_from, indent, ref hit)) in starts.iter().enumerate() {
        let end = starts
            .iter()
            .skip(n + 1)
            .find(|(_, _, next_indent, _)| *next_indent <= indent)
            .map(|(next_idx, next_decor, _, _)| next_decor.min(next_idx).saturating_sub(1))
            .unwrap_or_else(|| last_content(lines, idx));
        while stack.last().is_some_and(|(ind, _)| *ind >= indent) {
            stack.pop();
        }
        let parent = stack.last().map(|(_, path)| path.clone());
        let (kind, path) = qualify(&hit.kind, &hit.name, parent.as_deref());
        let signature = signature_indent(lines, idx, end);
        let doc = docstring(lines, idx, end, decor_from);
        symbols.push(Symbol {
            name: hit.name.clone(),
            path,
            kind,
            line_start: (decor_from as u32) + 1,
            line_end: (end as u32) + 1,
            signature,
            parent: parent.clone(),
            doc,
        });
        stack.push((indent, symbols.last().unwrap().path.clone()));
    }
    symbols
}

struct StartHit {
    name: String,
    kind: String,
}

fn indent_start(line: &str, language: &str) -> Option<StartHit> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return None;
    }
    let python = language == "python" || language == "generic";
    let ruby = language == "ruby" || language == "generic";
    if python {
        if let Some(rest) = trimmed.strip_prefix("async def ") {
            return name_after(rest, "function");
        }
        if let Some(rest) = trimmed.strip_prefix("def ") {
            return name_after(rest, "function");
        }
        if let Some(rest) = trimmed.strip_prefix("class ") {
            return name_after(rest, "class");
        }
    }
    if ruby {
        if let Some(rest) = trimmed.strip_prefix("def ") {
            return name_after(rest, "function");
        }
        if let Some(rest) = trimmed.strip_prefix("class ") {
            return name_after(rest, "class");
        }
        if let Some(rest) = trimmed.strip_prefix("module ") {
            return name_after(rest, "module");
        }
    }
    None
}

fn name_after(rest: &str, kind: &str) -> Option<StartHit> {
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        None
    } else {
        Some(StartHit {
            name,
            kind: kind.to_string(),
        })
    }
}

fn decorator_start(lines: &[&str], idx: usize, indent: usize) -> usize {
    let mut at = idx;
    let mut i = idx;
    while i > 0 {
        i -= 1;
        let trimmed = lines[i].trim();
        if trimmed.is_empty() {
            continue;
        }
        if indent_of(lines[i]) == indent && (trimmed.starts_with('@') || trimmed.starts_with("#["))
        {
            at = i;
            continue;
        }
        break;
    }
    at
}

fn signature_indent(lines: &[&str], start: usize, end: usize) -> String {
    let mut sig = String::new();
    let mut depth = 0i32;
    for line in &lines[start..=end.min(lines.len().saturating_sub(1))] {
        if !sig.is_empty() {
            sig.push(' ');
        }
        sig.push_str(line.trim());
        depth += balance_parens(line);
        if depth <= 0 && line.contains(':') {
            break;
        }
        if sig.len() > 400 {
            break;
        }
    }
    sig.chars().take(400).collect()
}

fn docstring(lines: &[&str], sig_line: usize, end: usize, decor: usize) -> String {
    let mut docs = Vec::new();
    if decor < sig_line {
        for line in &lines[decor..sig_line] {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.starts_with("//") || trimmed.starts_with("///") {
                docs.push(trimmed.trim_start_matches('#').trim().to_string());
            }
        }
    }
    if let Some(line) = lines.get(sig_line + 1) {
        let trimmed = line.trim();
        if trimmed.starts_with("\"\"\"") || trimmed.starts_with("'''") || trimmed.starts_with("\"")
        {
            docs.push(trimmed.trim_matches('"').trim_matches('\'').to_string());
        }
    }
    let _ = end;
    docs.join(" ").chars().take(500).collect()
}

fn scan_braces(lines: &[&str], language: &str) -> Vec<Symbol> {
    let mut symbols = Vec::new();
    let mut stack: Vec<(i32, String, String)> = Vec::new();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with('#')
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
        {
            depth += brace_delta(raw);
            i += 1;
            continue;
        }
        if let Some(hit) = brace_start(trimmed, language) {
            let decor = decorator_start(lines, i, indent_of(raw));
            let end;
            let mut local = depth;
            let mut seen_open = raw.contains('{') || hit.same_line_body;
            let mut j = i;
            loop {
                local += brace_delta(lines[j]);
                if lines[j].contains('{') {
                    seen_open = true;
                }
                let closed = seen_open && local <= depth;
                let next_def =
                    j > i && brace_start(lines[j].trim(), language).is_some() && local <= depth;
                if j > i && (closed || next_def) {
                    end = if next_def { j.saturating_sub(1) } else { j };
                    break;
                }
                if j + 1 >= lines.len() {
                    end = j;
                    break;
                }
                // A one-line declaration without a body (`fn f();`) stops here.
                if !seen_open && j > i + 6 {
                    end = i;
                    break;
                }
                j += 1;
                if j - i > 4000 {
                    end = j;
                    break;
                }
            }
            while stack.last().is_some_and(|(d, _, _)| *d >= depth) {
                stack.pop();
            }
            let parent = stack.last().map(|(_, path, _)| path.clone());
            let (kind, path) = qualify(&hit.kind, &hit.name, parent.as_deref());
            let signature = lines[i].trim().chars().take(400).collect::<String>();
            symbols.push(Symbol {
                name: hit.name.clone(),
                path: path.clone(),
                kind,
                line_start: (decor as u32) + 1,
                line_end: (end as u32) + 1,
                signature,
                parent,
                doc: String::new(),
            });
            stack.push((depth, path, hit.kind));
            depth += brace_delta(raw);
            i += 1;
            continue;
        }
        depth += brace_delta(raw);
        i += 1;
    }
    symbols
}

struct BraceHit {
    name: String,
    kind: String,
    same_line_body: bool,
}

fn brace_start(trimmed: &str, language: &str) -> Option<BraceHit> {
    let generic = language == "generic";
    let rust = language == "rust" || generic;
    let go = language == "go" || generic;
    let js = matches!(language, "javascript" | "typescript" | "js" | "ts") || generic;
    let java = matches!(language, "java" | "csharp" | "cpp" | "c") || generic;
    if rust {
        for (kw, kind) in [
            ("fn ", "function"),
            ("struct ", "struct"),
            ("enum ", "enum"),
            ("trait ", "trait"),
            ("impl ", "impl"),
            ("mod ", "module"),
        ] {
            if let Some(hit) = keyword_name(trimmed, kw, kind) {
                return Some(hit);
            }
        }
    }
    if go {
        if trimmed.starts_with("func ") {
            return go_func(trimmed);
        }
        if let Some(rest) = trimmed.strip_prefix("type ") {
            if let Some(hit) = name_after(rest, "type") {
                let kind = if trimmed.contains("interface") {
                    "interface"
                } else if trimmed.contains("struct") {
                    "struct"
                } else {
                    "type"
                };
                return Some(BraceHit {
                    name: hit.name,
                    kind: kind.to_string(),
                    same_line_body: trimmed.contains('{'),
                });
            }
        }
    }
    if js {
        if let Some(hit) = keyword_name(trimmed, "function ", "function") {
            return Some(hit);
        }
        if let Some(hit) = keyword_name(trimmed, "class ", "class") {
            return Some(hit);
        }
        if let Some(hit) = js_arrow(trimmed) {
            return Some(hit);
        }
    }
    if java {
        for (kw, kind) in [
            ("class ", "class"),
            ("interface ", "interface"),
            ("struct ", "struct"),
            ("enum ", "enum"),
        ] {
            if let Some(hit) = keyword_name(trimmed, kw, kind) {
                return Some(hit);
            }
        }
        if let Some(hit) = c_like_function(trimmed) {
            return Some(hit);
        }
    }
    None
}

fn keyword_name(trimmed: &str, kw: &str, kind: &str) -> Option<BraceHit> {
    let rest = line_without_prefixes(trimmed);
    let rest = rest.strip_prefix(kw)?;
    let hit = name_after(rest, kind)?;
    // `impl` for a type: `impl Foo` or `impl Trait for Foo`.
    let name = if kind == "impl" {
        impl_name(rest).unwrap_or(hit.name)
    } else {
        hit.name
    };
    if name.is_empty() {
        return None;
    }
    Some(BraceHit {
        name,
        kind: kind.to_string(),
        same_line_body: trimmed.contains('{'),
    })
}

fn line_without_prefixes(trimmed: &str) -> &str {
    let mut rest = trimmed;
    loop {
        let next = rest
            .strip_prefix("pub ")
            .or_else(|| rest.strip_prefix("pub(crate) "))
            .or_else(|| rest.strip_prefix("pub(super) "))
            .or_else(|| rest.strip_prefix("async "))
            .or_else(|| rest.strip_prefix("export default "))
            .or_else(|| rest.strip_prefix("export "))
            .or_else(|| rest.strip_prefix("default "))
            .or_else(|| rest.strip_prefix("static "))
            .or_else(|| rest.strip_prefix("const "))
            .or_else(|| rest.strip_prefix("final "))
            .or_else(|| rest.strip_prefix("unsafe "))
            .or_else(|| rest.strip_prefix("private "))
            .or_else(|| rest.strip_prefix("protected "))
            .or_else(|| rest.strip_prefix("public "))
            .or_else(|| rest.strip_prefix("internal "));
        match next {
            Some(stripped) => rest = stripped,
            None => break,
        }
    }
    rest
}

fn impl_name(rest: &str) -> Option<String> {
    let rest = rest.trim();
    if let Some((_, ty)) = rest.rsplit_once(" for ") {
        return name_after(ty.trim(), "impl").map(|h| h.name);
    }
    name_after(rest, "impl").map(|h| h.name)
}

fn go_func(trimmed: &str) -> Option<BraceHit> {
    let rest = trimmed.strip_prefix("func ")?.trim();
    let rest = if let Some(after) = rest.strip_prefix('(') {
        after.split_once(')')?.1.trim()
    } else {
        rest
    };
    let hit = name_after(rest, "function")?;
    Some(BraceHit {
        name: hit.name,
        kind: "function".into(),
        same_line_body: trimmed.contains('{'),
    })
}

fn js_arrow(trimmed: &str) -> Option<BraceHit> {
    let rest = line_without_prefixes(trimmed);
    let (name, after) = rest.split_once('=')?;
    let name = name.trim();
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.is_empty() {
        return None;
    }
    if !after.contains("=>") {
        return None;
    }
    Some(BraceHit {
        name: name.to_string(),
        kind: "function".into(),
        same_line_body: trimmed.contains('{') || trimmed.contains("=>"),
    })
}

fn c_like_function(trimmed: &str) -> Option<BraceHit> {
    let rest = line_without_prefixes(trimmed);
    if rest.starts_with("if ")
        || rest.starts_with("if(")
        || rest.starts_with("for ")
        || rest.starts_with("for(")
        || rest.starts_with("while ")
        || rest.starts_with("while(")
        || rest.starts_with("switch ")
        || rest.starts_with("switch(")
        || rest.starts_with("catch ")
        || rest.starts_with("catch(")
        || rest.starts_with("return ")
    {
        return None;
    }
    let (before, _) = rest.split_once('(')?;
    let tokens: Vec<&str> = before.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    let name = tokens[tokens.len() - 1].trim_end_matches('*');
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    if matches!(name, "if" | "for" | "while" | "switch" | "catch") {
        return None;
    }
    Some(BraceHit {
        name: name.to_string(),
        kind: "function".into(),
        same_line_body: trimmed.contains('{'),
    })
}

fn qualify(kind: &str, name: &str, parent: Option<&str>) -> (String, String) {
    let kind = if kind == "function" && parent.is_some_and(|p| !p.is_empty()) {
        "method".to_string()
    } else {
        kind.to_string()
    };
    let path = match parent {
        Some(parent) if !parent.is_empty() => format!("{parent}.{name}"),
        _ => name.to_string(),
    };
    (kind, path)
}

fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

fn last_content(lines: &[&str], from: usize) -> usize {
    let mut end = lines.len().saturating_sub(1);
    while end > from && lines[end].trim().is_empty() {
        end -= 1;
    }
    end
}

fn balance_parens(line: &str) -> i32 {
    let mut n = 0i32;
    for ch in line.chars() {
        match ch {
            '(' => n += 1,
            ')' => n -= 1,
            _ => {}
        }
    }
    n
}

fn brace_delta(line: &str) -> i32 {
    let mut n = 0i32;
    let mut chars = line.chars().peekable();
    let mut in_str: Option<char> = None;
    let mut escape = false;
    while let Some(ch) = chars.next() {
        if let Some(quote) = in_str {
            if escape {
                escape = false;
                continue;
            }
            if ch == '\\' {
                escape = true;
                continue;
            }
            if ch == quote {
                in_str = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' | '`' => in_str = Some(ch),
            '/' if chars.peek() == Some(&'/') => break,
            '{' => n += 1,
            '}' => n -= 1,
            _ => {}
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_class_method_and_decorator() {
        let src = "class Query:\n    \"\"\"A query.\"\"\"\n    @staticmethod\n    def add_q(self, q):\n        return q\n\ndef top():\n    return 1\n";
        let symbols = scan(src, Some("python"));
        let query = symbols.iter().find(|s| s.name == "Query").unwrap();
        assert_eq!(query.kind, "class");
        assert_eq!(query.line_start, 1);
        let method = symbols.iter().find(|s| s.name == "add_q").unwrap();
        assert_eq!(method.path, "Query.add_q");
        assert_eq!(method.kind, "method");
        assert_eq!(method.line_start, 3);
        assert!(method.line_end >= 5);
        let top = symbols.iter().find(|s| s.name == "top").unwrap();
        assert_eq!(top.path, "top");
        assert_eq!(top.kind, "function");
        assert!(top.line_start > method.line_start);
    }

    #[test]
    fn rust_fn_closes_on_braces() {
        let src = "\
/// docs\n\
fn alpha() {\n\
    let x = 1;\n\
}\n\
\n\
struct Beta {\n\
    n: u8,\n\
}\n";
        let symbols = scan(src, Some("rust"));
        let alpha = symbols.iter().find(|s| s.name == "alpha").unwrap();
        assert_eq!(alpha.kind, "function");
        assert_eq!(alpha.line_end, 4);
        let beta = symbols.iter().find(|s| s.name == "Beta").unwrap();
        assert_eq!(beta.kind, "struct");
        assert_eq!(beta.line_start, 6);
    }

    #[test]
    fn javascript_function_and_arrow() {
        let src = "\
export function greet(name) {\n\
  return name;\n\
}\n\
const add = (a, b) => a + b;\n";
        let symbols = scan(src, Some("javascript"));
        assert!(symbols
            .iter()
            .any(|s| s.name == "greet" && s.kind == "function"));
        assert!(symbols.iter().any(|s| s.name == "add"));
    }
}
