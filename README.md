# req — Git-Native Requirement Traceability Tool

**`req`** is a lightweight, CLI-first requirement management tool for safety-critical and
embedded systems engineering. It bridges the gap between heavy requirement tools (DOORS,
Polarion) and modern developer workflows (Git, CI, AI coding assistants).

Requirements are treated as code: versioned, diffable, and mergeable.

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
- **AI Output Integrity** — Static triviality detection, LLVM coverage mapping, mutation
  score correlation, acceptance-criterion linkage, and author independence checks catch
  AI-generated implementations that satisfy metrics without real functionality.
- **Safety-Standard Ready** — Built for ISO 26262, DO-178C, and IEC 61508 workflows.
  Strict mode (`--strict`) exits non-zero on any warning for CI enforcement.
- **ReqIF Interoperability** — Import/export for DOORS and Polarion via the ReqIF adapter.
- **Modular Qualified Architecture** — `req_lib` (qualified kernel) / `req_engine`
  (qualified business logic) / `req_cli` / `req_mcp` / `req_host` (Git host adapters,
  the only network access) separation minimises certification scope.
- **Single Binary** — Written in Rust. Fast, offline-capable, no runtime dependencies.

---

## Installation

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
```

---

## Command Reference

| Command | Description |
| --- | --- |
| `init` | Initialise a new requirements project |
| `new <type> <title>` | Create a new HLR, LLR, or TST requirement |
| `scan [--clear]` | Scan source code for `REQ:` / `VERIFIES:` tags |
| `import <dir>` | (Re-)load requirement Markdown files into the cache |
| `import-ai <file>` | Import AI-generated suggestions (forced `draft` status) |
| `import-reqif <file>` | Import from ReqIF (requires `reqif` feature) |
| `export --format <fmt>` | Export as `json` or `markdown`; `--id` for single requirement |
| `export-reqif` | Export to ReqIF format |
| `list [--type] [--status]` | List requirements, filterable by type and status |
| `trace <ID>` | Show full traceability tree for a requirement |
| `coverage` | HLR/LLR implementation and test coverage statistics |
| `gaps` | All traceability gaps (HLR without LLR, LLR without code, etc.) |
| `check [--strict]` | Validate all links; exits 1 on warnings in strict mode |
| `impact <ID>` | Impact analysis — what else is affected by this change |
| `remove <ID>` | Remove a requirement file and purge its cache entries |
| `confirm <ID>\|--all` | Re-confirm parent links after a parent changed (clears suspect links) |
| `pull [ID]` | Pull upstream baselines into `requirements/external/` |
| `publish` | Write the trace bundle for the level above |
| `collect [ID]` | Collect downstream trace bundles |
| `approvals --host github\|gitlab` | Show approvals of the changes since the last bundle |
| `migrate` | Upgrade requirement files to the current schema version |
| `check-provenance` | List requirement files without `tool_version` (written outside the tool); `-f json` for audit, fails with `--strict` |
| `hooks install\|uninstall` | Manage the Git pre-commit traceability hook |
| `ci <type>` | Generate CI workflow files (GitHub Actions, GitLab CI, …) |
| `audit <subcommand>` | AI output integrity auditing (see below) |

### Audit Subcommands

```text
req audit triviality [--id LLR-XXXX]    # Static hollow-body detection
req audit criteria <LLR-XXXX>           # Acceptance-criterion linkage report
req audit mutation <report.json>         # Correlate cargo mutants --json output
req audit coverage <report.json>         # Correlate cargo llvm-cov --json output
req audit export-context <LLR-XXXX>     # Export full LLM-reviewable audit bundle
req audit independence [--id LLR-XXXX]  # Check impl/test author independence via git blame
```

### Global Options

| Option | Description |
| --- | --- |
| `--base <DIR>` | Override project root (default: current directory) |
| `--format text\|json` | Output format for all commands |
| `--strict` | Exit 1 on warnings |
| `--wait <seconds>` | Wait for a locked `cache.db` before failing (useful when MCP server is running) |

---

## AI Integration via MCP Server

`req-mcp-server` exposes all engine operations to AI coding assistants over the Model
Context Protocol (stdio transport). Configure it in `.mcp.json`:

```json
{
  "mcpServers": {
    "req": {
      "command": "/path/to/req-mcp-server",
      "env": { "REQ_BASE": "/path/to/your/project" }
    }
  }
}
```

Available MCP tools: `req_init`, `req_scan`, `req_list`, `req_create_requirement`,
`req_remove`, `req_import`, `req_import_ai`, `req_export`, `req_trace`, `req_impact`,
`req_coverage`, `req_gaps`, `req_check`, `req_check_provenance`, `req_diff`,
`req_migrate`, `req_pull`, `req_publish`, `req_collect` and the `req_audit_*` tools
(`triviality`, `criteria`, `mutation`, `coverage`, `export_context`, `independence`).

AI assistants propose, people decide: via MCP, requirements are created and
imported as `draft` only, only drafts can be removed, and parent links cannot
be confirmed (see [Human Decisions and AI Assistants](#human-decisions-and-ai-assistants)).

---

## Project Structure

```text
my-project/
├── .req/
│   ├── config.toml        # Language patterns, excludes, adapter profiles
│   └── cache.db           # Rebuildable SQLite index (gitignored)
├── requirements/
│   ├── hlr/               # High-Level Requirements
│   │   └── HLR-0001.md
│   ├── llr/               # Low-Level Requirements
│   │   └── LLR-0001.md
│   └── tst/               # Test Requirements
│       └── TST-0001.md
├── src/
│   └── motor.c            # Source with inline REQ: tags
└── tests/                 # Test files with VERIFIES: tags
```

---

## Requirement Format

```yaml
---
id: LLR-0001
type: llr
parent: HLR-0001          # or a list: parent: [HLR-0001, HLR-0002]
status: approved          # draft → approved → deprecated | rejected
---

