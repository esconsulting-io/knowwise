# Upgrading to 0.4.0

KnowWise 0.4.0 changes the index. An index written by 0.3.0 or earlier cannot be searched or updated in place. Rebuild it.

## What you run

From the folder that contains `.knowwise`:

```bash
knowwise up --rebuild
```

`--rebuild` deletes the old index data and indexes the folder from scratch. There is no in-place upgrade. On a tree of about 10,000 small files that takes roughly the same time as the first `knowwise up` (about 7 seconds on a 4-core container).

Use the same indexing options as the old build if you want to keep its scope. For example, repeat `--hidden`, `--types`, or any ignore settings you passed to `up`. The rebuild uses the options on the new command.

If you keep the index somewhere else, preserve its `--index-dir` argument or `KNOWWISE_INDEX_DIR` environment value. Pass the source folder as the positional argument to `up`. This example keeps an external index and includes hidden files:

```bash
knowwise --index-dir /var/indexes/notes up --rebuild --hidden ~/notes
```

## What you see if you skip that

Search, `cat`, `find`, and `up` without `--rebuild` stop with exit code 4. On a terminal the error is:

```text
index at <path> was built by an older KnowWise (format 3). Run: knowwise up --rebuild [<path>]
```

When the output is JSON, or when an MCP tool hits the same index, the body is `knowwise.error/v1`:

```json
{
  "schema": "knowwise.error/v1",
  "error": "incompatible_index",
  "message": "index at <path> was built by an older KnowWise (format 3). Run: knowwise up --rebuild [<path>]",
  "hint": "Run: knowwise up --rebuild [<path>]"
}
```

`<path>` in the message is the index directory. The path in the command is the folder that was indexed. When the error suggests a rebuild for an external index, add the index location and any original indexing options as shown above.

A *newer* index than this binary understands is also exit 4, and is never rebuilt.

## What stays automatic

A fingerprint change inside format 4 still rebuilds on the next `up`, as 0.3.0 did for a tokenizer or chunk-size change. That covers a later tweak to boosts or to the scanner version. Pass `--no-auto-rebuild` to keep the error instead. The format bump itself, from 3 to 4, does not use that automatic path.

## What else changes for callers

- MCP gains `find_symbol` and `outline`. `search` accepts `lang`, `kind`, and `context_lines`. `cat` accepts `path::Class.method`.
- Search JSON (`knowwise.search/v1`) may include `symbol`, `kind`, `language`, `signature`, and `symbol_source` on a hit. Older fields are unchanged. Prose hits omit the new fields.
- CSV and TSV files are indexed with the code analyzer as well as the English stemmer. Their type names stay `csv` and `tsv`.
- The minimum Rust version is still 1.89.

The design of the new index is in [code-search.md](code-search.md). The release notes are in [CHANGELOG.md](../CHANGELOG.md).
