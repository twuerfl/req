# Commands

## Command Reference

| Command | Description |
| --- | --- |
| `init` | Initialise a new requirements project |
| `new <type> <title>` | Create a new HLR, LLR, or TST requirement |
| `scan [--source <dir>]` | Scan source code for `REQ:` / `VERIFIES:` tags (`check`, `gaps`, `coverage`, `trace`, `impact` and `list` scan first themselves) |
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
| `approve <ID>` | Approve a `draft` requirement |
| `proposals` | List the open change proposals (target, origin, stale or not) |
| `proposal show <P>` | Show a proposal as a diff, coloured like `git diff` |
| `proposal accept <P> [--force]` | Apply a proposal (`--force`: also if its requirement changed since) and remove it |
| `proposal reject <P>` | Remove a proposal; the requirement stays unchanged |
| `pull [ID]` | Pull upstream baselines into `requirements/external/` |
| `publish` | Write the trace bundle for the level above |
| `collect [ID]` | Collect downstream trace bundles |
| `approvals --host github\|gitlab` | Show approvals of the changes since the last bundle |
| `migrate` | Upgrade requirement files to the current schema version |
| `check-provenance` | List requirement files without `tool_version` (written outside the tool); `-f json` for audit, fails with `--strict` |
| `hooks install\|uninstall` | Manage the Git pre-commit traceability hook |
| `ci <type>` | Generate CI workflow files (GitHub Actions, GitLab CI, …) |
| `audit <subcommand>` | AI output integrity auditing (see below) |

The window application `req-gui [DIR]` is described in [gui.md](gui.md).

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
| `--format text\|json` | Output format; a command without JSON output refuses `json` with an error (`export` and `import` have their own `--format`) |
| `--strict` | Exit 1 on warnings |
| `--wait <seconds>` | Wait for a locked `cache.db` before failing (useful when MCP server is running) |

## Adapter Support

| Adapter | Status | Description |
| --- | --- | --- |
| **Markdown** | Implemented | Native format — human-readable, Git-diffable |
| **JSON** | Implemented | CI pipelines and AI export |
| **ReqIF** | Implemented | Import/Export for DOORS/Polarion (build with `--features reqif`) |
| **Jira** | Future | Issue sync |