## Description

The ADC shall sample the motor current at 10 kHz with a tolerance of ±1%.

## Acceptance Criteria

- [ ] Sampling rate is 10 kHz ± 1%
- [ ] Jitter does not exceed 5 µs
```

Tag the implementing function:

```c
// REQ: LLR-0001
void init_adc_sampling() { ... }
```

Tag the verifying test:

```rust
// VERIFIES: TST-0001
#[test]
fn test_adc_sampling_rate() { ... }
```

---

## Requirement Kinds

By default a project has three kinds: `HLR` → `LLR` → `TST`. A project can
define its own hierarchy of any depth in `.req/config.toml`:

```toml
[[kinds]]
prefix = "SYS"
name   = "System Requirement"

[[kinds]]
prefix  = "SUB"
parents = ["SYS"]

[[kinds]]
prefix  = "SW"
parents = ["SUB"]

[[kinds]]
prefix  = "VT"
role    = "verification"
parents = ["SW"]
```

- `prefix` — uppercase letters; IDs become `SYS-0001`, files live in
  `requirements/sys/`.
- `parents` — the kinds a parent may have. `req check` reports a parent of
  any other kind.
- `role` — `requirement` (default) or `verification`.

The structural role follows from the parent rules: a kind without parents is
top level, a kind that is refined further is intermediate, and a kind that is
not refined by any other kind is implemented in code. Gaps, coverage and
`req check` apply the matching rules to every kind. Invalid definitions
(duplicate or malformed prefixes, unknown parents, cycles) stop `req` with an
explanatory error.

---

## Namespaced IDs

A project can declare its own namespace in `.req/config.toml`:

```toml
project_id = "BMS"
```

IDs may then be written qualified, e.g. `parent: BMS:HLR-0001` or
`// REQ: BMS:LLR-0007`. The local namespace resolves to the local requirement
and unqualified IDs keep working. References to other namespaces (e.g.
`SYS:HLR-0001`) are reported by `req check` until upstream baselines make them
known. With a `project_id`, exports (JSON, Markdown, AI context, ReqIF) write
every local ID qualified; importing them again yields the local IDs.

## Upstream Baselines

A component can trace to the requirements of the level above. Declare the
upstream (a local path: submodule, subtree or CI checkout) in
`.req/config.toml`; the upstream must declare the matching `project_id`:

```toml
project_id = "BMS"

[[upstream]]
id     = "SYS"
source = "../system-reqs"
```

`req pull` copies the upstream's approved and deprecated requirements byte for
byte into `requirements/external/SYS/` and records the upstream commit and a
BLAKE3 hash per file plus a content hash (IDs, titles, texts, statuses) in
`.req/upstream.lock`. Commit both. Local requirements
can then use `parent: SYS:HLR-0001`; when a later pull changes that
requirement, its local children become suspect. `req check` fails if
`requirements/external/` no longer matches the lock, and external requirements
are read-only. `req pull` also brings the baselines the upstream pulled itself (marked
`via` in the lock), so `req trace` shows the path up to the root across all
levels, e.g. `root path: TOP:HLR-0001 → SYS:LLR-0001 → LLR-0001`.
`req pull` refuses an upstream with uncommitted changes unless
`--allow-dirty` is given, and never accesses the network.

