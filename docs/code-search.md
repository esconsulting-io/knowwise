# Code search

How KnowWise 0.4.0 indexes source code and other non-prose text, how it ranks a query, and what a hit contains. Extraction of PDF, Office, HTML, and Markdown is unchanged and is documented in [design.md](design.md). Upgrading an old index is [migration-0.4.md](migration-0.4.md). The recorded choices, including the accepted localization score, are in [decisions.md](decisions.md).

KnowWise stays one Rust binary on tantivy. Keyword search only: no embeddings, no network, no model. Literal strings and regular expressions are ripgrep's job. The README and the MCP tool descriptions say so.

## Routing

A file is never included or excluded because its extension is on a long allowlist. Two questions decide the analyzer.

1. **Is it text?** Magic bytes, then the first 8 KiB, then a second look at the whole file.
2. **Is it prose?** A short allowlist. Everything else that is text is code-like.

### Binary versus text

Magic bytes cover PDF, ZIP and OOXML, CFB, gzip, 7z, rar, tar, and RTF, plus ELF, Mach-O, PE (`MZ`), PNG, JPEG, GIF, WebP, WASM (`\0asm`), SQLite, `!<arch>`, and Java `CAFEBABE`.

In the first 8 KiB, a NUL byte means binary, unless a UTF-16 or UTF-32 BOM is present. Invalid UTF-8 with no BOM and a high ratio of C0 controls (more than about 5 percent, ignoring tab, CR, LF, and form feed) means binary. Invalid UTF-8 with a low ratio stays Latin-1 text, as in 0.3.0.

After the file is read, a NUL later in the file, or the same high control ratio, reclassifies it as binary. That skip is reported. It is not a failed run.

Extension checks that remain (HTML, email, CSV, the prose allowlist) are case-insensitive. `NOTES.CSV` and `notes.csv` take the same path.

### Prose allowlist

These keep the English analyzer `en-v1` (lowercase, ASCII fold, Snowball stem) and are not written to the code field:

- `.txt`
- `.md`, `.markdown`, `.mdx`
- `.rst`, `.adoc`, `.org`
- `.html`, `.htm`, `.xhtml`
- `.pdf`
- `.docx`, `.docm`
- `.pptx`, `.pptm`
- extensionless names, case-insensitive: `README`, `LICENSE`, `COPYING`, `NOTICE`, `AUTHORS`, `CHANGELOG`, `CONTRIBUTING`

The list is `PROSE_EXTENSIONS` and `PROSE_NAMES` in `formats.rs`. `knowwise formats` prints it.

PDF, Word, and PowerPoint are prose because of this list (and because their extractors already produce document blocks). Their ranking matches 0.3.0.

### Code class

Every other text file uses the code analyzer and is also indexed into the stemmed `body` field. That includes source, logs, JSON, YAML, CSV, TSV, TOML, `Makefile`, extensionless scripts, and extensions KnowWise has never heard of.

CSV and TSV stay the doc types `csv` and `tsv` for `--type` and for `status`. Only the analyzer changes. A CSV row is still found by a stemmed English word, and also by an identifier.

### Generated, vendor, minified

Skipped by default, with a reason on the update report:

- path segments `vendor/`, `dist/`, and `build/` (alongside the existing `.git/`, `node_modules/`, `target/`, `.venv/`, `__pycache__/`)
- `*.min.js`, `*.min.css`, `*.map`
- lockfiles (`package-lock.json`, `yarn.lock`, `pnpm-lock.yaml`, `Cargo.lock`, `poetry.lock`, `Pipfile.lock`, `composer.lock`, `Gemfile.lock`, `bun.lock`, `go.sum`)
- a header containing `@generated` or `Code generated` together with `DO NOT EDIT`
- minified text: average line length over about 1,000 characters, or any line over 100,000 characters

`--include-generated` puts the file-level skips back. `.knowwiseignore` can re-include a directory. `.gitignore` is still respected.

Test files are indexed and demoted at query time (score ×0.4), not dropped. `--no-demote-tests` turns that off. A test path is `tests/`, `test/`, `__tests__/`, `test_*.py`, `*_test.py`, `*_test.go`, `*_test.rs`, `*.test.js`, `*.spec.js`, `*.spec.ts`, and `*_spec.rb`.

### Language hint

