use std::path::PathBuf;

use clap::Subcommand;
use feeder_core::{SkillDraft, SkillState, Store, SyncOutcome, UpdateState, default_skill_roots, terminal_text};
use serde_json::json;

use crate::error::{CliError, CliResult};

pub const SKILLS_GUIDE: &str = "Skills live in one shared hub inside Feeder and are served to every connected agent over MCP.

Gather them from the tools on this Mac with `feeder skills install` (or `--from <folder>` for one package).
Each skill keeps the folder it came from, so `feeder skills check` shows upstream changes and `feeder skills update` applies them.
Locally edited skills are never overwritten unless you pass `--force`.
Remove one with `feeder skills remove <name> --yes`, and add a hand-written one with `feeder skills create`.

Agents see skills progressively: `list_skills` gives only names and descriptions, `read_skill` loads one SKILL.md,
and `read_skill_file` opens supporting files. That keeps every agent's context small while sharing one library.
";

#[derive(Subcommand)]
pub enum SkillsCmd {
    #[command(about = "List the skills in the shared hub (default).")]
    List {
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Show the local agent skill folders Feeder can gather from.")]
    Sources {
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Gather skills into the hub from a folder, or from every detected agent folder.")]
    Install {
        #[arg(help = "The skill package or folder of skills. Defaults to every detected agent folder.")]
        #[arg(long, value_name = "FOLDER")]
        from: Option<PathBuf>,
        #[arg(help = "Replace a different skill that already has the same name.")]
        #[arg(long)]
        force: bool,
        #[arg(help = "Skip source folders whose path contains this text (repeatable).", long, value_name = "TEXT")]
        skip: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Show which installed skills have upstream changes.")]
    Check {
        #[arg(help = "Check only these skills (default: all).")]
        names: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Update installed skills from their upstream folders.")]
    Update {
        #[arg(help = "Update only these skills (default: all).")]
        names: Vec<String>,
        #[arg(help = "Overwrite local edits with the upstream version.")]
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Show one skill, or one of its files with --file.")]
    Show {
        name: String,
        #[arg(help = "A supporting file path inside the skill, e.g. references/checklist.md.")]
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Write a new hand-maintained skill into the hub.")]
    Create {
        name: String,
        #[arg(short, long)]
        description: String,
        #[arg(help = "Markdown instructions. Omit to read stdin.")]
        #[arg(long)]
        body: Option<String>,
        #[arg(help = "Read the Markdown instructions from a file.")]
        #[arg(long, conflicts_with = "body")]
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Remove a skill from the hub.")]
    Remove {
        name: String,
        #[arg(help = "Required: confirms the removal.")]
        #[arg(long)]
        yes: bool,
    },
    #[command(about = "How the shared skills hub works (the same guide agents get).")]
    Guide,
}

pub fn run(store: &Store, cmd: Option<SkillsCmd>) -> CliResult<()> {
    let cmd = cmd.unwrap_or(SkillsCmd::List { json: false });
    match cmd {
        SkillsCmd::List { json } => list(store, json),
        SkillsCmd::Sources { json } => sources(json),
        SkillsCmd::Install { from, force, skip, json } => {
            let report = match &from {
                Some(dir) => store.import_skills_excluding(dir, force, &skip)?,
                None => store.import_default_skills_excluding(force, &skip)?,
            };

            if json {
                println!(
                    "{}",
                    json!({
                        "imported": report.imported,
                        "updated": report.updated,
                        "unchanged": report.unchanged.len(),
                        "conflicts": report.conflicts.iter().map(|c| json!({"name": c.name, "existing": c.existing, "incoming": c.incoming})).collect::<Vec<_>>(),
                        "skipped": report.skipped.iter().map(|s| json!({"name": s.name, "reason": s.reason})).collect::<Vec<_>>(),
                    })
                );
                return Ok(());
            }
            if !report.imported.is_empty() {
                println!("Imported {}: {}", report.imported.len(), terminal_text(&report.imported.join(", ")));
            }
            if !report.updated.is_empty() {
                println!("Updated {}: {}", report.updated.len(), terminal_text(&report.updated.join(", ")));
            }
            if !report.unchanged.is_empty() {
                println!("Already up to date: {}", report.unchanged.len());
            }
            for conflict in &report.conflicts {
                println!(
                    "Conflict: {} already exists from {}; {} was skipped. Use --force to replace it.",
                    terminal_text(&conflict.name),
                    terminal_text(&conflict.existing.display().to_string()),
                    terminal_text(&conflict.incoming.display().to_string())
                );
            }
            for skip in &report.skipped {
                println!("Skipped {}: {}", terminal_text(&skip.name), terminal_text(&skip.reason));
            }
            if report.changed() == 0 && report.unchanged.is_empty() && report.skipped.is_empty() && report.conflicts.is_empty() {
                println!("Nothing to import. No skill folders were found.");
            }
            Ok(())
        }
        SkillsCmd::Check { names, json } => {
            let checks = store.check_skills(selected(&names))?;
            if json {
                println!(
                    "{}",
                    json!({
                        "skills": checks.iter().map(|c| json!({"name": c.name, "state": state_name(c.state), "upstream": c.upstream})).collect::<Vec<_>>()
                    })
                );
                return Ok(());
            }
            for (state, label) in [
                (UpdateState::Available, "Update available"),
                (UpdateState::Diverged, "Update available, but you edited it"),
                (UpdateState::Missing, "Upstream folder missing"),
            ] {
                let hits: Vec<&str> = checks.iter().filter(|c| c.state == state).map(|c| c.name.as_str()).collect();
                if !hits.is_empty() {
                    println!("{label} ({}): {}", hits.len(), terminal_text(&hits.join(", ")));
                }
            }
            let current = checks.iter().filter(|c| c.state == UpdateState::Current).count();
            let manual = checks.iter().filter(|c| c.state == UpdateState::Manual).count();
            println!("Current: {current} · Manual: {manual}");
            Ok(())
        }
        SkillsCmd::Update { names, force, json } => {
            let reports = store.sync_skills(selected(&names), force)?;
            let updated: Vec<String> = reports.iter().filter(|r| r.outcome == SyncOutcome::Updated).map(|r| r.name.clone()).collect();
            if json {
                println!(
                    "{}",
                    json!({
                        "updated": updated,
                        "skills": reports.iter().map(|r| json!({"name": r.name, "outcome": outcome_name(&r.outcome)})).collect::<Vec<_>>(),
                    })
                );
                return Ok(());
            }
            if !updated.is_empty() {
                println!("Updated {}: {}", updated.len(), terminal_text(&updated.join(", ")));
            }
            for report in &reports {
                match &report.outcome {
                    SyncOutcome::Diverged => println!("Kept your edits: {} (use --force to replace them)", terminal_text(&report.name)),
                    SyncOutcome::LocalUnreadable(reason) => {
                        println!("Kept {} because its local copy can't be read: {}", terminal_text(&report.name), terminal_text(reason))
                    }
                    SyncOutcome::MissingUpstream(path) => {
                        println!("Missing upstream for {}: {}", terminal_text(&report.name), terminal_text(&path.display().to_string()));
                    }
                    _ => {}
                }
            }
            let same = reports.iter().filter(|r| r.outcome == SyncOutcome::UpToDate).count();
            let manual = reports.iter().filter(|r| r.outcome == SyncOutcome::Manual).count();
            println!("Current: {same} · Manual: {manual}");
            Ok(())
        }
        SkillsCmd::Show { name, file, json } => {
            if json {
                let manifest = store.skill_manifest(&name)?;
                println!(
                    "{}",
                    json!({
                        "name": manifest.name,
                        "description": manifest.description,
                        "frontmatter": manifest.frontmatter,
                        "files": manifest.files.iter().map(|f| json!({"path": f.path, "digest": f.digest, "size": f.size})).collect::<Vec<_>>(),
                    })
                );
                return Ok(());
            }
            let rel = file.as_deref().unwrap_or(feeder_core::skills::SKILL_FILE);
            let content = store.read_skill_file(&name, rel)?;
            match String::from_utf8(content.bytes) {
                Ok(text) => print!("{}", terminal_text(&text)),
                Err(bytes) => println!("[{} · {} bytes, not text]", content.mime_type, bytes.as_bytes().len()),
            }
            Ok(())
        }
        SkillsCmd::Create { name, description, body, file, json } => {
            let body = match (body, file) {
                (Some(body), None) => body,
                (None, Some(path)) => {
                    std::fs::read_to_string(&path).map_err(|e| CliError::new(format!("can't read {}: {e}", path.display())))?
                }
                (None, None) => crate::read_body(&[])?,
                (Some(_), Some(_)) => return Err("pass either --body or --file, not both".into()),
            };
            let draft = SkillDraft::new(&name, &description, body);
            let skill = store.create_skill(&draft)?;
            if json {
                println!("{}", json!({ "skill": { "name": skill.name, "description": skill.description, "files": skill.files } }));
            } else {
                println!("Created skill {}: {}", terminal_text(&skill.name), terminal_text(&skill.description));
            }
            Ok(())
        }
        SkillsCmd::Remove { name, yes } => {
            if !yes {
                return Err(format!("this removes skill {name} from the hub; run again with --yes").into());
            }
            store.remove_skill(&name)?;
            println!("Removed skill {}.", terminal_text(&name));
            Ok(())
        }
        SkillsCmd::Guide => {
            print!("{SKILLS_GUIDE}");
            Ok(())
        }
    }
}

fn list(store: &Store, json: bool) -> CliResult<()> {
    let skills = store.skills()?;
    if json {
        println!(
            "{}",
            json!({
                "skills": skills.iter().map(|s| json!({
                    "name": s.name,
                    "description": s.description,
                    "state": state_label(s.state()),
                    "files": s.files,
                    "bytes": s.bytes,
                    "source": s.source,
                    "source_repo": s.source_repo,
                })).collect::<Vec<_>>()
            })
        );
        return Ok(());
    }
    if skills.is_empty() {
        println!("No skills yet. Gather them with `feeder skills install`.");
        return Ok(());
    }
    println!("{:<32} {:<8} {:>6}  SOURCE", "NAME", "STATE", "FILES");
    for skill in skills {
        println!(
            "{:<32} {:<8} {:>6}  {}",
            terminal_text(&skill.name),
            state_label(skill.state()),
            skill.files,
            skill.source_repo.as_ref().map_or_else(
                || skill.source.as_ref().map_or_else(|| "manual".to_string(), |path| terminal_text(&path.display().to_string())),
                |repo| format!("github.com/{repo}"),
            )
        );
    }
    Ok(())
}

fn sources(json: bool) -> CliResult<()> {
    let roots = default_skill_roots();
    if json {
        println!("{}", json!({ "sources": roots.iter().map(|r| json!({"tool": r.tool, "path": r.path})).collect::<Vec<_>>() }));
        return Ok(());
    }
    if roots.is_empty() {
        println!("No agent skill folders were found on this Mac.");
        return Ok(());
    }
    for root in roots {
        println!("{:<20} {}", terminal_text(root.tool), terminal_text(&root.path.display().to_string()));
    }
    Ok(())
}

fn selected(names: &[String]) -> Option<&[String]> {
    (!names.is_empty()).then_some(names)
}

fn state_label(state: SkillState) -> &'static str {
    match state {
        SkillState::Manual => "manual",
        SkillState::Synced => "synced",
        SkillState::Edited => "edited",
    }
}

fn state_name(state: UpdateState) -> &'static str {
    match state {
        UpdateState::Manual => "manual",
        UpdateState::Current => "current",
        UpdateState::Available => "available",
        UpdateState::Diverged => "diverged",
        UpdateState::Missing => "missing",
    }
}

fn outcome_name(outcome: &SyncOutcome) -> &'static str {
    match outcome {
        SyncOutcome::Manual => "manual",
        SyncOutcome::UpToDate => "current",
        SyncOutcome::Updated => "updated",
        SyncOutcome::Diverged => "diverged",
        SyncOutcome::MissingUpstream(_) => "missing",
        SyncOutcome::LocalUnreadable(_) => "unreadable",
    }
}
