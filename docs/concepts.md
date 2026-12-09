# Concepts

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

## Fulfilment

Every requirement has one fulfilment state, with the reasons that lead to it
(`req_list` via MCP, the colours of [`req-gui`](gui.md)):

| State | Meaning |
| --- | --- |
| `fulfilled` | everything its kind expects is there: children (HLR), code and a verifying test (LLR), a verifying test of itself or its parent (TST) |
| `partial` | something is there, something is missing or must be reviewed — e.g. code without test, a suspect or unconfirmed parent link, or `draft` |
| `missing` | nothing of what its kind expects is there |
| `retired` | `deprecated` or `rejected`; expects nothing |

A requirement refined in a downstream repository is judged by its coverage
across levels.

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
