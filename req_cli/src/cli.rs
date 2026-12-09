//! CLI commands for the req tool.
//!
//! This module is a thin dispatch layer: parse args → call ReqEngine → format output.
//! No business logic lives here.

use clap::{Parser, Subcommand, ValueEnum};
use colored::Colorize;
use std::path::PathBuf;

use req_engine::ai_import::ImportOptions;
use req_engine::config;
use req_engine::{Error, ReqEngine, RequirementStatus};

use crate::output;

/// Git-native requirement traceability tool
#[derive(Parser, Debug)]
#[command(name = "req", version, about, long_about = None)]
pub struct Cli {
    /// Base directory (defaults to current directory)
    #[arg(short, long, global = true)]
    pub base: Option<PathBuf>,

    /// Output format (text, json)
    #[arg(short, long, global = true, default_value = "text")]
    pub format: String,

    /// Strict mode (exit with error on warnings)
    #[arg(long, global = true)]
    pub strict: bool,

    /// Seconds to wait when cache.db is locked before failing (default: fail immediately)
    #[arg(long, global = true, default_value = "0")]
    pub wait: u64,

    #[command(subcommand)]
    pub command: Commands,
}

/// Rules that `req check --fail-on` can enforce (LLR-0042).
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailOn {
    /// Any parent link is suspect
    Suspect,
    /// With --diff: requirements are approved and source files change together
    ApprovalWithCode,
    /// A collected downstream requirement refines an outdated local parent
    Outdated,
    /// The bundle records a change without independent approval
    Unapproved,
}

impl FailOn {
    /// The engine rule for this option (LLR-0053).
    fn rule(self) -> req_engine::engine::FailOnRule {
        use req_engine::engine::FailOnRule;
        match self {
            FailOn::Suspect => FailOnRule::Suspect,
            FailOn::ApprovalWithCode => FailOnRule::ApprovalWithCode,
            FailOn::Outdated => FailOnRule::Outdated,
            FailOn::Unapproved => FailOnRule::Unapproved,
        }
    }
}

/// Git host for approval evidence (LLR-0047).
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostArg {
    /// GitHub, via `gh api`
    Github,
    /// GitLab, via `glab api`
    Gitlab,
}

