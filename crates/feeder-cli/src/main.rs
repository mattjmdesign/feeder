mod backup;
mod commands;
mod error;
mod gardener;
mod mcp;
mod notebook;
mod render;
mod skills;
#[cfg(test)]
mod test_support;
mod web;

use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use feeder_core::{FeedUpdate, GUIDE, Project, Store, TodoItem, agent_from_env, detect_project};
use serde_json::json;

use error::{CliError, CliResult};

#[derive(Parser)]
#[command(name = "feeder", version, about = "Leave and read short project updates for Feeder")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Post an update to a project's feed (1–3 short blocks). `feeder guide` shows how to write one.")]
    #[command(after_long_help = GUIDE)]
    Post {
        #[arg(help = "The update. Omit it, or pass `-`, to read it from stdin.")]
        message: Vec<String>,
        #[arg(help = "Project name. Defaults to the git repository (or folder) of --dir.")]
        #[arg(short, long)]
        project: Option<String>,
        #[arg(help = "Who's posting, e.g. \"Claude Code\". Detected from the tool you run it in.")]
        #[arg(short, long)]
        agent: Option<String>,
        #[arg(help = "Screenshot(s) or short video clip(s) to attach (repeat up to 8× for a carousel).")]
        #[arg(short, long)]
        screenshot: Vec<PathBuf>,
        #[arg(help = "Git branch name. Defaults to the current branch of --dir.")]
        #[arg(short, long)]
        branch: Option<String>,
        #[arg(help = "Optional diff stat override (auto-detected from git when omitted).")]
        #[arg(long)]
        diff_stat: Option<String>,
        #[arg(help = "The folder to detect the project from. Defaults to the current folder.")]
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Edit an existing update's text body.")]
    Edit {
        #[arg(help = "Update id.")]
        id: i64,
        #[arg(help = "The new update text. Omit it, or pass `-`, to read it from stdin.")]
        message: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Delete a single update (and its stored media).")]
    #[command(alias = "rm-update")]
    DeleteUpdate {
        #[arg(help = "Update id.")]
        id: i64,
        #[arg(help = "Required: confirms the deletion.")]
        #[arg(long)]
        yes: bool,
    },
    #[command(about = "Show a project's latest updates, newest first.")]
    Feed {
        #[arg(help = "Project name. Defaults to the project of the current folder.")]
        project: Option<String>,
        #[arg(short = 'n', long, default_value_t = 5)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Reply to an update card (human answer/decision or agent follow-up).")]
    Reply {
        #[arg(help = "Update id.")]
        id: i64,
        #[arg(help = "Reply message. Omit or pass `-` to read from stdin.")]
        message: Vec<String>,
        #[arg(help = "Author name (defaults to \"You\" for human replies or detected agent with --from-agent).")]
        #[arg(short, long)]
        agent: Option<String>,
        #[arg(help = "Mark this reply as coming from an agent instead of the user.")]
        #[arg(long)]
        from_agent: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Show replies (optionally only unread human replies) and mark them read.")]
    Replies {
        #[arg(short, long)]
        project: Option<String>,
        #[arg(long)]
        unread: bool,
        #[arg(long)]
        mark_read: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "View or update a project's pinned brief (`Goal / Focus / Commands`).")]
    Brief {
        #[arg(help = "New brief text. Omit to print the current brief.")]
        text: Vec<String>,
        #[arg(short, long)]
        project: Option<String>,
        #[arg(help = "Clear the pinned brief.")]
        #[arg(long)]
        clear: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Gather agent skills into one shared hub served over MCP.")]
    Skills {
        #[command(subcommand)]
        action: Option<skills::SkillsCmd>,
    },
    #[command(about = "The shared library of lessons: fixes, pitfalls, patterns and decisions across projects.")]
    #[command(visible_aliases = ["library", "lib", "nb", "kb"])]
    Notebook {
        #[command(subcommand)]
        action: Option<notebook::NotebookCmd>,
    },
    #[command(about = "Save a link or pasted guide into the Library as a captured note.")]
    Capture {
        #[arg(help = "Source URL. Detected from the text when omitted.")]
        #[arg(long)]
        url: Option<String>,
        #[arg(help = "Title. Defaults to the first line of the text or the URL host.")]
        #[arg(long)]
        title: Option<String>,
        #[arg(help = "Author or handle shown in the source line.")]
        #[arg(long)]
        author: Option<String>,
        #[arg(help = "The pasted text or guide. Omit to read it from stdin.")]
        #[arg(long)]
        text: Option<String>,
        #[arg(help = "Extra Library tags. `captured` is always added.")]
        #[arg(long, value_delimiter = ',')]
        tag: Vec<String>,
        #[arg(help = "Project to file it under. Defaults to the current folder's project.")]
        #[arg(short, long)]
        project: Option<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Flag Notebook knowledge that is missing, wrong or outdated for Curator to review.")]
    Flag {
        #[arg(help = "What's missing or wrong.")]
        note: Vec<String>,
        #[arg(help = "Flag a Feed thread and its replies for Curator to review.")]
        #[arg(long, conflicts_with_all = ["note", "kind", "page", "suggest", "suggest_file", "project", "shared"])]
        update: Option<i64>,
        #[arg(help = "`missing` (default), `wrong` or `outdated`.")]
        #[arg(long)]
        kind: Option<String>,
        #[arg(help = "The page that's wrong or outdated.")]
        #[arg(long)]
        page: Option<i64>,
        #[arg(help = "The correct information, if you know it.")]
        #[arg(long, conflicts_with = "suggest_file")]
        suggest: Option<String>,
        #[arg(help = "Read a Markdown suggestion draft from a file.")]
        #[arg(long, conflicts_with = "suggest")]
        suggest_file: Option<PathBuf>,
        #[arg(help = "The project you're working in. Defaults to the current folder's project.")]
        #[arg(short, long)]
        project: Option<String>,
        #[arg(help = "Flag a cross-project shared gap instead of tying it to the current folder's project.")]
        #[arg(long, conflicts_with_all = ["project", "update"])]
        shared: bool,
        #[arg(short, long)]
        agent: Option<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "List open flags (or all with --all), or dismiss one.")]
    Flags {
        #[arg(long)]
        all: bool,
        #[arg(help = "Dismiss this flag.")]
        #[arg(long)]
        dismiss: Option<i64>,
        #[arg(help = "Why it's dismissed.")]
        #[arg(long, requires = "dismiss")]
        reason: Option<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Ask a Notebook question or review flagged notes with Curator.")]
    #[command(name = "curator", visible_alias = "gardener")]
    Gardener {
        #[command(subcommand)]
        action: gardener::GardenerCmd,
    },
    #[command(about = "Manage a project's optional to-do list.")]
    Todo {
        #[command(subcommand)]
        action: Option<TodoCmd>,
        #[arg(short, long)]
        project: Option<String>,
        #[arg(help = "Show only open (unchecked) to-dos.")]
        #[arg(long)]
        open: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Emit or clear a live \"working\" pulse on a project's orb.")]
    Pulse {
        #[arg(help = "Short activity status, e.g. \"Refactoring auth\".")]
        status: Vec<String>,
        #[arg(short, long)]
        project: Option<String>,
        #[arg(short, long)]
        agent: Option<String>,
        #[arg(short, long)]
        branch: Option<String>,
        #[arg(help = "Time-to-live in seconds (default 120).")]
        #[arg(long, default_value_t = 120)]
        ttl: u64,
        #[arg(help = "Clear the pulse for this project and agent.")]
        #[arg(long)]
        clear: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Install (or remove) a quiet git post-commit hook in a repository.")]
    InstallHook {
        #[arg(help = "Repository folder (defaults to current directory).")]
        dir: Option<PathBuf>,
        #[arg(help = "Remove the Feeder hook instead of installing it.")]
        #[arg(long)]
        remove: bool,
    },
    #[command(about = "Internal handler invoked by git's post-commit hook.")]
    #[command(hide = true)]
    HookPostCommit { dir: Option<PathBuf> },
    #[command(about = "Start the local / Tailscale companion HTTP server.")]
    Serve {
        #[arg(help = "Address and port to bind (e.g. 127.0.0.1:7331 or your Tailscale IP).")]
        #[arg(long, default_value = "127.0.0.1:7331")]
        bind: String,
        #[arg(help = "Bearer token required when binding beyond localhost (or set FEEDER_TOKEN).")]
        #[arg(long)]
        token: Option<String>,
    },
    #[command(about = "List projects, most recently active first.")]
    Projects {
        #[arg(help = "Show only archived projects.")]
        #[arg(long)]
        archived: bool,
        #[arg(help = "Show both active and archived projects.")]
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Add a project without posting to it, optionally under a nickname.")]
    Add {
        #[arg(help = "The project folder. Defaults to the current folder's git repository.")]
        dir: Option<PathBuf>,
        #[arg(help = "A nickname to show instead of the folder name.")]
        #[arg(short, long)]
        name: Option<String>,
    },
    #[command(about = "Give a project a nickname (found by its old name or folder name). \"\" restores the folder name.")]
    Rename { project: String, name: String },
    #[command(about = "Hide a project from the active Home shelf and global Feed without deleting its history.")]
    Archive {
        #[arg(help = "Project name. Defaults to the project of the current folder.")]
        project: Option<String>,
    },
    #[command(about = "Restore an archived project to the active Home shelf and global Feed.")]
    Unarchive {
        #[arg(help = "Project name. Defaults to the project of the current folder.")]
        project: Option<String>,
    },
    #[command(about = "Pin a project so it stays anchored first on Home.")]
    Pin {
        #[arg(help = "Project name. Defaults to the project of the current folder.")]
        project: Option<String>,
    },
    #[command(about = "Unpin a project.")]
    Unpin {
        #[arg(help = "Project name. Defaults to the project of the current folder.")]
        project: Option<String>,
    },
    #[command(about = "Search updates across projects.")]
    Search {
        query: String,
        #[arg(short, long)]
        project: Option<String>,
        #[arg(long)]
        archived: bool,
        #[arg(short = 'n', long, default_value_t = 10)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Mark a project (or --all active projects) as read.")]
    Seen {
        #[arg(help = "Project name. Defaults to the project of the current folder.")]
        project: Option<String>,
        #[arg(help = "Mark every active project as read.")]
        #[arg(long)]
        all: bool,
    },
    #[command(about = "Dismiss the \"needs you\" flag on a project's latest update or a specific update id.")]
    Dismiss {
        #[arg(help = "Project name. Defaults to the project of the current folder.")]
        project: Option<String>,
        #[arg(help = "Specific update id to dismiss instead of the project's latest update.")]
        #[arg(long)]
        id: Option<i64>,
    },
    #[command(about = "Delete a project, its feed and its screenshots.")]
    Remove {
        project: String,
        #[arg(help = "Required: confirms the deletion.")]
        #[arg(long)]
        yes: bool,
    },
    #[command(about = "Run the MCP server on stdio (agent tools start this themselves; it's local only).")]
    Mcp {
        #[arg(long, conflicts_with_all = ["gardener", "gardener_run"], help = "Offer only read-only skill discovery and retrieval.")]
        skills_only: bool,
        #[arg(help = "Offer only the Notebook gardener's tools (Feeder starts this for a gardener session).")]
        #[arg(long, hide = true, requires = "gardener_run")]
        gardener: bool,
        #[arg(long, hide = true, requires = "gardener")]
        gardener_run: Option<i64>,
    },
    #[command(
        about = "Connect Feeder to your agent tools: the MCP server, plus the writing skill.",
        long_about = "Connect Feeder to your agent tools: the MCP server, plus the writing skill.\n\nWith no tools named it lists them; `--all` connects every one found on this Mac.\n`--remove` disconnects instead; `--remove --all` also deletes the skills, which is\neverything to undo before deleting Feeder.\nTools: claude-code, claude-desktop, codex, cursor, antigravity, t3-code, opencode."
    )]
    Setup {
        tools: Vec<String>,
        #[arg(long)]
        all: bool,
        #[arg(help = "Print the config each tool needs instead of changing anything.")]
        #[arg(long)]
        print: bool,
        #[arg(help = "Disconnect the named tools (or, with `--all`, every tool) instead of connecting them.")]
        #[arg(long, conflicts_with = "print")]
        remove: bool,
        #[arg(help = "Set a custom nickname for one named tool (pass \"\" to clear it).")]
        #[arg(long, conflicts_with_all = ["all", "print", "remove"])]
        nickname: Option<String>,
    },
    #[command(about = "How to write a good update (the same guide agents get).")]
    Guide,
    #[command(about = "Print where the store lives.")]
    Where,
    #[command(about = "Write a portable backup of Feeder's database, media, skills and settings.")]
    Backup {
        #[arg(help = "Folder to write the backup into. It must be missing or empty.")]
        dir: PathBuf,
        #[arg(help = "Check an existing backup instead of writing one.")]
        #[arg(long)]
        verify: bool,
    },
    #[command(about = "Restore a backup into an empty folder without overwriting a live store.")]
    Restore {
        #[arg(help = "Backup folder to restore.")]
        dir: PathBuf,
        #[arg(help = "Folder to write the restored data into. It must be missing or empty.")]
        #[arg(long)]
        dest: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum TodoCmd {
    #[command(about = "List to-dos for a project (default when no subcommand is given).")]
    List {
        #[arg(short, long)]
        project: Option<String>,
        #[arg(help = "Show only open (unchecked) to-dos.")]
        #[arg(long)]
        open: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Add a to-do item to a project's checklist.")]
    Add {
        #[arg(help = "To-do title (omit or pass `-` to read from stdin).")]
        title: Vec<String>,
        #[arg(short, long)]
        project: Option<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Mark a to-do item done (or pass --reopen to uncheck it).")]
    Done {
        #[arg(help = "To-do id.")]
        id: i64,
        #[arg(help = "Reopen a completed to-do instead of marking it done.")]
        #[arg(long)]
        reopen: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Rename an existing to-do item.")]
    Edit {
        #[arg(help = "To-do id.")]
        id: i64,
        #[arg(help = "New to-do title.")]
        title: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Delete a single to-do item.")]
    #[command(alias = "delete")]
    Rm {
        #[arg(help = "To-do id.")]
        id: i64,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Clear completed to-dos (or --all to clear the whole checklist).")]
    Clear {
        #[arg(short, long)]
        project: Option<String>,
        #[arg(help = "Remove every to-do for this project, including open ones.")]
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result: CliResult<()> = match cli.command {
        Command::Mcp { gardener_run, skills_only, .. } => {
            let role = if skills_only { mcp::Role::Skills } else { gardener_run.map_or(mcp::Role::Agent, mcp::Role::Gardener) };
            mcp::serve(role).map_err(CliError::from)
        }
        Command::Serve { bind, token } => {
            let token = token.or_else(|| std::env::var("FEEDER_TOKEN").ok().filter(|t| !t.is_empty()));
            web::serve(&bind, token.as_deref()).map_err(CliError::from)
        }
        Command::Guide => {
            print!("{GUIDE}");
            Ok(())
        }
        Command::Setup { tools, all, print, remove, nickname } => {
            let mut out = std::io::stdout().lock();
            commands::setup_tools(&commands::SetupArgs { tools, all, print, remove, nickname }, &mut out)
        }
        Command::Where => {
            println!("{}", feeder_core::data_dir().display());
            Ok(())
        }
        Command::Backup { dir, verify } => backup::run(&dir, verify),
        Command::Restore { dir, dest } => backup::restore(&dir, &dest),
        command => run(command),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("feeder: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> CliResult<()> {
    let store = Store::open_default()?;
    feeder_gardener::migrate(&store)?;
    match command {
        Command::Post { message, project, agent, screenshot, branch, diff_stat, dir, json } => {
            let mut out = std::io::stdout().lock();
            commands::post(&store, commands::PostArgs { message, project, agent, screenshot, branch, diff_stat, dir, json }, &mut out)
        }
        Command::Edit { id, message, json } => {
            commands::edit(&store, &commands::EditArgs { id, message, json }, &mut std::io::stdout().lock())
        }
        Command::DeleteUpdate { id, yes } => commands::delete_update(&store, id, yes, &mut std::io::stdout().lock()),
        Command::Feed { project, limit, json } => {
            let mut out = std::io::stdout().lock();
            commands::feed(&store, &commands::FeedArgs { project, limit, json }, &mut out)
        }
        Command::Reply { id, message, agent, from_agent, json } => {
            commands::reply(&store, commands::ReplyArgs { id, message, agent, from_agent, json }, &mut std::io::stdout().lock())
        }
        Command::Replies { project, unread, mark_read, json } => {
            commands::replies(&store, &commands::RepliesArgs { project, unread, mark_read, json }, &mut std::io::stdout().lock())
        }
        Command::Brief { text, project, clear, json } => {
            commands::brief(&store, &commands::BriefArgs { text, project, clear, json }, &mut std::io::stdout().lock())
        }
        Command::Todo { action, project, open, json } => {
            let mut out = std::io::stdout().lock();
            commands::todo(&store, action, project, open, json, &mut out)
        }
        Command::Notebook { action } => {
            let author = agent_from_env().unwrap_or_else(|| feeder_core::HUMAN_AUTHOR.to_string());
            notebook::run(&store, action, &author)
        }
        Command::Capture { url, title, author, text, tag, project, json } => {
            notebook::capture(&store, notebook::CaptureArgs { url, title, author, text, tag, project, json })
        }
        Command::Skills { action } => skills::run(&store, action),
        Command::Flag { note, update, kind, page, suggest, suggest_file, project, shared, agent, json } => {
            commands::flag(&store, commands::FlagArgs { note, update, kind, page, suggest, suggest_file, project, shared, agent, json })
        }
        Command::Flags { all, dismiss, reason, json } => gardener::flags(&store, all, dismiss, reason, json),
        Command::Gardener { action } => gardener::run(&store, action),
        Command::Pulse { status, project, agent, branch, ttl, clear, json } => {
            commands::pulse(&store, commands::PulseArgs { status, project, agent, branch, ttl, clear, json }, &mut std::io::stdout().lock())
        }
        Command::InstallHook { dir, remove } => commands::install_hook(&store, dir, remove, &mut std::io::stdout().lock()),
        Command::HookPostCommit { dir } => commands::hook_post_commit(&store, dir),
        Command::Projects { archived, all, json } => {
            commands::projects(&store, &commands::ProjectsArgs { archived, all, json }, &mut std::io::stdout().lock())
        }
        Command::Add { dir, name } => commands::add_project(&store, commands::AddArgs { dir, name }, &mut std::io::stdout().lock()),
        Command::Rename { project, name } => commands::rename_project(&store, &project, &name, &mut std::io::stdout().lock()),
        Command::Archive { project } => commands::set_archived(&store, project.as_deref(), true, &mut std::io::stdout().lock()),
        Command::Unarchive { project } => commands::set_archived(&store, project.as_deref(), false, &mut std::io::stdout().lock()),
        Command::Pin { project } => commands::set_pinned(&store, project.as_deref(), true, &mut std::io::stdout().lock()),
        Command::Unpin { project } => commands::set_pinned(&store, project.as_deref(), false, &mut std::io::stdout().lock()),
        Command::Search { query, project, archived, limit, json } => {
            commands::search(&store, &commands::SearchArgs { query, project, archived, limit, json }, &mut std::io::stdout().lock())
        }
        Command::Seen { project, all } => commands::seen(&store, project.as_deref(), all, &mut std::io::stdout().lock()),
        Command::Dismiss { project, id } => commands::dismiss(&store, project.as_deref(), id, &mut std::io::stdout().lock()),
        Command::Remove { project, yes } => commands::remove(&store, &project, yes, &mut std::io::stdout().lock()),
        Command::Mcp { .. }
        | Command::Serve { .. }
        | Command::Where
        | Command::Guide
        | Command::Setup { .. }
        | Command::Backup { .. }
        | Command::Restore { .. } => Err("this command runs before the store opens".into()),
    }
}

pub(crate) fn read_body(message: &[String]) -> CliResult<String> {
    if message.is_empty() || (message.len() == 1 && message[0] == "-") {
        if std::io::stdin().is_terminal() {
            return Err("give the update as an argument or on stdin".into());
        }
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        Ok(message.join(" "))
    }
}

pub(crate) fn default_agent() -> String {
    agent_from_env().unwrap_or_else(|| "Unknown agent".into())
}

pub(crate) fn absolute(p: &std::path::Path) -> PathBuf {
    if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().map(|d| d.join(p)).unwrap_or(p.to_path_buf()) }
}

fn find(store: &Store, name: &str) -> CliResult<Project> {
    store.find_project(name)?.ok_or_else(|| CliError::new(format!("no project called {name}")))
}

pub(crate) fn resolve_existing(store: &Store, name: Option<&str>) -> CliResult<Project> {
    match name {
        Some(n) => find(store, n),
        None => {
            let here = detect_project(&std::env::current_dir()?);
            store.find_detected(&here)?.ok_or_else(|| CliError::new(format!("{} has no feed yet; post to it first", here.name)))
        }
    }
}

fn current_project(store: &Store) -> CliResult<Option<Project>> {
    let here = detect_project(&std::env::current_dir()?);
    Ok(store.find_detected(&here)?)
}

pub(crate) fn project_json(p: &Project) -> serde_json::Value {
    json!({
        "id": p.id,
        "slug": p.slug,
        "name": p.name,
        "folder": p.folder(),
        "path": p.path,
        "archived": p.archived,
        "pinned": p.pinned,
        "brief": p.brief,
    })
}

pub(crate) fn update_json(u: &FeedUpdate) -> serde_json::Value {
    let media_kind = u.media_kind().map(|k| match k {
        feeder_core::MediaKind::Image => "image",
        feeder_core::MediaKind::Video => "video",
    });
    let media: Vec<_> = u
        .media
        .iter()
        .map(|m| {
            let kind = m.kind().map(|k| match k {
                feeder_core::MediaKind::Image => "image",
                feeder_core::MediaKind::Video => "video",
            });
            json!({
                "id": m.id,
                "position": m.position,
                "path": m.path,
                "kind": kind,
                "w": m.width,
                "h": m.height,
                "caption": m.caption,
            })
        })
        .collect();
    json!({
        "id": u.id,
        "agent": u.agent,
        "body": u.body,
        "screenshot": u.screenshot,
        "media": media,
        "media_kind": media_kind,
        "media_w": u.media_w,
        "media_h": u.media_h,
        "branch": u.branch,
        "diff_stat": u.diff_stat,
        "commit_sha": u.commit_sha,
        "created_at": u.created_at,
        "attention_dismissed_at": u.attention_dismissed_at,
    })
}

pub(crate) fn todo_json(t: &TodoItem) -> serde_json::Value {
    json!({
        "id": t.id,
        "project_id": t.project_id,
        "title": t.title,
        "done": t.done,
        "position": t.position,
        "created_at": t.created_at,
        "completed_at": t.completed_at,
    })
}