The extension, or a well-known filename such as `Makefile`, picks the keyword table for the symbol scanner. Files with no table use the generic rules. Shebang detection is not in this version.

### Seeing the decision

`knowwise formats` lists the prose allowlist and the routing rules. `knowwise status` counts files by class (`prose` and `code`). `knowwise route PATH` prints the class, the language, the chunker (`prose`, `symbols`, or `generic`), and the reason. `extract --explain-route` adds the same object to the JSON document.

## Analyzers

### `en-v1` (prose, and the safety net)

Unicode word boundaries, lowercase, ASCII fold, English stem. Stopwords are kept. Unchanged from 0.3.0. Prose files are indexed only with this analyzer, in `body` and `title`.

### `code-v1`

No stemming. For each identifier run (letters, digits, and interior `.`, `:`, `/`, `_`, `-`):

- the whole token, lowercased (`AddTranslateOp` → `addtranslateop`)
- every dotted, `::`, or `/` suffix (`a.b.c` → `b.c` and `c`)
- the parts, split on `. : / _ -`, on camelCase boundaries, and on digit boundaries

Parts of one or two characters are dropped (`Op` in `AddTranslateOp`, `At` in `getPrimAtPath`). The whole token is kept even when it is short. At most eight parts are kept per run. Plain words are one whole token and are not split.

So `UsdGeom.Xform.AddTranslateOp` is searchable as the whole name, as `AddTranslateOp`, and as `translate`. `pthread_create` matches `create pthread`. `query_utils.py` matches `query_utils`.

The query uses the same analyzer. A dotted or snake_case query also adds a phrase of the parts in order. Parts are weighted below the whole token (about 0.35× versus 1×), because on Python, keeping the whole snake_case name works better than decomposing it. When one identifier splits into two or more parts, those parts have to occur together. A shared tail such as `marker` does not by itself retrieve a different identifier.

### `path_v2`