impl HostArg {
    fn host(self) -> req_host::Host {
        match self {
            HostArg::Github => req_host::Host::GitHub,
            HostArg::Gitlab => req_host::Host::GitLab,
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Initialize a new requirements project
    Init {
        #[arg(short, long)]
        name: Option<String>,
    },

    /// Create a new requirement
    New {
        /// Requirement type (hlr, llr, tst)
        req_type: String,
        /// Requirement title
        title: String,
        /// Parent requirement ID (for LLR)
        #[arg(short, long)]
        parent: Option<String>,
        /// Status (draft, approved)
        #[arg(short, long, default_value = "draft")]
        status: String,
    },

    /// Scan source code for requirement tags
    Scan {
        /// Scan only this directory: its references are replaced, those of
        /// other directories are kept
        #[arg(short, long)]
        source: Option<PathBuf>,
        /// Kept for compatibility: every scan rebuilds the references of the
        /// scanned directories
        #[arg(long)]
        clear: bool,
    },

    /// Show traceability tree for a requirement
    Trace { id: String },

    /// Show coverage statistics
    Coverage,

    /// Show gaps in traceability
    Gaps,

    /// Impact analysis for a requirement
    Impact { id: String },

    /// Validate all traceability links
    Check {
        /// Compare requirement files with this Git reference (e.g. origin/main)
        #[arg(long, value_name = "GIT_REF")]
        diff: Option<String>,
        /// Exit non-zero when one of these rules is violated
        #[arg(long, value_enum, value_delimiter = ',', value_name = "RULE")]
        fail_on: Vec<FailOn>,
    },

    /// Export requirements
    Export {
        /// Export format (json, markdown)
        #[arg(short, long, default_value = "json")]
        format: String,
        /// Output file (stdout if not specified)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Export specific requirement by ID
        #[arg(short, long)]
        id: Option<String>,
    },

    /// Import requirements
    Import {
        input: PathBuf,
        /// Import format (json, markdown)
        #[arg(short, long, default_value = "markdown")]
        format: String,
        /// Origin identifier for audit trail (e.g. "DOORS-project-X")
        #[arg(long)]
        provenance: Option<String>,
    },

    /// Import from ReqIF file (requires reqif feature)
    ImportReqif {
        input: PathBuf,
        #[arg(short, long)]
        mapping: Option<PathBuf>,
        /// Origin identifier for audit trail
        #[arg(long)]
        provenance: Option<String>,
    },

    /// Export to ReqIF file (requires reqif feature)
    ExportReqif {
        output: PathBuf,
        #[arg(short, long)]
        mapping: Option<PathBuf>,
    },

    /// List all requirements
    List {
        #[arg(short, long)]
        r#type: Option<String>,
    },

    /// Install or manage git hooks
    Hooks {
        #[command(subcommand)]
        command: HooksCommands,
    },

    /// Generate CI workflow files
    Ci {
        /// CI type (github, gitlab)
        ci_type: String,
        #[arg(short, long, default_value = ".")]
        output: PathBuf,
    },

    /// Import AI-generated requirement suggestions
    ImportAi {
        input: PathBuf,
        /// Preview without writing (dry run)
        #[arg(long)]
        dry_run: bool,
        /// Interactive mode — prompt for each suggestion
        #[arg(long)]
        interactive: bool,
        /// Origin identifier stored as provenance attribute
        #[arg(long)]
        provenance: Option<String>,
    },

    /// Check provenance of all requirements
    CheckProvenance,

    /// Upgrade old requirement files to current schema
    Migrate {
        /// Preview changes without writing files
        #[arg(long)]
        dry_run: bool,
    },

    /// AI agent output integrity auditing
    Audit {
        #[command(subcommand)]
        command: AuditCommands,
    },

    /// Remove a requirement file from disk and purge its cache entries
    Remove {
        /// Requirement ID to remove (e.g. LLR-0042)
        id: String,
        /// Purge cache entries only — do not delete the .md file.
        /// The next `req scan` reloads the requirement while its file exists.
        #[arg(long)]
        cache_only: bool,
        /// Skip dependency check (remove even if children or code refs exist)
        #[arg(long)]
        force: bool,
        /// Skip confirmation prompt
        #[arg(short = 'y', long)]
        yes: bool,
    },

    /// List the open change proposals
    Proposals,

    /// Show, accept or reject a change proposal
    Proposal {
        #[command(subcommand)]
        command: ProposalCommands,
    },

    /// Approve a draft requirement
    Approve {
        /// Requirement ID (e.g. LLR-0042)
        id: String,
    },

    /// Re-confirm parent links after reviewing changed parents (suspect links)
    Confirm {
        /// Requirement ID whose parent links to confirm (e.g. LLR-0042)
        #[arg(required_unless_present = "all")]
        id: Option<String>,
        /// Confirm every requirement that has parents
        #[arg(long, conflicts_with = "id")]
        all: bool,
    },

    /// Pull upstream baselines into requirements/external/
    Pull {
        /// Upstream ID to pull (default: all configured upstreams)
        id: Option<String>,
        /// Pull even if the upstream has uncommitted changes (recorded in the lock)
        #[arg(long)]
        allow_dirty: bool,
    },

    /// Collect downstream trace bundles into .req/downstream/
    Collect {
        /// Downstream ID to collect (default: all configured downstreams)
        id: Option<String>,
    },

    /// Write this project's trace bundle for the level above
    Publish {
        /// Output file (default: .req/bundle/<project_id>.json)
        #[arg(long, short)]
        output: Option<PathBuf>,
        /// Evidence file (e.g. a test report) to reference by hash; repeatable
        #[arg(long)]
        evidence: Vec<PathBuf>,
        /// Publish despite uncommitted changes (recorded in the bundle)
        #[arg(long)]
        allow_dirty: bool,
        /// Add approval evidence from this Git host (uses `gh` / `glab`)
        #[arg(long, value_name = "HOST")]
        approvals: Option<HostArg>,
        /// Repository on the host (default: from the `origin` remote)
        #[arg(long, requires = "approvals")]
        repo: Option<String>,
        /// Start of the approval range (default: the bundle committed at HEAD)
        #[arg(long, requires = "approvals")]
        since: Option<String>,
    },

    /// Show the approvals of the changes since the last bundle
    Approvals {
        /// Git host (uses `gh` / `glab`)
        #[arg(long, value_name = "HOST")]
        host: HostArg,
        /// Repository on the host (default: from the `origin` remote)
        #[arg(long)]
        repo: Option<String>,
        /// Start of the range (default: the bundle committed at HEAD)
        #[arg(long)]
        since: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProposalCommands {
    /// Show the diff of a proposal
    Show {
        /// Proposal name, e.g. LLR-0007-1
        name: String,
    },
    /// Apply a proposal to its requirement and remove it
    Accept {
        /// Proposal name, e.g. LLR-0007-1
        name: String,
        /// Accept even if the requirement changed since it was proposed
        #[arg(long)]
        force: bool,
    },
    /// Remove a proposal without changing the requirement
    Reject {
        /// Proposal name, e.g. LLR-0007-1
        name: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum AuditCommands {
    /// Detect hollow/trivial implementations (static analysis, no external tools)
    Triviality {
        /// Restrict to a single LLR ID (default: all LLRs)
        #[arg(short, long)]
        id: Option<String>,
    },

    /// Check acceptance criterion linkage for an LLR
    Criteria {
        /// The LLR to inspect
        id: String,
    },

    /// Import and correlate a `cargo mutants --json` report
    Mutation {
        /// Path to the cargo-mutants JSON output
        #[arg(long)]
        report: PathBuf,
    },

    /// Import and correlate a `cargo llvm-cov --json` coverage report
    Coverage {
        /// Path to the llvm-cov JSON output
        #[arg(long)]
        report: PathBuf,
    },

    /// Export a full audit bundle for one LLR (for LLM review)
    ExportContext {
        /// LLR to bundle
        id: String,
        /// Path to a cargo-mutants JSON report (optional)
        #[arg(long)]
        mutation: Option<PathBuf>,
        /// Path to a llvm-cov JSON report (optional)
        #[arg(long)]
        coverage: Option<PathBuf>,
        /// Output file (stdout if omitted)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Check author independence between implementation and test spans
    Independence {
        /// Restrict to a single LLR ID (default: all)
        #[arg(short, long)]
        id: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum HooksCommands {
    /// Install pre-commit hook
    Install {
        /// Use strict mode (block commits with issues)
        #[arg(long)]
        strict: bool,
    },
    /// Remove pre-commit hook
    Uninstall,
}

impl Cli {
    pub fn base_dir(&self) -> PathBuf {
        self.base
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap())
    }

    /// `true` for commands that write JSON with `-f json` (`audit
    /// export-context` always writes JSON).
    fn supports_json(&self) -> bool {
        matches!(
            self.command,
            Commands::Pull { .. }
                | Commands::Collect { .. }
                | Commands::Publish { .. }
                | Commands::Approvals { .. }
                | Commands::Confirm { .. }
                | Commands::Coverage
                | Commands::Gaps
                | Commands::Proposals
                | Commands::Proposal {
                    command: ProposalCommands::Show { .. }
                }
                | Commands::Check { .. }
                | Commands::CheckProvenance
                | Commands::Migrate { .. }
                | Commands::Audit { .. }
        )
    }

    /// Open the engine for a reading command and bring the cache up to date
    /// first, like `check` (LLR-0050): requirement files and tags are read
    /// again, so the output never shows a stale state.
    // REQ: LLR-0050
    fn fresh_engine(&self, base: &std::path::Path) -> anyhow::Result<ReqEngine> {
        let engine = ReqEngine::open_with_wait(base, self.wait.max(30))?;
        engine.scan(None, false)?;
        Ok(engine)
    }

    // REQ: LLR-0006
    pub fn run(&self) -> anyhow::Result<()> {
        let base = self.base_dir();
        // An output format is honoured or refused, never ignored.
        // `export` and `import` have their own `-f/--format` (json, markdown).
        match self.format.as_str() {
            _ if matches!(
                self.command,
                Commands::Export { .. } | Commands::Import { .. }
            ) => {}
            "text" => {}
            "json" if self.supports_json() => {}
            "json" => anyhow::bail!("JSON output (-f json) is not supported by this command"),
            other => anyhow::bail!("unknown output format '{other}' (text, json)"),
        }

        let result = match &self.command {
            Commands::Init { name } => self.cmd_init(&base, name.as_deref()),
            Commands::New {
                req_type,
                title,
                parent,
                status,
            } => self.cmd_new(&base, req_type, title, parent.as_deref(), status),
            Commands::Scan { source, clear } => self.cmd_scan(&base, source.as_deref(), *clear),
            Commands::Trace { id } => self.cmd_trace(&base, id),
            Commands::Coverage => self.cmd_coverage(&base),
            Commands::Gaps => self.cmd_gaps(&base),
            Commands::Impact { id } => self.cmd_impact(&base, id),
            Commands::Check { diff, fail_on } => self.cmd_check(&base, diff.as_deref(), fail_on),
            Commands::Export { format, output, id } => {
                self.cmd_export(&base, format, output.as_deref(), id.as_deref())
            }
            Commands::Import {
                input,
                format,
                provenance,
            } => self.cmd_import(&base, input, format, provenance.as_deref()),
            Commands::ImportReqif {
                input,
                mapping,
                provenance,
            } => self.cmd_import_reqif(&base, input, mapping.as_deref(), provenance.as_deref()),
            Commands::ExportReqif { output, mapping } => {
                self.cmd_export_reqif(&base, output, mapping.as_deref())
            }
            Commands::List { r#type } => self.cmd_list(&base, r#type.as_deref()),
            Commands::Hooks { command } => self.cmd_hooks(command),
            Commands::Ci { ci_type, output } => self.cmd_ci(ci_type, output),
            Commands::ImportAi {
                input,
                dry_run,
                interactive,
                provenance,
            } => self.cmd_import_ai(&base, input, *dry_run, *interactive, provenance.as_deref()),
            Commands::CheckProvenance => self.cmd_check_provenance(&base),
            Commands::Migrate { dry_run } => self.cmd_migrate(&base, *dry_run),
            Commands::Audit { command } => self.cmd_audit(&base, command),
            Commands::Remove {
                id,
                cache_only,
                force,
                yes,
            } => self.cmd_remove(&base, id, *cache_only, *force, *yes),
            Commands::Confirm { id, all } => self.cmd_confirm(&base, id.as_deref(), *all),
            Commands::Proposals => self.cmd_proposals(&base),
            Commands::Proposal { command } => self.cmd_proposal(&base, command),
            Commands::Approve { id } => self.cmd_approve(&base, id),
            Commands::Pull { id, allow_dirty } => self.cmd_pull(&base, id.as_deref(), *allow_dirty),
            Commands::Collect { id } => self.cmd_collect(&base, id.as_deref()),
            Commands::Publish {
                output,
                evidence,
                allow_dirty,
                approvals,
                repo,
                since,
            } => self.cmd_publish(
                &base,
                output.clone(),
                evidence.clone(),
                *allow_dirty,
                approvals.map(|h| (h, repo.clone(), since.clone())),
            ),
            Commands::Approvals { host, repo, since } => {
                self.cmd_approvals(&base, *host, repo.clone(), since.as_deref())
            }
        };

        // The caller (`main`) reports the error once.
        result
    }

    fn cmd_init(&self, base: &std::path::Path, name: Option<&str>) -> anyhow::Result<()> {
        if config::is_initialized(base) {
            println!("Project already initialized at {}", base.display());
            return Ok(());
        }

        ReqEngine::init(base, name)?;

        println!("{}", "✓ Project initialized".green());
        println!("  Created: .req/");
        println!("  Created: requirements/hlr/");
        println!("  Created: requirements/llr/");
        println!("  Created: requirements/tst/");
        println!();
        println!("Next steps:");
        println!("  req new hlr \"First requirement\"");
        Ok(())
    }

    fn cmd_new(
        &self,
        base: &std::path::Path,
        req_type_str: &str,
        title: &str,
        parent: Option<&str>,
        status: &str,
    ) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;

        let req_type = engine
            .kinds()
            .parse(req_type_str)
            .ok_or_else(|| Error::InvalidRequirementType(req_type_str.to_string()))?;

        let status = RequirementStatus::from_str(status)
            .ok_or_else(|| Error::Config(format!("Invalid status: {}", status)))?;

        let req = engine.create_requirement(req_type, title, parent, status)?;

        println!("{} {} created", "✓".green(), req.id);

        let parents = req_type.def().parents;
        if req_type.def().requires_parent() && parent.is_none() {
            println!(
                "{} Consider adding --parent <{}-xxxx>",
                "Note:".yellow(),
                parents.join("|")
            );
        }

        Ok(())
    }

    // REQ: LLR-0041
    // REQ: LLR-0044
    fn cmd_pull(
        &self,
        base: &std::path::Path,
        id: Option<&str>,
        allow_dirty: bool,
    ) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let results = engine.pull(id, allow_dirty)?;
        if self.format == "json" {
            println!("{}", serde_json::to_string_pretty(&results)?);
            return Ok(());
        }
        if results.is_empty() {
            println!("No [[upstream]] configured in .req/config.toml");
        }
        for r in &results {
            let commit = r
                .commit
                .as_deref()
                .map_or("no git".to_string(), |c| c.chars().take(12).collect());
            println!(
                "{} {}: {} files ({}{}), +{} ~{} -{}",
                "✓".green(),
                r.id,
                r.files,
                commit,
                if r.dirty { ", dirty" } else { "" },
                r.added.len(),
                r.changed.len(),
                r.removed.len()
            );
            if !r.ancestors.is_empty() {
                println!("  with ancestors: {}", r.ancestors.join(", "));
            }
        }
        if results
            .iter()
            .any(|r| !r.changed.is_empty() || !r.removed.is_empty())
        {
            println!("Run `req check` to see local requirements affected by the update.");
        }
        Ok(())
    }

    fn cmd_collect(&self, base: &std::path::Path, id: Option<&str>) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let results = engine.collect(id)?;
        if self.format == "json" {
            println!("{}", serde_json::to_string_pretty(&results)?);
            return Ok(());
        }
        if results.is_empty() {
            println!("No [[downstream]] configured in .req/config.toml");
        }
        for r in &results {
            let commit = r
                .commit
                .as_deref()
                .map_or("no git".to_string(), |c| c.chars().take(12).collect());
            println!(
                "{} {}: {} requirements ({}){}",
                "✓".green(),
                r.id,
                r.requirements,
                commit,
                if r.unchanged { " (unchanged)" } else { "" }
            );
            if r.outdated_baseline {
                println!(
                    "  {} built against an outdated baseline of this project",
                    "!".yellow()
                );
            }
            for w in &r.warnings {
                println!("  {} {w}", "!".yellow());
            }
            for (child, parent) in &r.outdated_links {
                println!(
                    "  {} {child} refines an outdated version of {parent}",
                    "!".yellow()
                );
            }
        }
        Ok(())
    }

    fn cmd_publish(
        &self,
        base: &std::path::Path,
        output: Option<PathBuf>,
        evidence: Vec<PathBuf>,
        allow_dirty: bool,
        approvals: Option<(HostArg, Option<String>, Option<String>)>,
    ) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let approvals = match approvals {
            None => None,
            Some((host, repo, since)) => Some(self.fetch_approvals(
                &engine,
                host,
                repo,
                since.as_deref(),
                output.as_deref(),
            )?),
        };
        let r = engine.publish(&req_engine::bundle::PublishOptions {
            output,
            evidence,
            allow_dirty,
            approvals,
        })?;
        if self.format == "json" {
            println!("{}", serde_json::to_string_pretty(&r)?);
            return Ok(());
        }
        let commit = r
            .commit
            .as_deref()
            .map_or("no git".to_string(), |c| c.chars().take(12).collect());
        println!(
            "{} {}: {} requirements ({}{}) -> {}{}",
            "✓".green(),
            r.project_id,
            r.requirements,
            commit,
            if r.dirty { ", dirty" } else { "" },
            r.path.display(),
            if r.unchanged { " (unchanged)" } else { "" }
        );
        println!("  bundle:     {}", r.hash);
        let list = |ids: &[String]| {
            if ids.is_empty() {
                "-".to_string()
            } else {
                ids.join(", ")
            }
        };
        println!("  upstream:   {}", list(&r.upstream));
        println!("  downstream: {}", list(&r.downstream));
        println!("  evidence:   {} file(s)", r.evidence);
        for f in &r.approval_findings {
            println!("  {} {f}", "!".yellow());
        }
        for w in &r.warnings {
            println!("  {} {w}", "!".yellow());
        }
        Ok(())
    }

    /// Range from the engine (local Git), data from the host (LLR-0047).
    fn fetch_approvals(
        &self,
        engine: &ReqEngine,
        host: HostArg,
        repo: Option<String>,
        since: Option<&str>,
        output: Option<&std::path::Path>,
    ) -> anyhow::Result<req_engine::bundle::ApprovalInput> {
        let range = engine.approval_range(since, output)?;
        let repository = match repo {
            Some(r) => r,
            None => req_host::detect_repository(&engine.base).ok_or_else(|| {
                anyhow::anyhow!("cannot determine the repository from `origin`; use --repo")
            })?,
        };
        let host = host.host();
        let changes = req_host::fetch(
            &req_host::CliApi::new(host),
            host,
            &repository,
            &range,
            req_host::Retry::default(),
        )
        .map_err(|e| anyhow::anyhow!(e))?;
        Ok(req_engine::bundle::ApprovalInput {
            host: host.as_str().to_string(),
            repository,
            range,
            changes,
        })
    }

    fn cmd_approvals(
        &self,
        base: &std::path::Path,
        host: HostArg,
        repo: Option<String>,
        since: Option<&str>,
    ) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let input = self.fetch_approvals(&engine, host, repo, since, None)?;
        let evidence = req_engine::approvals::evidence(
            &input.host,
            &input.repository,
            &input.range,
            &input.changes,
        )?;
        if self.format == "json" {
            println!("{}", serde_json::to_string_pretty(&evidence)?);
            return Ok(());
        }
        println!(
            "Approvals {} ({} change(s))",
            evidence.repository,
            evidence.changes.len()
        );
        for c in &evidence.changes {
            let findings: Vec<&str> = c.findings.iter().map(|f| f.as_str()).collect();
            println!(
                "  {} {:<6} {:<12} approved by {:<20} {}",
                req_engine::approvals::short(&c.commit),
                c.change.as_deref().unwrap_or("-"),
                c.author.as_deref().unwrap_or("-"),
                if c.approvers.is_empty() {
                    "-".to_string()
                } else {
                    c.approvers.join(", ")
                },
                if findings.is_empty() {
                    "✓".green().to_string()
                } else {
                    format!("! {}", findings.join(", ")).yellow().to_string()
                }
            );
        }
        Ok(())
    }

    // REQ: LLR-0062
    fn cmd_proposals(&self, base: &std::path::Path) -> anyhow::Result<()> {
        let engine = self.fresh_engine(base)?;
        let proposals = engine.proposals()?;
        if self.format == "json" {
            println!("{}", serde_json::to_string_pretty(&proposals)?);
            return Ok(());
        }
        if proposals.is_empty() {
            println!("No open proposals");
        }
        for p in &proposals {
            let stale = if p.stale {
                " (stale)".yellow().to_string()
            } else {
                String::new()
            };
            println!("{}  {} from {}{}", p.name.bold(), p.target, p.origin, stale);
            println!("    {}", p.rationale);
        }
        Ok(())
    }

    // REQ: LLR-0062
    fn cmd_proposal(
        &self,
        base: &std::path::Path,
        command: &ProposalCommands,
    ) -> anyhow::Result<()> {
        let engine = self.fresh_engine(base)?;
        match command {
            ProposalCommands::Show { name } => {
                let p = engine.proposal(name)?;
                let (old, new) = engine.proposal_preview(name)?;
                let diff = req_view::diff(&old, &new);
                if self.format == "json" {
                    let json = serde_json::json!({ "proposal": p, "diff": diff });
                    println!("{}", serde_json::to_string_pretty(&json)?);
                    return Ok(());
                }
                println!("{} for {} from {}", p.name.bold(), p.target, p.origin);
                if p.stale {
                    println!(
                        "{}",
                        format!("stale: {} changed since it was proposed", p.target).yellow()
                    );
                }
                println!("rationale: {}", p.rationale);
                println!();
                print_change_diff(&diff);
            }
            ProposalCommands::Accept { name, force } => {
                let updated = engine.accept_proposal(name, *force)?;
                println!(
                    "{} {} accepted: {} updated (review the decision in the pull request)",
                    "✓".green(),
                    name,
                    updated.id
                );
            }
            ProposalCommands::Reject { name } => {
                let p = engine.reject_proposal(name)?;
                println!("{} {} rejected; {} unchanged", "✓".green(), name, p.target);
            }
        }
        Ok(())
    }

    // REQ: LLR-0062
    fn cmd_approve(&self, base: &std::path::Path, id: &str) -> anyhow::Result<()> {
        let engine = self.fresh_engine(base)?;
        let current = engine
            .cache()
            .get_requirement(&engine.local_id(id))?
            .ok_or_else(|| req_engine::Error::RequirementNotFound(id.to_string()))?;
        if current.status != req_engine::RequirementStatus::Draft {
            anyhow::bail!("{} is {}, not draft", current.id, current.status);
        }
        let update = req_engine::RequirementUpdate {
            status: Some(req_engine::RequirementStatus::Approved),
            ..Default::default()
        };
        let updated = engine.update_requirement(&current.id, &update)?;
        println!("{} {} approved", "✓".green(), updated.id);
        Ok(())
    }

    fn cmd_confirm(
        &self,
        base: &std::path::Path,
        id: Option<&str>,
        all: bool,
    ) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let changed = if all {
            engine.confirm_all()?
        } else {
            let id = id.expect("clap requires an ID without --all");
            if engine.confirm(id)? {
                vec![id.to_string()]
            } else {
                Vec::new()
            }
        };
        if self.format == "json" {
            println!("{}", serde_json::to_string_pretty(&changed)?);
            return Ok(());
        }
        if changed.is_empty() {
            println!("{} Parent links already confirmed", "✓".green());
        } else {
            for id in &changed {
                println!("{} {} confirmed", "✓".green(), id);
            }
        }
        Ok(())
    }

    // REQ: LLR-0035
    fn cmd_remove(
        &self,
        base: &std::path::Path,
        id: &str,
        cache_only: bool,
        force: bool,
        yes: bool,
    ) -> anyhow::Result<()> {
        if !yes {
            let target = if cache_only {
                format!("Purge '{}' from cache (file kept on disk)?", id)
            } else {
                format!("Remove '{}' from disk and cache?", id)
            };
            eprint!("{} [y/N] ", target);
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            if !input.trim().eq_ignore_ascii_case("y") {
                println!("Aborted.");
                return Ok(());
            }
        }

        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let result = engine.remove_requirement(id, cache_only, force)?;

        if !result.dependents_warned.is_empty() {
            for dep in &result.dependents_warned {
                eprintln!("{} '{}' has dependent: {}", "Warning:".yellow(), id, dep);
            }
            if self.strict {
                anyhow::bail!("Removal aborted: dependents exist (use --force to override)");
            }
        }

        if result.file_deleted {
            println!("{} {} removed from disk and cache", "✓".green(), id);
        } else if cache_only {
            println!("{} {} purged from cache (file kept)", "✓".green(), id);
        } else {
            println!(
                "{} {} purged from cache (file not found on disk)",
                "✓".green(),
                id
            );
        }

        Ok(())
    }

    fn cmd_scan(
        &self,
        base: &std::path::Path,
        source: Option<&std::path::Path>,
        clear: bool,
    ) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;

        if let Some(dir) = source {
            println!("Scanning {}...", dir.display());
        } else {
            println!("Scanning source directories...");
        }

        let result = engine.scan(source, clear)?;
        output::print_scan_result(&result);
        Ok(())
    }

    fn cmd_trace(&self, base: &std::path::Path, id: &str) -> anyhow::Result<()> {
        let engine = self.fresh_engine(base)?;
        let tree = engine.trace_tree(id)?;
        println!("{}", tree);
        Ok(())
    }

    // REQ: LLR-0018
    fn cmd_coverage(&self, base: &std::path::Path) -> anyhow::Result<()> {
        let engine = self.fresh_engine(base)?;
        let coverage = engine.coverage()?;
        // REQ: LLR-0046
        let deep = engine.deep_summary()?;

        if self.format == "json" {
            // Without collected downstreams the output is unchanged.
            match &deep {
                None => println!("{}", serde_json::to_string_pretty(&coverage)?),
                Some(deep) => println!(
                    "{}",
                    serde_json::to_string_pretty(&req_engine::engine::CoverageAcrossLevels {
                        coverage: &coverage,
                        across_levels: deep,
                    })?
                ),
            }
            return Ok(());
        }

        // Built-in kinds keep their historical labels; project-defined kinds
        // get role-based ones (LLR-0039).
        let builtin = engine.kinds().is_builtin();
        let (refined_heading, refined_label, implemented_heading) = if builtin {
            (
                "High-Level Requirements:",
                "With LLR:  ",
                "Low-Level Requirements:",
            )
        } else {
            (
                "Requirements to refine:",
                "Refined:   ",
                "Requirements to implement:",
            )
        };

        println!("Coverage Report");
        println!("═══════════════");
        println!();
        println!("{refined_heading}");
        println!("  Total:      {}", coverage.hlr_total);
        println!(
            "  {refined_label} {} ({:.1}%)",
            coverage.hlr_with_llr,
            coverage.hlr_coverage_percent()
        );
        println!();
        println!("{implemented_heading}");
        println!("  Total:       {}", coverage.llr_total);
        println!(
            "  Implemented: {} ({:.1}%)",
            coverage.llr_implemented,
            coverage.llr_implementation_percent()
        );
        println!(
            "  Tested:      {} ({:.1}%)",
            coverage.llr_tested,
            coverage.llr_test_percent()
        );

        if let Some(deep) = deep {
            let percent = if deep.top_level == 0 {
                0.0
            } else {
                deep.covered as f64 * 100.0 / deep.top_level as f64
            };
            println!();
            println!("Across levels (with {}):", deep.downstream.join(", "));
            println!("  Top-level:   {}", deep.top_level);
            println!("  Covered:     {} ({:.1}%)", deep.covered, percent);
        }

        Ok(())
    }

    fn cmd_gaps(&self, base: &std::path::Path) -> anyhow::Result<()> {
        let engine = self.fresh_engine(base)?;
        let gaps = engine.gaps_full()?;
        // Requirements refined downstream are verified there (LLR-0046, LLR-0053).
        let llrs_without_tests = engine.requirements_without_tests()?;

        if self.format == "json" {
            let mut json = serde_json::to_value(&gaps)?;
            json["llr_without_tests"] = serde_json::to_value(&llrs_without_tests)?;
            println!("{}", serde_json::to_string_pretty(&json)?);
            return Ok(());
        }

        println!("Traceability Gaps");
        println!("═════════════════");
        println!();

        let builtin = engine.kinds().is_builtin();
        let label = |builtin_text: &'static str, generic_text: &'static str| {
            if builtin { builtin_text } else { generic_text }
        };

        if !gaps.hlr_without_llr.is_empty() {
            println!(
                "{}",
                label(
                    "HLR without LLR children:",
                    "Requirements without children:"
                )
            );
            for id in &gaps.hlr_without_llr {
                println!("  - {}", id);
            }
            println!();
        }

        if !gaps.llr_without_parent.is_empty() {
            println!(
                "{}",
                label("LLR without parent HLR:", "Requirements without parent:")
            );
            for id in &gaps.llr_without_parent {
                println!("  - {}", id);
            }
            println!();
        }

        if !gaps.llr_missing_parent.is_empty() {
            println!(
                "{}",
                label(
                    "LLR with missing parent:",
                    "Requirements with missing parent:"
                )
            );
            for id in &gaps.llr_missing_parent {
                println!("  - {}", id);
            }
            println!();
        }

        if !gaps.parent_kind_mismatch.is_empty() {
            println!("Requirements with a parent of a non-permitted kind:");
            for id in &gaps.parent_kind_mismatch {
                println!("  - {}", id);
            }
            println!();
        }

        if !gaps.llr_without_code.is_empty() {
            println!(
                "{}",
                label(
                    "LLR without code implementation:",
                    "Requirements without code implementation:"
                )
            );
            for id in &gaps.llr_without_code {
                println!("  - {}", id);
            }
            println!();
        }

        // Tags on unknown IDs (LLR-0050).
        if !gaps.code_refs_undefined.is_empty() {
            println!("Code tags on undefined requirements:");
            let places = engine.undefined_ref_places()?;
            for id in &gaps.code_refs_undefined {
                match places.get(id) {
                    Some(at) => println!("  - {} ({})", id, at.join(", ")),
                    None => println!("  - {}", id),
                }
            }
            println!();
        }

        if !gaps.undefined_ids.is_empty() {
            println!("Undefined requirement IDs:");
            for id in &gaps.undefined_ids {
                println!("  - {}", id);
            }
            println!();
        }

        if !gaps.deprecated_parent.is_empty() {
            println!("Tracing to deprecated upstream requirements:");
            for id in &gaps.deprecated_parent {
                println!("  - {}", id);
            }
            println!();
        }

        if !gaps.unknown_namespace.is_empty() {
            println!("IDs in unknown namespaces:");
            for id in &gaps.unknown_namespace {
                println!("  - {}", id);
            }
            println!();
        }

        // REQ: LLR-0046
        if !gaps.not_covered.is_empty() {
            println!("Not covered across levels:");
            for m in &gaps.not_covered {
                println!("  - {}: {}", m.path.join(" → "), m.reason.as_str());
            }
            println!();
        }

        if !gaps.outdated_link.is_empty() {
            println!("Downstream refinements of outdated requirements:");
            for l in &gaps.outdated_link {
                println!("  - {} → {}", l.parent, l.child);
            }
            println!("  → the downstream must pull, review and re-publish");
            println!();
        }

        if !llrs_without_tests.is_empty() {
            println!(
                "{} ({}):",
                label(
                    "LLR without test coverage",
                    "Requirements without test coverage"
                ),
                llrs_without_tests.len()
            );
            for id in &llrs_without_tests {
                println!("  - {}", id);
            }
        }

        // REQ: LLR-0037
        if !gaps.import_stale.is_empty() {
            println!("Imported requirements with changed source:");
            for id in &gaps.import_stale {
                println!("  - {} (import_stale)", id);
            }
            println!();
        }

        // REQ: LLR-0037
        if !gaps.import_orphaned.is_empty() {
            println!("Imported requirements with deleted source:");
            for id in &gaps.import_orphaned {
                println!("  - {} (import_orphaned)", id);
            }
            println!();
        }

        if !gaps.parent_cycle.is_empty() {
            println!("Requirements on a parent cycle:");
            for id in &gaps.parent_cycle {
                println!("  - {}", id);
            }
            println!();
        }

        // REQ: LLR-0041
        if !gaps.suspect.is_empty() {
            println!("Suspect links (parent changed since confirmation):");
            for id in &gaps.suspect {
                println!("  - {}", id);
            }
            println!("  → review, then `req confirm <ID>`");
            println!();
        }

        if gaps.is_empty() && llrs_without_tests.is_empty() {
            println!("{}", "✓ No gaps found".green());
        }

        // Informational, not a gap: links recorded before LLR-0041.
        if !gaps.unconfirmed.is_empty() {
            println!();
            println!(
                "Unconfirmed parent links ({}): {}",
                gaps.unconfirmed.len(),
                gaps.unconfirmed.join(", ")
            );
            println!("  → `req confirm --all` records the current parent state");
        }

        Ok(())
    }

    // REQ: LLR-0020
    fn cmd_impact(&self, base: &std::path::Path, id: &str) -> anyhow::Result<()> {
        let engine = self.fresh_engine(base)?;
        let impact = engine.impact(id)?;

        println!("Impact Analysis for {}", id);
        println!("═════════════════════════");
        println!();
        println!(
            "Affected requirements ({}):",
            impact.affected_requirements.len()
        );
        for r in &impact.affected_requirements {
            println!("  - {}", r);
        }
        println!();
        println!("Affected files ({}):", impact.affected_files.len());
        for f in &impact.affected_files {
            println!("  - {}", f.display());
        }
        println!();
        println!("Affected tests ({}):", impact.affected_tests.len());
        for t in &impact.affected_tests {
            println!("  - {}", t);
        }

        Ok(())
    }

    // REQ: LLR-0042
    // REQ: LLR-0050
    fn cmd_check(
        &self,
        base: &std::path::Path,
        diff_ref: Option<&str>,
        fail_on: &[FailOn],
    ) -> anyhow::Result<()> {
        if fail_on.contains(&FailOn::ApprovalWithCode) && diff_ref.is_none() {
            anyhow::bail!("--fail-on approval-with-code requires --diff <GIT_REF>");
        }
        // `check` scans first, so it needs a write lock; it waits at least
        // 30 s for a parallel check instead of failing (follow-up B7).
        let engine = ReqEngine::open_with_wait(base, self.wait.max(30))?;
        // Check the repository, not a possibly stale cache (LLR-0050).
        engine.scan(None, false)?;
        let issues = engine.validate()?;
        let diff = diff_ref.map(|r| engine.diff_against(r)).transpose()?;

        use req_engine::trace::Severity;

        let errors = issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .count();
        let warnings = issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
            .count();

        let rules: Vec<req_engine::engine::FailOnRule> = fail_on.iter().map(|r| r.rule()).collect();
        let violations = engine.rule_violations(&rules, diff.as_ref())?;

        if self.format == "json" {
            let report = serde_json::json!({
                "issues": issues,
                "errors": errors,
                "warnings": warnings,
                "diff": diff,
                "violations": violations,
            });
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            if issues.is_empty() {
                println!("{}", "✓ All checks passed".green());
            } else {
                println!("Validation Report");
                println!("═════════════════");
                println!();

                for issue in &issues {
                    let prefix = match issue.severity {
                        Severity::Error => "ERROR".red(),
                        Severity::Warning => "WARNING".yellow(),
                        Severity::Info => "INFO".cyan(),
                    };
                    println!("[{}] {}", prefix, issue.message);
                }

                println!();
                println!("Summary: {} errors, {} warnings", errors, warnings);
            }
            if let Some(d) = &diff {
                print_requirement_diff(d);
            }
            for v in &violations {
                println!("{} {}", "FAILED:".red().bold(), v);
            }
        }

        if errors > 0 || (self.strict && warnings > 0) || !violations.is_empty() {
            std::process::exit(1);
        }

        Ok(())
    }

    // REQ: LLR-0017
    fn cmd_export(
        &self,
        base: &std::path::Path,
        format: &str,
        output: Option<&std::path::Path>,
        id: Option<&str>,
    ) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let content = engine.export(format, id)?;

        if let Some(path) = output {
            std::fs::write(path, &content)?;
            println!("Exported to {}", path.display());
        } else {
            println!("{}", content);
        }

        Ok(())
    }

    fn cmd_import(
        &self,
        base: &std::path::Path,
        input: &std::path::Path,
        format: &str,
        provenance: Option<&str>,
    ) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let requirements = engine.import(input, format, provenance)?;
        println!(
            "{} Imported {} requirements",
            "✓".green(),
            requirements.len()
        );
        Ok(())
    }

