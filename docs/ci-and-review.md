# CI and Review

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

The *Decisions* section of `req check --diff` and the division of
responsibility between tool, MCP interface and Git host are described in
[AI Assistants](ai-assistants.md#human-decisions-and-ai-assistants); the
recommended host settings in
[Multi-Repository Traceability](multi-repo.md#recommended-host-settings).
