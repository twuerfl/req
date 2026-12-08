# Changelog

## 0.1.0 — pre-release (2026-12-08)

First published version. It is a pre-release: the file and bundle formats
may still change before 1.0.

### Requirements and traceability
- Requirements as Markdown files in the repository; HLR → LLR → TST by
  default, or a project-defined hierarchy of kinds (`[[kinds]]`).
- Inline tags in code and tests (`REQ:`, `VERIFIES:`, `CRITERION:`);
  `scan`, `trace`, `impact`, `gaps`, `coverage`, `check`.
- Several parents per requirement; namespaced IDs (`project_id`).
- Suspect links: a changed parent marks its children until a person runs
  `req confirm`.
- `deprecated` and `rejected` requirements need no code or tests.

### Several repositories
- `req pull`: upstream baselines with lock file, including the levels above
  the direct upstream.
- `req publish`: deterministic trace bundle (format version 4) for the
  level above; `req collect`: downstream bundles with coverage across levels.
- `req approvals` / `publish --approvals github|gitlab`: approval evidence
  from the Git host.

### Review and AI assistants
- `req check --diff` lists every decision of a change (status, content of
  approved requirements, confirmations, baselines, configuration) for the
  reviewer; `--fail-on` rules for CI; `req ci` generates CI configurations.
- MCP server `req-mcp-server`: AI assistants can propose (drafts) but not
  decide (no confirmation, no status changes).
- Audits of AI output: triviality, acceptance criteria, mutation and
  coverage correlation, author independence.

### Formats
- Import and export: Markdown, JSON, AI context; ReqIF (variant `full`).

### Downloads
| Archive | Contents |
| --- | --- |
| `req-0.1.0-<platform>` | `req` and `req-mcp-server`, no optional features |
| `req-0.1.0-<platform>-full` | with author independence audit (`git`) and ReqIF |

The `full` variant needs an installed Python with the `reqif` package; it
does not start without that Python:
- **Windows:** Python 3.13 from python.org on the `PATH`, then
  `py -3.13 -m pip install "reqif==0.1.1"`.
- **Linux:** built on Ubuntu 24.04 against its system Python 3.12
  (`libpython3.12`); install `reqif==0.1.1` for that Python (e.g. in a
  virtual environment and point `PYTHONPATH` at its `site-packages`).

Linux binaries are built on Ubuntu (standard: 22.04, full: 24.04), Windows
binaries on Windows Server; x86_64 only. `SHA256SUMS` lists the checksums.