    #[cfg(feature = "reqif")]
    fn cmd_import_reqif(
        &self,
        base: &std::path::Path,
        input: &std::path::Path,
        mapping: Option<&std::path::Path>,
        provenance: Option<&str>,
    ) -> anyhow::Result<()> {
        use req_engine::adapter::RequirementAdapter;
        use req_engine::adapter::reqif::{ReqIfAdapter, ReqIfMapping};

        let engine = ReqEngine::open_with_wait(base, self.wait)?;

        let reqif_mapping = if let Some(mapping_path) = mapping {
            let content = std::fs::read_to_string(mapping_path)?;
            serde_yaml::from_str(&content)
                .map_err(|e| req_engine::Error::Parse(format!("Mapping parse error: {}", e)))?
        } else {
            ReqIfMapping::default()
        };

        let adapter = ReqIfAdapter::with_mapping(reqif_mapping).with_kinds(engine.kinds().clone());
        // Through the engine's import, so the source is recorded and later
        // changes to it are reported as stale (follow-up review B14).
        let requirements = engine.import_read(adapter.read(input)?, input, provenance)?;

        println!(
            "{} Imported {} requirements from ReqIF",
            "✓".green(),
            requirements.len()
        );
        Ok(())
    }

    #[cfg(not(feature = "reqif"))]
    fn cmd_import_reqif(
        &self,
        _base: &std::path::Path,
        _input: &std::path::Path,
        _mapping: Option<&std::path::Path>,
        _provenance: Option<&str>,
    ) -> anyhow::Result<()> {
        Err(req_engine::Error::Config(
            "ReqIF support not enabled. Recompile with --features reqif".to_string(),
        )
        .into())
    }

