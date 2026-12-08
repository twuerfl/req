# Multi-Repository Traceability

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
