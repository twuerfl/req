# Changelog

## 0.3.0 — pre-release (2026-12-10)

`req-gui` now covers what the CLI does. Every decision still runs only after
a dialog.

- **Projects and settings:** *New project…* (like `req init`), *Settings*
  for `.req/config.toml` (namespace, kinds, upstreams, downstreams), the
  check report as a view, and removing draft requirements.
- **Navigation:** search and filters by kind, status and fulfilment above
  the tree; impact analysis in the detail view; *Confirm all…* for suspect
  links; code references open in the system default application or a
  configured editor command (*Preferences*, which also holds the colours).
- **Data:** import JSON and Markdown after a preview of new and changed
  requirements; AI suggestions with checkboxes, imported as drafts; export
  as JSON, Markdown or AI context; *Migrate…* and the provenance check.
- **Audits:** triviality, criteria, coverage and mutation reports,
  independence, and the audit context of a requirement as a file.
- **Setup:** GitHub Actions or GitLab CI configuration and the pre-commit
  hook. The templates moved from `req_cli::hooks` to `req_view::setup`;
  `req_cli::hooks` re-exports them and `req ci` / `req hooks` write the same
  files.
- **History:** the Git history of a requirement in the detail view, renames
  followed, uncommitted changes as *Working copy*, each change as a diff.
  Git is only read.

## 0.2.2 — pre-release (2026-12-09)

- `req-gui`: the project can be chosen in the window. *Open project…*
  opens a project folder in the native folder dialog; without a project the
  GUI starts with that button instead of failing (e.g. when started by
  double-click on Windows). The last opened project is reopened at the next
  start; a folder without `.req/` is refused with a message.

## 0.2.1 — pre-release (2026-12-09)

- `req-gui` imports and exports ReqIF (full variant): *Import ReqIF…* shows
  the new and changed requirements in a dialog before importing; files are
  chosen in the native file dialog (on Linux through xdg-desktop-portal).
- ReqIF lives in the new crate `req_reqif`, outside the qualified core:
  `req_engine` no longer contains Python bindings. `req import-reqif` and
  `req export-reqif` behave as before. In the full variant `req-gui`, like
  `req`, needs the installed Python with `reqif`.

## 0.2.0 — pre-release (2026-12-09)

### Graphical interface `req-gui`
- Requirement tree, detail with rendered Markdown and trace, dashboard with
  coverage and gaps; updates when files change.
- Fulfilment state per requirement (fulfilled, partial, missing, retired)
  in configurable colours, always also as text.
- Review: suspect links as a diff of the parent since confirmation, change
  proposals with diff, decision report against a Git reference.
- Editing and creating requirements; status changes, confirmations,
  accepting/rejecting proposals, pull, collect and publish only after a
  dialog. The GUI never commits, pushes or merges.
- Linux needs `libxkbcommon-x11` (X11) and a Vulkan or OpenGL driver at run
  time.
- The release archives contain `req-gui` next to `req` and
  `req-mcp-server`; on Windows it starts without a console window.

### Proposals and approval
- `req proposals`, `req proposal show|accept|reject`: review change
  proposals as a diff; `req approve` approves drafts.
- MCP: `req_propose_change`, `req_proposals`; `req_gaps` lists requirements
  without tests, `req_check` takes `fail_on` rules, `req_list` returns the
  fulfilment state.

### Engine and CLI
- `update_requirement` edits title, text, status and parents in place.
- `-f json` is honoured or refused, never ignored; reading commands rescan
  first; `req import` keeps its own `--format`.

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
