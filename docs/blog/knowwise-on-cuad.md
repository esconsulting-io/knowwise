# KnowWise on CUAD: 510 contracts, one binary, a page number on every quote

We pointed the KnowWise v0.1.0-rc.1 binary at [CUAD v1](https://zenodo.org/records/4595826), the public corpus of 510 commercial contracts from The Atticus Project. No server, no embeddings, no model inside the index. On a 4-core Linux machine the cold index finished in under three minutes. A search returned a passage, a file, and a page. An agent connected over MCP then quoted the clause.

CUAD is a legal-review benchmark: each contract is a PDF, with a plain-text twin, and the questions are the kind a lawyer asks of a folder. "Where is indemnification?" "Who can terminate for convenience, and on what notice?" The files are messy in the ordinary way. Extensions are `.pdf` and `.PDF`. Clauses break across lines. A few pages have no text layer.

## Index the folder

The command was the whole unzipped directory, PDFs, text, the CUAD JSON, and the clause spreadsheet:

```bash
knowwise up /path/to/CUAD_v1
```

We deleted `.knowwise` first, so each run started cold, and timed it with `/usr/bin/time -v`. `nproc` was 4.

| run | real | user | sys | peak RSS |
| --- | ---: | ---: | ---: | ---: |
| 1 | 2:33 | 74.3 s | 141.4 s | 553 MiB |
| 2 | 2:48 | 80.9 s | 150.8 s | 551 MiB |

KnowWise saw 1,051 files and indexed 1,023 of them: 510 PDFs, 512 text files, and 1 CSV, in 35,541 chunks. Zero files failed. The 28 Excel label reports were skipped, because spreadsheets are not a supported type. Three PDFs indexed with a warning that one or more pages had no text layer. The index lives in `CUAD_v1/.knowwise`. Nothing left the machine.

## Ask it like a person

Queries are keywords. There is no phrase syntax, so quotes do not change the search. `knowwise search "termination for convenience"` and `knowwise search termination for convenience` returned the same hits. A terminal prints a score, the path, and a snippet. The page is on the hit. These are the top results, trimmed only where the snippet is a single long line.

**`knowwise search indemnification`**

The word appears everywhere in this corpus, including the JSON and CSV that repeat every clause, so those files outrank the contracts.

| score | file | page | snippet |
| ---: | --- | ---: | --- |
| 5.772 | `CUAD_v1.json` | | …the indemnification obligations of PaperExchange under section 12.4(c) and of VerticalNet under section 12.5(c)… |
| 5.771 | `master_clauses.csv` | | …the indemnification obligations of Neoforma under section 15.4(c) and of VerticalNet under section 15.5(c)… |
| 5.683 | Innoviva collaboration agreement (PDF) | 7 | Article 12, Indemnification: by GSK, by Theravance, procedure, notice, defense, insurance |
| 5.616 | `CUAD_v1.json` | | …any party seeking indemnification under Article 12 will promptly notify the indemnifying party… |
| 5.584 | `master_clauses.csv` | | …the indemnification obligations of PaperExchange under section 12.4(c)… |

The first contract page in the list is a table of contents. That is what the PDF says on page 7. KnowWise did not invent a clause to fill it in.

**`knowwise search "termination for convenience"`**

Here the top of the list is the clause itself.

| score | file | page | snippet |
| ---: | --- | ---: | --- |
| 8.647 | Elandia outsourcing agreement (PDF) | 34 | The BSP may terminate for convenience at any time by giving Datec at least 6 months' prior written notice. |
| 8.312 | Tricity Bank outsourcing agreement (text) | | …an early termination fee ("Termination for Convenience Fee")… |
| 8.230 | Elandia outsourcing agreement (text) | | …at least 6 months' prior written notice… |
| 8.039 | Coherus development agreement (text) | | Licensee may terminate for convenience upon eighteen (18) months' advance written notice to Bioeq. |
| 7.873 | Tricity Bank outsourcing agreement (PDF) | 12 | Customer may terminate upon at least one (1) year's written notice, and pays an early termination fee. |

Same contract, PDF and text, both retrieved. The notice periods, six months, eighteen months, and one year, are in the snippet, not in a summary written beside it.

## Hand the same index to an agent

`knowwise mcp` serves that index over stdin and stdout. We registered it with [OpenCode](https://opencode.ai) as a local MCP server and asked three questions through `openrouter/anthropic/claude-haiku-5.5`. The key stayed in the environment. The config was only this:

```json
{
  "mcp": {
    "servers": {
      "knowwise": {
        "type": "local",
        "command": ["knowwise", "--root", "/path/to/CUAD_v1", "mcp"],
        "codemode": false
      }
    }
  }
}
```

OpenCode called `search`, then `cat` on the hit ids, and `extract` when a snippet stopped before the sentence it needed. Each answer named the file and the page.

**Which contracts require the distributor to indemnify the supplier?** Six agreements in the top hits do, and the model quoted them. In the Zogenix distributor agreement, section 11.1 on page 46, the distributor indemnifies Zogenix. In the Innerscope / Erchonia agreement, section 11(c) on page 5, the distributor indemnifies Erchonia. In the Hyperion exclusive distributor agreement, section 9.3 on pages 7–8, the distributor indemnifies the developer. The model said this was the top of the ranking, not every contract in the folder.

**Which contracts allow termination for convenience, and on how much notice?** Fifteen clauses, each checked with `cat`. Coherus / Bioeq, page 33, eighteen months. Elandia, page 34, six months, and either party may use it. Liquidmetal, page 11, and Sonos, page 23, both 180 days. Tricity, page 12, one year plus a fee. The PDF search had thousands of hits. The answer covers the ones it opened.

**Where is a non-compete, and how long does it run?** `cat` stopped short of the operative sentence, so the model called `extract` on the two PDFs and read the page. Western Copper, section 2.1 on page 3, covenants not to mine in the agreed area for two years after May 3, 2006. Quaker Chemical, section 1(b) on page 3, runs from the effective date until two years after the closing date. The closing date is defined in a purchase agreement that is not in this folder, and the answer says so.

## What this is

KnowWise is a local BM25 index with a page on every hit. It is fast enough to put in front of an agent, and the agent can quote the file instead of recalling a contract it has never opened. It is not a legal opinion, and a keyword ranking is not a complete review: a common word floats the JSON and the CSV above the PDFs, and a table of contents can outrank the clause it points at. The next search, or `knowwise cat` on the hit, is how you read the sentence itself.
