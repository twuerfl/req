# AI Assistants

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
`req_remove`, `req_import`, `req_import_ai`, `req_propose_change`, `req_proposals`,
`req_export`, `req_trace`, `req_impact`, `req_coverage`, `req_gaps`, `req_check`,
`req_check_provenance`, `req_diff`, `req_migrate`, `req_pull`, `req_publish`,
`req_collect` and the `req_audit_*` tools (`triviality`, `criteria`, `mutation`,
`coverage`, `export_context`, `independence`). `req_list` includes each
requirement's fulfilment state, `req_gaps` the requirements without tests, and
`req_check` takes optional `fail_on` rules as `req check --fail-on` does.

AI assistants propose, people decide: via MCP, requirements are created and
imported as `draft` only, only drafts can be removed, and parent links cannot
be confirmed (see [Human Decisions and AI Assistants](#human-decisions-and-ai-assistants)).

## Change Proposals

An assistant changes an existing requirement only by proposing:
`req_propose_change` (target, new title, text, status and/or parents, and a
rationale) stores `.req/proposals/<ID>-<n>.md`; the requirement itself does
not change. A person reviews the proposal as a diff — `req proposal show`, or
the *Review* view of [`req-gui`](gui.md) — and accepts or rejects it.
Accepting applies the change with all checks of an edit, so it appears in the
decision report like any other change; a proposal whose requirement changed
since is *stale* and needs an explicit override.

## Human Decisions and AI Assistants

Decisions about requirements are made by people. `req` treats as a decision:
a new requirement that is not `draft`, a status change, a content change of
an approved requirement, a re-confirmed parent link, the removal of a
requirement that is not `draft`, a pulled upstream baseline or collected
downstream bundle, and a change of `.req/config.toml`.

| Who | Responsibility |
| --- | --- |
| **`req check --diff`** | lists every decision of a change in a *Decisions* section (JSON: `decisions`); `req ci` puts it in the job summary (GitHub) or job log (GitLab) of each pull/merge request |
| **MCP interface** | AI assistants can only propose: `draft` creation and import, change proposals, removal of drafts; no confirmation, no accepting of proposals |
| **Git host** | enforces: protected branches, required review, CODEOWNERS (see [Recommended Host Settings](multi-repo.md#recommended-host-settings)) |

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
