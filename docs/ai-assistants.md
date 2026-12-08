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
`req_remove`, `req_import`, `req_import_ai`, `req_export`, `req_trace`, `req_impact`,
`req_coverage`, `req_gaps`, `req_check`, `req_check_provenance`, `req_diff`,
`req_migrate`, `req_pull`, `req_publish`, `req_collect` and the `req_audit_*` tools
(`triviality`, `criteria`, `mutation`, `coverage`, `export_context`, `independence`).

AI assistants propose, people decide: via MCP, requirements are created and
imported as `draft` only, only drafts can be removed, and parent links cannot
be confirmed (see [Human Decisions and AI Assistants](#human-decisions-and-ai-assistants)).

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