    #[cfg(feature = "reqif")]
    fn cmd_export_reqif(
        &self,
        base: &std::path::Path,
        output: &std::path::Path,
        mapping: Option<&std::path::Path>,
    ) -> anyhow::Result<()> {
        use req_engine::adapter::RequirementAdapter;
        use req_engine::adapter::reqif::{ReqIfAdapter, ReqIfMapping};

        let engine = ReqEngine::open_with_wait(base, self.wait)?;

        let reqif_mapping = if let Some(mapping_path) = mapping {
            let content = std::fs::read_to_string(mapping_path)?;
            serde_yaml::from_str(&content)
                .map_err(|e| req_engine::Error::Parse(format!("Mapping parse error: {}", e)))?
        } else {
            ReqIfMapping::default()
        };

        // Sorted and with aliases, so re-exports reuse the original ReqIF
        // identifiers and produce stable output.
        let mut requirements = engine.list_requirements(None)?;
        engine.qualify_for_export(&mut requirements);
        let adapter = ReqIfAdapter::with_mapping(reqif_mapping).with_kinds(engine.kinds().clone());
        adapter.write(&requirements, output)?;

        println!(
            "{} Exported {} requirements to {}",
            "✓".green(),
            requirements.len(),
            output.display()
        );
        Ok(())
    }