## Trace Bundles

`req publish` reports a project's requirements and evidence to the level
above as a deterministic JSON file, by default `.req/bundle/<project_id>.json`:

```bash
req publish                                   # requires project_id
req publish --evidence target/junit.xml       # reference test reports by hash
req -f json publish                           # summary for CI
```

The bundle contains every local requirement (qualified ID, kind, status,
title, text, content hash, parents with the recorded parent hashes, code
references and the files verifying it), the coverage figures, the commit, the
baseline hash of every pulled upstream and, per `[[downstream]]` entry, the
BLAKE3 hash of that node's bundle:

```toml
[[downstream]]
id     = "CELL"
bundle = "../cell-sw/.req/bundle/CELL.json"
```

The same repository state always produces the same bytes (no timestamps,
sorted content, `/` paths, normalised line endings). `commit` is the latest
commit on the current branch (`--first-parent`) that changed anything other
than the bundle file, so the bundle can be committed and stays current.
`req publish` refuses uncommitted changes unless `--allow-dirty` is given, and
refuses an upstream baseline that does not match `.req/upstream.lock`. A
bundle is referenced by the BLAKE3 hash of its file.

### Bundle format (`bundle_version` 4)

A bundle is one JSON object; fields appear in this order. Readers reject any
other `bundle_version` and unknown fields; a new version is introduced for
every format change (LLR-0014).

| Field | Content |
| --- | --- |
| `bundle_version` | format version, currently `4` |
| `project_id` | namespace of the publishing node |
| `tool_version` | version of `req` that wrote the bundle |
| `kinds` | the node's `[[kinds]]` (empty: built-in HLR/LLR/TST) |
| `commit` | latest first-parent commit that changed anything but the bundle; `null` outside Git |
| `dirty` | `true` if published with `--allow-dirty` from uncommitted changes |
| `upstream[]` | per pulled upstream: `id`, `commit`, `dirty`, `baseline` (hash over file hashes), `content` (hash over the content hashes) |
| `downstream[]` | per collected downstream: `id`, `bundle` (BLAKE3 of its file), `commit` |
| `evidence[]` | per `--evidence` file: `path`, `hash` |
| `requirements[]` | per local requirement: `id` (qualified), `kind`, `status`, `title`, `text`, `hash` (content hash), `parents` (parent → recorded hash or `null`), `code_refs[]` (`file`, `line`, `line_end`, `symbol`), `verified_in[]`, `deep` (`covered`, `missing[]` with `path` and `reason`: `not_refined`, `not_implemented`, `not_verified`) |
| `coverage` | the figures of `req coverage` |
| `approvals` | optional: `host`, `repository`, `from`, `to`, `changes[]` (`commit`, `change`, `title`, `author`, `approvers`, `merged_by`, `merged_at`, `findings`: `no_review`, `not_approved`, `self_approved`) |

## Collecting Downstream Bundles

The level above runs `req collect`: it checks each `[[downstream]]` bundle and
copies it byte for byte to `.req/downstream/<ID>.json`, recording its hash in
`.req/downstream.lock`. Commit both — accepting new evidence is a reviewed
change, and `req publish` references the collected copies.

A bundle is rejected if it is for another `project_id`, does not trace to this
project, or names a local parent that does not exist. A bundle built against
an older baseline of this project is reported (compared by content, so a
re-confirmed link upstream alone does not count), and so is every downstream
requirement that refines an outdated version of its parent:

```bash
req collect                        # all downstreams, or `req collect CELL`
req check --fail-on outdated       # fail while downstream links are outdated
req coverage                       # adds "Across levels"
req gaps                           # lists the paths that are not covered
```

A requirement counts as covered across levels only if every refinement path
down to the leaves is implemented and verified. Each bundle records this per
requirement, so every level aggregates the levels below it and needs only the
bundles of its direct downstreams. `req gaps` shows the missing path, e.g.
`HLR-0001 → SYS:LLR-0001 → SUB:LLR-0001 → COMP:LLR-0001: not verified`, and
`req trace` lists collected requirements as children of their local parents.
A local requirement refined downstream needs no local code.

## Approval Evidence

Approvals live in the Git host's database, not in Git. `req publish` can copy
them into the bundle for the changes since the previous bundle:

```bash
req approvals --host github                # show: request, author, approvers, findings
req publish --approvals github             # record them in the bundle
req publish --approvals gitlab --since v1.2 --repo group/project
req check --fail-on unapproved             # fail on findings in the committed bundle
```

