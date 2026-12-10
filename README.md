# req — Git-Native Requirement Traceability Tool

**`req`** is a lightweight, CLI-first requirement management tool for safety-critical and
embedded systems engineering. It bridges the gap between heavy requirement tools (DOORS,
Polarion) and modern developer workflows (Git, CI, AI coding assistants).

Requirements are treated as code: versioned, diffable, and mergeable.

![req demo: a requirement changes, its child becomes suspect, a person confirms, the pull request shows the decisions](demo/demo.gif)

The demo is scripted in [`demo/demo.sh`](demo/demo.sh); run it yourself with
`bash demo/demo.sh` (needs `req` and `git`).

---

## Key Features

- **Git-Native Storage** — Requirements live as Markdown files in your repository. No
  database server, no vendor lock-in. The SQLite cache is a rebuildable performance layer.
- **Inline Code Traceability** — Tag source code with `// REQ: LLR-XXXX`. The scanner
  stores file, line range, and symbol for every tag.
- **Full V-Model Traceability** — HLR → LLR → Code → TST chain with gap detection,
  impact analysis, and coverage reporting.
- **AI-Ready via MCP** — Ships an MCP server (`req-mcp-server`) that exposes all engine
  operations to AI coding assistants (Claude Code, GitHub Copilot, etc.) over stdio.
  Assistants propose (drafts, change proposals); people decide.
- **Graphical Interface** — `req-gui` shows the requirement tree with fulfilment colours,
  reviews suspect links and proposals as diffs, edits requirements and pulls, collects
  and publishes across repositories; search, impact, Git history, import/export, audits
  and CI setup cover what the CLI does — every decision behind a dialog.
- **AI Output Integrity** — Static triviality detection, LLVM coverage mapping, mutation
  score correlation, acceptance-criterion linkage, and author independence checks catch
  AI-generated implementations that satisfy metrics without real functionality.
- **Safety-Standard Ready** — Built for ISO 26262, DO-178C, and IEC 61508 workflows.
  Strict mode (`--strict`) exits non-zero on any warning for CI enforcement.
- **ReqIF Interoperability** — Import/export for DOORS and Polarion via the ReqIF adapter.
- **Modular Qualified Architecture** — `req_lib` (qualified kernel) / `req_engine`
  (qualified business logic) / `req_cli` / `req_mcp` / `req_gui` / `req_view` /
  `req_reqif` (ReqIF via Python) / `req_host` (Git host adapters, the only network
  access) separation minimises certification scope; the qualified core has no
  Python binding and no network access.
- **Single Binary** — Written in Rust. Fast, offline-capable, no runtime dependencies.

---

## Installation

Pre-built binaries (`req`, `req-mcp-server`, `req-gui`) for Linux and
Windows (x86_64) are attached to the
[releases](https://github.com/twuerfl/req/releases); see the
[changelog](CHANGELOG.md) for the variants and what the `full` variant needs.
From [crates.io](https://crates.io/crates/req-trace) (builds `req` and needs Rust):

```bash
cargo install req-trace                 # req
cargo install req_mcp                   # req-mcp-server
```

To build from source:

```bash
# Build from source (requires Rust)
git clone https://github.com/twuerfl/req.git
cd req
cargo build --release
# Binaries: target/release/req  and  target/release/req-mcp-server
```

Optional features: `--features git` (author independence audit) and
`--features reqif` (ReqIF import/export; requires Python with `pip install "reqif==0.1.1"`).
If PyO3 picks the wrong interpreter, set `PYO3_PYTHON` to the path of your
`python` executable, e.g. on Windows (PowerShell):

```powershell
$env:PYO3_PYTHON = "C:/Program Files/Python313/python.exe"
```

---

## Quick Start

```bash
# 1. Initialize the requirement structure
req init

# 2. Create requirements
req new hlr "Motor Current Measurement"           # → requirements/hlr/HLR-0001.md
req new llr "ADC Sampling Rate" --parent HLR-0001 # → requirements/llr/LLR-0001.md

# 3. Tag your source code
# src/adc.c
// REQ: LLR-0001
void init_adc_sampling() { ... }

# 4. Scan and validate
req scan
req coverage
req check --strict

# 5. Trace a requirement
req trace LLR-0001

# 6. Find gaps
req gaps

# 7. Or browse, review and edit in the window
req-gui
```

---

## Graphical Interface

`req-gui` shows the requirement tree coloured by fulfilment, reviews suspect
links and change proposals (for example from an AI assistant) as diffs, edits
requirements and pulls, collects and publishes across repositories. Search
and filters, impact analysis, the Git history of each requirement, import and
export, audits and CI setup bring it level with the CLI — every decision
behind a dialog, and nothing committed without you.

![req-gui review: suspect links and an AI change proposal as diffs, with the decision report](docs/images/gui-review.png)

See [docs/gui.md](docs/gui.md).

---

## Documentation

| Topic | Document |
| --- | --- |
| Requirement format, kinds, namespaces, suspect links | [docs/concepts.md](docs/concepts.md) |
| Commands, global options, adapters | [docs/commands.md](docs/commands.md) |
| Upstream baselines, trace bundles, downstream collection, approval evidence | [docs/multi-repo.md](docs/multi-repo.md) |
| Reviewing requirement changes in CI | [docs/ci-and-review.md](docs/ci-and-review.md) |
| MCP server, human decisions and AI assistants | [docs/ai-assistants.md](docs/ai-assistants.md) |
| Graphical interface `req-gui` | [docs/gui.md](docs/gui.md) |

---

## License

Licensed under MIT OR Apache-2.0.