    #[cfg(not(feature = "reqif"))]
    fn cmd_export_reqif(
        &self,
        _base: &std::path::Path,
        _output: &std::path::Path,
        _mapping: Option<&std::path::Path>,
    ) -> anyhow::Result<()> {
        Err(req_engine::Error::Config(
            "ReqIF support not enabled. Recompile with --features reqif".to_string(),
        )
        .into())
    }

    fn cmd_list(&self, base: &std::path::Path, filter_type: Option<&str>) -> anyhow::Result<()> {
        let engine = self.fresh_engine(base)?;

        let filter = filter_type
            .map(|t| {
                engine
                    .kinds()
                    .parse(t)
                    .ok_or_else(|| Error::InvalidRequirementType(t.to_string()))
            })
            .transpose()?;

        let requirements = engine.list_requirements(filter)?;

        if requirements.is_empty() {
            println!("No requirements found.");
            return Ok(());
        }

        // REQ: LLR-0037
        let flagged: std::collections::HashMap<String, String> = engine
            .cache()
            .get_flagged_imports()
            .unwrap_or_default()
            .into_iter()
            .collect();

        println!("Requirements ({})", requirements.len());
        println!("════════════════════════");
        println!();

        for req in &requirements {
            let import_tag = if let Some(status) = flagged.get(&req.id) {
                format!(" [{}]", status)
            } else {
                String::new()
            };
            println!(
                "{} [{}] {}{}",
                req.id,
                output::colored_status(&req.status),
                req.title,
                import_tag,
            );
        }

        Ok(())
    }

