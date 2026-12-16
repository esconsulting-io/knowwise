# Using KnowWise over MCP

`knowwise mcp` serves one local index over standard input and output. Run `knowwise up` on the folder before connecting a client. Pass absolute paths to the client so its working directory can differ from yours.

If the index lives outside the source folder, point the client at that index. For example, after `knowwise --index-dir /absolute/path/to/index up /absolute/path/to/project`, configure the server as:

```json
{
  "command": "knowwise",
  "args": ["--index-dir", "/absolute/path/to/index", "mcp"]
}
```

## Pick the tool for the question

| Tool | Input | Behavior |
| --- | --- | --- |
| `search` | `{"query":"checkout","limit":10}` | Ranked keyword search. It checks for updates and, when needed, tries to refresh before searching. Inspect `refresh` and `stale` in the result. |
| `find_symbol` | `{"name":"Cart.checkout","lang":"python"}` | Finds definitions already in the index. Run `index` first if a newly added definition is missing. |
| `outline` | `{"path":"shop.py"}` | Reads one file relative to the indexed root and returns the scanner's symbol list. |
| `cat` | `{"reference":"shop.py::Cart.checkout"}` | Reads the matched indexed passage. |
| `extract` | `{"path":"guide.txt"}` | Extracts one file inside the indexed tree. |
| `status` | `{}` | Reports index counts and freshness. |
| `index` | `{}` | Performs an incremental update using the options from the last build. |

For example, call `find_symbol` to locate a definition and use the returned path and symbol with `cat`. Run `outline` if you know the file and want its list of definitions.

A failed tool call can return a regular MCP result with `isError: true`. Inspect its `knowwise.error/v1` body for the machine-readable `error`, a message, and any recovery hint. This is distinct from a JSON-RPC error. See [the design notes](design.md#mcp) for details.
