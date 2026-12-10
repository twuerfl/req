# Graphical Interface

`req-gui [DIR]` opens the req project in `DIR`; without `DIR` it opens the
current directory if it is a req project, otherwise the project opened last.
*Open project…* in the toolbar chooses another project folder (in the native
folder dialog); without any project the GUI starts with that button. It is a client of the engine like the CLI and the MCP server: every
figure, state and diff comes from the engine, and it stays outside the
qualified core.

![Dashboard: requirement tree coloured by fulfilment, coverage and gaps](images/gui-dashboard.png)

| View | Content |
| --- | --- |
| **Dashboard** | Fulfilment counts, coverage, check summary, gaps |
| **Requirement** | Fields, fulfilment with reasons, rendered text, code references (open in the editor), impact, Git history with the diff of each change, trace; *Edit* |
| **Review** | Suspect links as a diff of the parent since confirmation, change proposals with diff and rationale, decision report against a Git reference; *Confirm all…* |
| **Repositories** | Pulled upstreams, collected downstreams, coverage across levels, approval findings; *Pull*, *Collect*, *Publish* |
| **Check** | The validation report of `req check` |
| **Data** | Import JSON/Markdown (with preview), AI suggestions, export, *Migrate…*, provenance check, CI configuration and pre-commit hook |
| **Audits** | Triviality, criteria, coverage and mutation reports, independence, audit context export |

The tree on the left nests requirements under their parents and colours them
by fulfilment: green *fulfilled*, yellow *partial* (e.g. no test, suspect
link, draft), red *missing*, grey *retired*. Search and filters above it narrow
the tree; parents of matches stay visible. *Preferences* changes the colours
and the editor command (e.g. `code -g {file}:{line}`); both are stored per
user, not in the project.

The history of a requirement only reads Git (`git log --follow`,
`git show`); uncommitted changes appear on top as *Working copy*. Outside a
Git repository the detail view shows a note instead.

![Requirement detail: fulfilment with reasons, rendered text, impact and the Git history with the uncommitted change as a diff](images/gui-detail.png)

## ReqIF (full variant)

Builds with the `reqif` feature — the `full` release archives — add
*Import ReqIF…* and *Export ReqIF…*. The ReqIF file and an optional attribute
mapping (YAML) are chosen in the native file dialog. An import first shows
which requirements would be new and which would change, and runs only after
that dialog; an export writes the chosen file. Like `req`, the full `req-gui`
needs the installed Python with the `reqif` package.

## Decisions

Confirming a link (one or all), changing a status, accepting or rejecting a
proposal, removing a draft, saving settings, creating a project, importing
(JSON, Markdown, ReqIF, AI suggestions), migrating, writing a CI
configuration, installing or removing the pre-commit hook, pulling,
collecting and publishing are decisions: each runs only after a dialog that
names what is decided. They change files in the project; commit
them in a pull request, where `req check --diff` lists them for the reviewer
(see [AI Assistants](ai-assistants.md#human-decisions-and-ai-assistants)).
The GUI never commits, pushes or merges.

![Review: suspect links and a change proposal as diffs, decision report](images/gui-review.png)

If a requirement changed on disk while it was being edited, nothing is saved;
the form reloads with the file's state.

## Requirements

On Linux, `req-gui` needs `libxkbcommon-x11` (under X11) and a Vulkan or
OpenGL driver at run time; the native file and folder dialogs use
xdg-desktop-portal. The history in the detail view needs `git` on the
`PATH`; without it the view shows a note.