The range runs from the commit of the bundle committed at `HEAD` (or
`--since`) to the bundle's commit along `--first-parent`, so each merged pull
or merge request is one entry; commits that only add the bundle are skipped.
Per change the bundle records commit, request, title, author, approvers,
`merged_by` and `merged_at`, and these findings:

| Finding | Meaning |
| --- | --- |
| `no_review` | committed without a merged pull/merge request (direct push) |
| `not_approved` | merged without approval |
| `self_approved` | approved only by its author |

The data is fetched by `req_host` through `gh api` or `glab api`, which handle
authentication (`GH_TOKEN` / `GITLAB_TOKEN`); the qualified core never accesses
the network, and the MCP server does not offer this command. Run it on the
main branch after merging, e.g. in GitHub Actions:

```yaml
- run: req publish --approvals github
  env:
    GH_TOKEN: ${{ github.token }}
```

### Recommended Host Settings

`req` reports what the host allowed; the host must enforce the rules:

- **Protected branches** — no direct pushes or force pushes to the main
  branch; changes only through pull/merge requests with the CI checks
  (including `req check --fail-on suspect`) required to pass.
- **Approval rules** — at least one approval; dismiss (GitHub) or remove
  (GitLab) approvals when new commits are pushed; on GitLab enable *Prevent
  approval by author* and *Prevent approvals by users who add commits*.
- **CODEOWNERS** — require code-owner review and assign the requirement
  levels to their owners, e.g.

  ```text
  /requirements/hlr/   @org/system-engineers
  /requirements/llr/   @org/software-leads
  /.req/               @org/requirements-admins
  ```

- **Merge commit template (GitLab)** — keep the approvers in Git history as
  well, e.g. `%{title}` … `Approved-by: %{approved_by}` … `Merge request:
  %{reference}`.

## Human Decisions and AI Assistants

Decisions about requirements are made by people. `req` treats as a decision:
a new requirement that is not `draft`, a status change, a content change of
an approved requirement, a re-confirmed parent link, the removal of a
requirement that is not `draft`, a pulled upstream baseline or collected
downstream bundle, and a change of `.req/config.toml`.

| Who | Responsibility |
| --- | --- |
| **`req check --diff`** | lists every decision of a change in a *Decisions* section (JSON: `decisions`); `req ci` puts it in the job summary (GitHub) or job log (GitLab) of each pull/merge request |
| **MCP interface** | AI assistants can only propose: `draft` creation and import, removal of drafts, no confirmation |
| **Git host** | enforces: protected branches, required review, CODEOWNERS (see [Recommended Host Settings](#recommended-host-settings)) |

```text
Decisions (2) — to be reviewed by a person:
  status     LLR-0047  draft → approved
  confirmed  TST-0027  link to LLR-0006 re-confirmed
```

In production, isolate AI assistants from the command line, the shell and
the repository files and give them the MCP server only; then the MCP
restrictions bind them. An assistant with shell access can run the CLI or
edit files — there, required review on the Git host is the barrier, and the
decision report shows the reviewer exactly what is being decided.

## Suspect Links

When a child is created or imported, `req` records the content hash of each
parent (title, text, status) in the child's frontmatter:

```yaml
parent: HLR-0001
parent_hashes:
  HLR-0001: 3f2a9c1d4e5b6a7c
```

If the parent changes later, the child is *suspect*: `req gaps` lists it and
`req check` warns (fails with `--strict`) until someone reviews the child and
runs `req confirm <ID>`. Only the `parent_hashes` block changes, so the review
shows up as a small, explicit Git diff. Links recorded before this feature are
listed as *unconfirmed* by `req gaps`; `req confirm --all` records the current
state for all of them.

## Reviewing Requirement Changes in CI

`req check --diff <git-ref>` compares the requirement files with a Git
reference (read-only, local `git`) and lists status transitions, added and
removed requirements, content changes to approved requirements, and the source
files changed in the same change set. `--fail-on` turns rules into a failing
exit code without `--strict`:

```bash
req check --fail-on suspect                     # block while parent links are suspect
req check --diff origin/main \
          --fail-on approval-with-code          # approvals must not ship with code
req -f json check --diff origin/main            # machine-readable for CI
```

---

## Adapter Support

| Adapter | Status | Description |
| --- | --- | --- |
| **Markdown** | Implemented | Native format — human-readable, Git-diffable |
| **JSON** | Implemented | CI pipelines and AI export |
| **ReqIF** | Implemented | Import/Export for DOORS/Polarion (build with `--features reqif`) |
| **Jira** | Future | Issue sync |

---

## License

Licensed under MIT OR Apache-2.0.
