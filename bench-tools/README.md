# bench-tools

Helper code for running benchmarks against KnowWise. Nothing here ships in the binary.

- [`madqa/`](madqa/README.md): an agentic harness for MADQA (OxRML/MADQA). A model calls `knowwise search` and `knowwise cat` through OpenRouter.

Secrets come from the environment (`OPENROUTER_API_TOKEN`, `HUGGINGFACE_TOKEN`). Nothing is written to disk. Downloaded data goes under `bench-tools/madqa/data/` and run output under `bench-tools/madqa/runs/`; both are git-ignored.