    fn cmd_hooks(&self, command: &HooksCommands) -> anyhow::Result<()> {
        match command {
            HooksCommands::Install { strict } => crate::hooks::install_hook(*strict)?,
            HooksCommands::Uninstall => crate::hooks::uninstall_hook()?,
        }
        Ok(())
    }

    fn cmd_ci(&self, ci_type: &str, output: &std::path::Path) -> anyhow::Result<()> {
        crate::hooks::generate_ci_workflow(ci_type, output)?;
        Ok(())
    }

    fn cmd_import_ai(
        &self,
        base: &std::path::Path,
        input: &std::path::Path,
        dry_run: bool,
        interactive: bool,
        provenance: Option<&str>,
    ) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;

        let mut suggestions = req_engine::ai_import::load_suggestions(input)?;

        // Interactive mode: filter suggestions before import
        if interactive {
            suggestions.suggestions = self.interactive_filter(suggestions.suggestions)?;
        }

        let options = ImportOptions {
            dry_run,
            provenance: provenance.map(str::to_string),
            source_path: Some(input.to_path_buf()),
        };

        let result = engine.import_ai(suggestions, options)?;
        output::print_ai_import_summary(&result, dry_run);

        if self.strict && !result.errors.is_empty() {
            std::process::exit(1);
        }