The path field splits on `/`, `\`, `.`, `_`, and `-`, and on camelCase. It keeps each directory component, the filename, and the file stem, so `query_utils` matches `django/db/models/query_utils.py`. `path_v1` kept `query_utils.py` as one token, which is why that query missed in 0.3.0.

## Symbol scanner

One left-to-right pass over the lines. No tree-sitter, no extra crate, and the minimum Rust version stays 1.89.

Definition starts come from a keyword table for the language hint. Python (`def`, `async def`, `class`), JavaScript and TypeScript (`function`, `class`, arrow functions assigned to a name, `export`), Rust (`fn`, `struct`, `enum`, `impl`, `trait`, `mod`), Go (`func`, `type` with `struct` or `interface`), Java, C#, and C++ (`class`, `interface`, `struct`, `enum`, and a function-like `name(...) {`), Ruby (`def`, `class`, `module`), and a generic table that tries the same keywords when the language is unknown.

Decorators and attributes (`@...`, `#[...]`) immediately above a definition belong to it.

Indentation languages end a definition when the indent returns to that level. Brace languages end it when the brace depth returns, skipping strings and comments with a small state machine. If neither rule closes it, the next definition at the same or an outer level does.

Each symbol has a name, a path (`Class.method`), a kind, a line range, the signature line, the comment or docstring immediately above (or the docstring just below, for Python and JavaScript), and a parent. Nested definitions are best-effort. A result is marked `symbol_source: scanner` so nothing claims parser-grade ranges.

If the scanner finds no definitions (a log, a JSON file, a YAML file), the file is chunked on blank lines, indentation, and brace balance, up to 512 tokens.

## Chunks and locators

Prose chunking is unchanged: blocks pack up to 512 tokens and never cross a page, a slide, or a heading.

Code with symbols produces one chunk per symbol. A symbol over 512 tokens is split on blank lines inside it. Neighbours under about 8 tokens merge, so a run of one-line constants does not become a pile of tiny hits. Functions are left as their own hits.

The locator for those chunks is `Code`:

```json
{
  "kind": "code",
  "line_start": 40,
  "line_end": 88,
  "symbol_path": "Query.add_q",
  "kind_name": "method",
  "language": "python"
}
```

`Text`, `Markdown`, `Html`, `Pdf`, `Docx`, and `Pptx` locators are unchanged. JSON consumers that ignore unknown locator kinds keep working. `kind_name` is the symbol kind; the locator's `kind` stays `code` so it does not collide with `function` or `class` as a document kind.

## Fields and ranking

New tantivy fields:

| field | analyzer | role |
| --- | --- | --- |
| `body` | `en-v1` | prose, and the safety net on code-class files |
| `title` | `en-v1` | heading or symbol name, stored |
| `code` | `code-v1` | code-class chunk text, with positions |
| `symbol` | `code-v1` | definition name and symbol path |
| `parent` | `code-v1` | enclosing symbol |
| `path` | `path_v2` | repo-relative path, stored |
| `lang`, `kind`, `doc_class` | string | filters and `status` |
| `symbol_path`, `signature` | stored | the hit shape |

BM25 stays k1 = 1.2, b = 0.75.

For each query word the score is a disjunction-max of the prose side and the code side, with a small tie-breaker (0.1), not a sum. A file that matches in both `body` and `code` is not counted twice. That is the Sourcegraph BM25F lesson, approximated with tantivy's `DisjunctionMaxQuery` because tantivy scores one field at a time.

Inside the prose side, boosts are the 0.3.0 values: body ×1, title ×2, path ×0.5. Prose files have empty `code` and `symbol` fields, so a prose query scores the way it did before. Inside the code side: symbol ×5, filename ×5, parent ×1.5, whole identifier ×1, parts ×0.35.

Test paths are multiplied by 0.4 after that score. Ordering is still score, then path, then chunk ordinal.

### Paging by document

Search normally returns matching chunks, so several hits can have the same
path. Add `--dedupe-docs` to keep the highest-ranked chunk for each
document before pagination. The offset is zero-based and counts the
remaining hits after deduplication.

```bash
knowwise --format json search --no-refresh --dedupe-docs --limit 10 'deployment checklist'
knowwise --format json search --no-refresh --dedupe-docs --limit 10 --offset 10 'deployment checklist'
```

Keep the query, filters, and deduplication setting the same on each page.
Use an unchanged index for the sequence. `--no-refresh` prevents these
searches from refreshing it, while other commands can still update it.

### Long queries

Issue text and stack traces are hundreds of words. KnowWise caps the query at 48 terms after deduplication. Identifier-shaped terms (camelCase, snake_case, dotted names, backticks, paths, `file:line` frames) are kept first and weighted ×2.5. Very common English words are dropped once the query is already long, and otherwise weighted ×0.25. Short queries keep every term, including common words, so `search liability` is unchanged.

There is no exact, regex, or phrase syntax in the query language. A dotted name becomes a phrase internally because that is how the analyzer represents one identifier. Callers do not type operators.

## What a hit contains

`knowwise.search/v1` adds optional fields. Prose hits omit them.

| field | meaning |
| --- | --- |
| `symbol` | symbol path, such as `Query.add_q` |
| `kind` | `function`, `method`, `class`, `struct`, … |
| `language` | hint used by the scanner |
| `signature` | the definition line, trimmed |
| `parent` | the enclosing symbol path, when present |
| `symbol_source` | `scanner` |

`find` (`find_symbol` over MCP) searches the symbol field and returns definitions only. `outline` reads one file and runs the scanner. It does not need the symbol to have been the top search hit. `cat` accepts `path::Class.method` as well as a hit id and `path#line=N`.

`--format text` prints:

```text
score	path:line_start-line_end	kind	symbol(signature)	hit_id	snippet
```

## Index format 4

`INDEX_FORMAT` is 4. The fingerprint adds the analyzer ids (`en-v1`, `code-v1`, `path_v2`), the routing-table version, and the scanner version. A fingerprint change inside format 4 still rebuilds on the next `up`. A format older than 4 does not: the process exits 4 with the message in [migration-0.4.md](migration-0.4.md) until `knowwise up --rebuild`.

The index directory is still `<folder>/.knowwise` unless `--index-dir` is set.

## What this version does not do

- tree-sitter or any other parser
- exact-string, regex, or trigram search (use ripgrep)
- embeddings or a network call
- shebang language detection, symbol-density routing, and indexing of code spans inside Markdown
- definition-versus-reference resolution

Those last routing ideas are compatible with this table and are left for later. The q-IDF adjustment from the 2026 identifier-splitting preprint is not implemented; the paper's own result is that it adds little once the tokenizer keeps whole identifiers.
