# Security policy

## Supported versions

Security fixes are made on the latest release. KnowWise is pre-1.0, so older minor versions are not patched.

## Reporting a vulnerability

Please do not report security problems in public issues.

Report them privately through GitHub: on the repository's **Security** tab, choose **Report a vulnerability**. Include the version (`knowwise version`), your platform, and the steps or a file that reproduces the problem.

You should get an acknowledgement within a few business days. We will keep you updated while we work on a fix, and we will credit you in the advisory unless you ask us not to.

## Scope

KnowWise reads untrusted files from disk, so these are in scope:

- A crafted file that crashes, hangs, or exhausts memory past the per-file limits, or that escapes the extractor's panic handling.
- A path, symlink, or `--index-dir` that makes KnowWise read or write outside the indexed folder or its index directory.
- A file matching the default secret patterns (`.env`, `*.pem`, `id_rsa*`, `credentials*.json`, and the rest listed by `knowwise formats`) being indexed without being re-included.
- The MCP `extract` tool reading a file it should refuse.
- `knowwise mcp` opening a network listener.

The secret-like files in `fixtures/corpus` are synthetic test data, not leaked credentials.