        Ok(())
    }

    /// Prompt user to accept/reject each suggestion interactively
    fn interactive_filter(
        &self,
        suggestions: Vec<req_engine::ai_import::AiSuggestion>,
    ) -> anyhow::Result<Vec<req_engine::ai_import::AiSuggestion>> {
        use std::io::Write;

        let mut accepted = Vec::new();

        for suggestion in suggestions {
            println!("\n{}", "─".repeat(60));
            println!("Type:  {}", suggestion.req_type);
            println!("Title: {}", suggestion.title);
            if let Some(ref p) = suggestion.parent {
                println!("Parent: {}", p);
            }
            if !suggestion.text.is_empty() {
                println!("Text:  {}", suggestion.text.lines().next().unwrap_or(""));
            }
            println!("{}", "─".repeat(60));

            print!("Import? [y/n/q(uit)]: ");
            std::io::stdout().flush()?;

            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;

            match input.trim().to_lowercase().as_str() {
                "y" | "yes" => accepted.push(suggestion),
                "q" | "quit" => break,
                _ => {} // skip
            }
        }

        Ok(accepted)
    }

    // REQ: LLR-0032
    fn cmd_audit(&self, base: &std::path::Path, command: &AuditCommands) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;

        match command {
            AuditCommands::Triviality { id } => {
                let reports = engine.audit_triviality(id.as_deref())?;
                if self.format == "json" {
                    println!("{}", serde_json::to_string_pretty(&reports)?);
                    return Ok(());
                }
                output::print_triviality_reports(&reports);
            }

            AuditCommands::Criteria { id } => {
                let report = engine.audit_criteria(id)?;
                if self.format == "json" {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                    return Ok(());
                }
                output::print_criteria_report(&report);
            }

            AuditCommands::Mutation { report } => {
                let result = engine.audit_mutation(report)?;
                if self.format == "json" {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                    return Ok(());
                }
                output::print_mutation_report(&result);
            }

            AuditCommands::Coverage { report } => {
                let scores = engine.audit_coverage(report)?;
                if self.format == "json" {
                    println!("{}", serde_json::to_string_pretty(&scores)?);
                    return Ok(());
                }
                output::print_coverage_scores(&scores, engine.kinds());
            }

            AuditCommands::ExportContext {
                id,
                mutation,
                coverage,
                output,
            } => {
                let bundle = engine.audit_export(id, mutation.as_deref(), coverage.as_deref())?;
                let json = serde_json::to_string_pretty(&bundle)?;
                if let Some(path) = output {
                    std::fs::write(path, &json)?;
                    println!("{} Audit bundle written to {}", "✓".green(), path.display());
                } else {
                    println!("{}", json);
                }
            }

            AuditCommands::Independence { id } => {
                let result = engine.audit_independence(id.as_deref())?;
                if self.format == "json" {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                } else {
                    output::print_independence_result(&result);
                }
                // With --strict a violation or a skipped check (no `git`
                // feature) fails (follow-up review B13).
                if self.strict && (!result.violations.is_empty() || !result.warnings.is_empty()) {
                    anyhow::bail!(
                        "independence audit: {} violation(s), {} warning(s)",
                        result.violations.len(),
                        result.warnings.len()
                    );
                }
            }
        }

        Ok(())
    }

    // REQ: LLR-0013
    fn cmd_check_provenance(&self, base: &std::path::Path) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let violations = engine.check_provenance()?;

        if self.format == "json" {
            println!("{}", serde_json::to_string_pretty(&violations)?);
            if self.strict && !violations.is_empty() {
                std::process::exit(1);
            }
            return Ok(());
        }
        if violations.is_empty() {
            println!("{}", "✓ All requirements have valid provenance".green());
            return Ok(());
        }

        println!("Provenance Violations");
        println!("═════════════════════");
        println!();

        for v in &violations {
            let id = if v.req_id.is_empty() {
                "?"
            } else {
                v.req_id.as_str()
            };
            println!("{} {}: {} ({})", "✗".red(), id, v.reason, v.file);
        }

        println!();
        println!("Total: {} violations", violations.len());

        if self.strict {
            std::process::exit(1);
        }

        Ok(())
    }

    // REQ: LLR-0016
    fn cmd_migrate(&self, base: &std::path::Path, dry_run: bool) -> anyhow::Result<()> {
        let engine = ReqEngine::open_with_wait(base, self.wait)?;
        let result = engine.migrate(dry_run)?;

        if self.format == "json" {
            println!("{}", serde_json::to_string_pretty(&result)?);
            if !result.errors.is_empty() {
                anyhow::bail!("migrate: {} file(s) not migrated", result.errors.len());
            }
            return Ok(());
        }

        let label = if dry_run { "Dry run: " } else { "" };

        if result.migrated.is_empty() && result.errors.is_empty() {
            println!(
                "{} {}All {} requirement files are up to date",
                "✓".green(),
                label,
                result.total
            );
            return Ok(());
        }

        for path in &result.migrated {
            let action = if dry_run { "would migrate" } else { "migrated" };
            println!("{} {}: {}", "→".cyan(), action, path.display());
        }

        for err in &result.errors {
            println!("{} Error: {}", "✗".red(), err);
        }

        println!();
        println!(
            "{}Total: {}/{} files {}",
            label,
            result.migrated.len(),
            result.total,
            if dry_run {
                "would be updated"
            } else {
                "updated"
            }
        );

        // Files that were not migrated are a failure, not only with --strict
        // (follow-up review, finding 8).
        if !result.errors.is_empty() {
            anyhow::bail!("migrate: {} file(s) not migrated", result.errors.len());
        }

        Ok(())
    }
}

/// Text rendering of a requirement diff (LLR-0042).
fn print_requirement_diff(d: &req_engine::diff::RequirementDiff) {
    println!();
    println!("Requirement changes since {}", d.base_ref);
    println!("═════════════════════════════════════");
    if d.is_empty() {
        println!("  (none)");
    }
    for t in &d.status_transitions {
        println!("  status   {}: {} → {}", t.id, t.from, t.to);
    }
    for a in &d.added {
        println!("  added    {} ({})", a.id, a.status);
    }
    for r in &d.removed {
        println!("  {}  {} ({})", "removed".yellow(), r.id, r.status);
    }
    for id in &d.changed_approved {
        println!("  {}  {} (approved requirement)", "changed".yellow(), id);
    }
    for f in &d.unreadable {
        println!(
            "  {}  {} (unreadable at {})",
            "skipped".yellow(),
            f,
            d.base_ref
        );
    }
    if !d.approvals.is_empty() {
        println!();
        println!("Approvals: {}", d.approvals.join(", "));
        println!("Source files changed: {}", d.source_files_changed.len());
    }
    // REQ: LLR-0048
    if !d.decisions.is_empty() {
        println!();
        println!(
            "{} ({}) — to be reviewed by a person:",
            "Decisions".yellow(),
            d.decisions.len()
        );
        let width = d.decisions.iter().map(|x| x.id.len()).max().unwrap_or(0);
        for x in &d.decisions {
            println!("  {:<10} {:<width$}  {}", x.kind.as_str(), x.id, x.detail);
        }
    }
}

/// A requirement change as `git diff` would colour it (LLR-0062): field
/// lines, then the text hunks with changed words underlined.
fn print_change_diff(diff: &req_view::RequirementChangeDiff) {
    for f in &diff.fields {
        match f.field.as_str() {
            "parents" => {
                if !f.old.is_empty() {
                    println!("{}", format!("parents: - {}", f.old).red());
                }
                if !f.new.is_empty() {
                    println!("{}", format!("parents: + {}", f.new).green());
                }
            }
            _ => println!("{}: {} → {}", f.field, f.old.red(), f.new.green()),
        }
    }
    for hunk in &diff.text {
        println!("{}", "@@".cyan());
        for line in hunk {
            let (sign, paint): (&str, fn(&str) -> colored::ColoredString) = match line.kind {
                req_view::LineKind::Context => (" ", |s| s.normal()),
                req_view::LineKind::Removed => ("-", |s| s.red()),
                req_view::LineKind::Added => ("+", |s| s.green()),
            };
            let mut out = paint(sign).to_string();
            for (changed, text) in &line.segments {
                let piece = paint(text);
                out.push_str(&if *changed {
                    piece.underline().bold().to_string()
                } else {
                    piece.to_string()
                });
            }
            println!("{out}");
        }
    }
}
