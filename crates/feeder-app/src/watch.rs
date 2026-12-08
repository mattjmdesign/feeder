use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use feeder_core::gardener::{Backend, ChatSummary, Run, RunStatus};
use feeder_core::skills::{BlockKind, DisabledSkill, SkillBlock, SkillEvent, SkillInstall, SkillSuggestion};
use feeder_core::{
    CalendarEvent, Change, FeedReviewStatus, FeedUpdate, Flag, FlagStatus, GARDENER, HUMAN_AUTHOR, NotebookStamp, OnSimilar, Page,
    PageDraft, PageFilter, ProjectSummary, Proposal, Reply, Settings, Skill, Standing, Store, Task, TaskStatus, now_ms,
};
use feeder_gardener::GardenerStoreExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Want {
    pub project: Option<i64>,
    pub limit: usize,
    pub through_update: Option<i64>,
    pub visible: bool,
}

pub const TIMELINE_PAGE: usize = 25;

enum Msg {
    Want(Want),
    Search(String),
    Rename(i64, String),
    SetBrief(i64, Option<String>),
    SetArchived(i64, bool),
    SetPinned(i64, bool),
    MarkSeen(i64),
    MarkAllSeen,
    SetAttentionDismissed(i64, bool),
    EditUpdate(i64, String),
    DeleteUpdate(i64),
    AddReply(i64, String),
    SaveSettings(Settings),
    Notebook(NotebookOp),
    Timeline(usize),
    CuratorChat(Option<i64>),
    SetBackends(Vec<Backend>),
    SyncSkills,
    PreviewSkillSync,
    ClearSkillActivity,
    Skills(SkillOp),
    Workspace(WorkspaceOp),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceOp {
    Task(i64, TaskStatus),
    AddTask(String, TaskStatus),
    DeleteTask(i64),
    RemoveEvent(i64),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkspaceData {
    pub tasks: Vec<Task>,
    pub events: Vec<CalendarEvent>,
}

const WORKSPACE_LIST: usize = 500;
const CALENDAR_BEHIND_MS: i64 = 21 * 86_400_000;
const CALENDAR_AHEAD_MS: i64 = 56 * 86_400_000;

fn workspace_data(s: &Store) -> feeder_core::Result<WorkspaceData> {
    let now = now_ms();
    Ok(WorkspaceData {
        tasks: s.tasks(None, None, WORKSPACE_LIST)?,
        events: s.calendar_events(now - CALENDAR_BEHIND_MS, now + CALENDAR_AHEAD_MS)?,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillOp {
    SetShared { name: String, shared: bool },
    Disable(Vec<String>),
    Restore(String),
    Delete(Vec<String>),
    DeletePackage { repo: String, names: Vec<String> },
    Allow(BlockKind, String),
    ApplySuggestion { id: i64, names: Vec<String> },
    DismissSuggestion(i64),
}

pub type SkillInstalls = BTreeMap<String, Vec<SkillInstall>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillNotice {
    pub title: String,
    pub description: String,
}

#[derive(Clone, Debug)]
pub enum FailedWrite {
    Reply { update_id: i64, body: String },
    EditUpdate { update_id: i64, body: String },
    Brief { project_id: i64, body: Option<String> },
    Rename { project_id: i64, name: String },
    Task { title: String, status: TaskStatus },
    CreatePage(PageDraft),
    RevisePage { id: i64, draft: PageDraft },
}

pub enum NotebookOp {
    Create(PageDraft),
    Revise(i64, PageDraft),
    ToggleTask(i64, usize, bool),
    SetStanding(i64, Standing),
    Delete(i64),
    Revert(i64),
    ApplyProposal(i64),
    DismissProposal(i64),
    FlagUpdate(i64),
    DeleteChat(i64),
}

enum WriteOp {
    Rename { id: i64, name: String },
    Brief { id: i64, body: Option<String> },
    Archived { id: i64, archived: bool },
    Pinned { id: i64, pinned: bool },
    Seen(i64),
    AllSeen,
    Attention { id: i64, dismissed: bool },
    Edit { id: i64, body: String },
    Delete(i64),
    Reply { update_id: i64, body: String },
    Notebook(NotebookOp),
    Workspace(WorkspaceOp),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GardenerView {
    pub changes: Vec<Change>,
    pub proposals: Vec<Proposal>,
    pub open_flags: Vec<Flag>,
    pub open_flag_count: usize,
    pub last_run: Option<Run>,
    pub running: Option<Run>,
    pub chats: Vec<ChatSummary>,
    pub backends: Vec<Backend>,
}

const GARDENER_LIST: usize = 30;
const SKILL_ACTIVITY_SHOWN: usize = 300;
const INSTALL_RESCAN: Duration = Duration::from_secs(20);

fn gardener_view(s: &Store, backends: &[Backend], chat_run: Option<i64>) -> feeder_core::Result<GardenerView> {
    let mut changes = s.changes(Some(GARDENER), None, GARDENER_LIST)?;
    let mut proposals = s.curator_proposals(GARDENER_LIST)?;
    for p in s.pending_curator_proposals(100)? {
        if !proposals.iter().any(|existing| existing.id == p.id) {
            proposals.push(p);
        }
    }
    if let Some(run_id) = chat_run {
        let runs = feeder_gardener::GardenerStore::new(s)?;
        for p in s.curator_proposals_for_chat(&runs, run_id)? {
            if !proposals.iter().any(|existing| existing.id == p.id) {
                proposals.push(p);
            }
        }
        for c in s.curator_changes_for_chat(&runs, run_id)? {
            if !changes.iter().any(|existing| existing.id == c.id) {
                changes.push(c);
            }
        }
    }
    Ok(GardenerView {
        changes,
        proposals,
        open_flags: s.flags(Some(FlagStatus::Open), GARDENER_LIST)?,
        open_flag_count: s.open_flag_count()?,
        last_run: s.gardener_runs(1)?.into_iter().find(|r| r.status != RunStatus::Running),
        running: s.running_gardener()?,
        chats: s.curator_chats(GARDENER_LIST)?,
        backends: backends.to_vec(),
    })
}

#[derive(Default)]
struct Loaded {
    projects: Vec<ProjectSummary>,
    feed: Vec<FeedUpdate>,
    timeline: Vec<FeedUpdate>,
    replies: HashMap<i64, Vec<Reply>>,
    review_statuses: HashMap<i64, FeedReviewStatus>,
    search_hits: Vec<FeedUpdate>,
    pages: Option<Vec<Page>>,
    skills: Vec<Skill>,
    skill_activity: Vec<SkillEvent>,
    disabled_skills: Vec<DisabledSkill>,
    skill_suggestion: Option<SkillSuggestion>,
    skill_blocks: Vec<SkillBlock>,
    gardener: GardenerView,
    workspace: WorkspaceData,
}

#[derive(Default)]
pub struct Snapshot {
    pub projects: Vec<ProjectSummary>,
    pub want: Want,
    pub feed: Vec<FeedUpdate>,
    pub timeline: Vec<FeedUpdate>,
    pub timeline_limit: usize,
    pub replies: HashMap<i64, Vec<Reply>>,
    pub review_statuses: HashMap<i64, FeedReviewStatus>,
    pub search_query: String,
    pub search_hits: Vec<FeedUpdate>,
    pub pages: Option<Vec<Page>>,
    pub skills: Option<Vec<Skill>>,
    pub skill_activity: Option<Vec<SkillEvent>>,
    pub skill_installs: Option<SkillInstalls>,
    pub disabled_skills: Option<Vec<DisabledSkill>>,
    pub skill_suggestion: Option<Option<SkillSuggestion>>,
    pub skill_blocks: Option<Vec<SkillBlock>>,
    pub skills_notice: Option<SkillNotice>,
    pub gardener: Option<GardenerView>,
    pub workspace: Option<WorkspaceData>,
    pub agent_apps: Vec<(String, PathBuf)>,
    pub error: Option<String>,
    pub mutation_error: Option<String>,
    pub created_page: Option<i64>,
    pub skills_sync_message: Option<String>,
    pub skill_sync_preview: Option<Result<feeder_core::skills::SyncPreview, String>>,
    pub failed_writes: Vec<FailedWrite>,
}

fn failed_write_of(op: &WriteOp) -> Option<FailedWrite> {
    match op {
        WriteOp::Rename { id, name } => Some(FailedWrite::Rename { project_id: *id, name: name.clone() }),
        WriteOp::Brief { id, body } => Some(FailedWrite::Brief { project_id: *id, body: body.clone() }),
        WriteOp::Edit { id, body } => Some(FailedWrite::EditUpdate { update_id: *id, body: body.clone() }),
        WriteOp::Reply { update_id, body } => Some(FailedWrite::Reply { update_id: *update_id, body: body.clone() }),
        WriteOp::Workspace(WorkspaceOp::AddTask(title, status)) => Some(FailedWrite::Task { title: title.clone(), status: *status }),
        WriteOp::Notebook(NotebookOp::Create(draft)) => Some(FailedWrite::CreatePage(draft.clone())),
        WriteOp::Notebook(NotebookOp::Revise(id, draft)) => Some(FailedWrite::RevisePage { id: *id, draft: draft.clone() }),
        _ => None,
    }
}

fn apply_write(s: &Store, op: WriteOp, failed: &mut Vec<FailedWrite>, created: &mut Option<i64>) -> Option<String> {
    let recoverable = failed_write_of(&op);
    let error = apply_write_op(s, op, created);
    if error.is_some()
        && let Some(recoverable) = recoverable
    {
        failed.push(recoverable);
    }
    error
}

fn apply_write_op(s: &Store, op: WriteOp, created: &mut Option<i64>) -> Option<String> {
    match op {
        WriteOp::Rename { id, name } => s.rename_project(id, &name).err().map(|e| format!("Rename failed: {e}")),
        WriteOp::Brief { id, body } => s.set_project_brief(id, body.as_deref()).err().map(|e| format!("Brief update failed: {e}")),
        WriteOp::Archived { id, archived } => s.set_archived(id, archived).err().map(|e| format!("Archive failed: {e}")),
        WriteOp::Pinned { id, pinned } => s.set_pinned(id, pinned).err().map(|e| format!("Pin failed: {e}")),
        WriteOp::Seen(id) => s.mark_seen(id).err().map(|e| format!("Mark read failed: {e}")),
        WriteOp::AllSeen => s.mark_all_seen().err().map(|e| format!("Mark read failed: {e}")),
        WriteOp::Attention { id, dismissed } => {
            let result = if dismissed { s.dismiss_attention(id) } else { s.undismiss_attention(id) };
            result.err().map(|e| format!("Dismiss failed: {e}"))
        }
        WriteOp::Edit { id, body } => s.edit_update(id, &body).err().map(|e| format!("Edit failed: {e}")),
        WriteOp::Delete(id) => s.delete_update(id).err().map(|e| format!("Delete failed: {e}")),
        WriteOp::Reply { update_id, body } => s.add_reply(update_id, "You", true, &body).err().map(|e| format!("Reply failed: {e}")),
        WriteOp::Workspace(WorkspaceOp::Task(id, status)) => {
            s.set_task_status(id, status).err().map(|e| format!("Couldn't update the task: {e}"))
        }
        WriteOp::Workspace(WorkspaceOp::AddTask(title, status)) => s
            .add_task(feeder_core::NewTask { title, status: Some(status), ..feeder_core::NewTask::default() })
            .err()
            .map(|e| format!("Couldn't add the task: {e}")),
        WriteOp::Workspace(WorkspaceOp::DeleteTask(id)) => s.delete_task(id).err().map(|e| format!("Couldn't delete the task: {e}")),
        WriteOp::Workspace(WorkspaceOp::RemoveEvent(id)) => {
            s.delete_calendar_event(id).err().map(|e| format!("Couldn't remove the event: {e}"))
        }
        WriteOp::Notebook(op) => {
            let result = match op {
                NotebookOp::Create(draft) => s.create_page(draft.clone(), "You", None, OnSimilar::Allow).map(|page| {
                    *created = Some(page.id);
                }),
                NotebookOp::Revise(id, draft) => s.revise_page(id, draft.clone(), "You").map(|_| ()),
                NotebookOp::ToggleTask(id, task_index, checked) => s.toggle_page_task(id, task_index, checked).map(|_| ()),
                NotebookOp::SetStanding(id, standing) => s.set_page_standing(id, standing),
                NotebookOp::Delete(id) => s.delete_page(id),
                NotebookOp::Revert(id) => s.revert_change(id, HUMAN_AUTHOR).map(|_| ()),
                NotebookOp::ApplyProposal(id) => s.apply_curator_proposal(id).map(|_| ()),
                NotebookOp::DismissProposal(id) => s.dismiss_curator_proposal(id).map(|_| ()),
                NotebookOp::FlagUpdate(update_id) => s.flag_update_for_notebook(update_id, HUMAN_AUTHOR).map(|_| ()),
                NotebookOp::DeleteChat(run_id) => s.delete_curator_chat(run_id),
            };
            result.err().map(|e| format!("Library change failed: {e}"))
        }
    }
}

fn snapshot_is_current(dirty: bool, pulse_expired: bool, mutation_pending: bool, version: Option<i64>, seen: Option<i64>) -> bool {
    !dirty && !pulse_expired && !mutation_pending && version.is_some() && version == seen
}

fn remember_load(loaded_ok: bool, version: Option<i64>, seen: &mut Option<i64>, dirty: &mut bool) {
    if loaded_ok {
        *seen = version;
        *dirty = false;
    } else {
        *dirty = true;
    }
}

fn pages_need_reload(stamp: Option<NotebookStamp>, last: Option<NotebookStamp>, notebook_write_failed: bool) -> bool {
    notebook_write_failed || stamp.is_none() || stamp != last
}

#[derive(Clone)]
pub struct Watcher {
    tx: Sender<Msg>,
    latest: Arc<Mutex<Option<Snapshot>>>,
}

impl Watcher {
    pub fn start(wake: rune::Waker) -> std::io::Result<Watcher> {
        let (tx, rx) = mpsc::channel::<Msg>();
        let latest = Arc::new(Mutex::new(None));
        let slot = latest.clone();
        std::thread::Builder::new().name("feeder-watch".into()).spawn(move || {
            let mut store = None;
            let mut want = Want::default();
            let mut search_query = String::new();
            let mut timeline_limit = TIMELINE_PAGE;
            let mut curator_chat: Option<i64> = None;
            let mut apps: HashMap<String, Option<PathBuf>> = Default::default();
            let mut seen: Option<i64> = None;
            let mut last_notebook_stamp: Option<NotebookStamp> = None;
            let mut next_pulse_expiry: Option<i64> = None;
            let mut dirty = true;
            let mut backends = Backend::installed();
            let mut installs_scanned_at: Option<Instant> = None;
            loop {
                let mut writes = Vec::new();
                let mut mutation_error: Option<String> = None;
                let mut created_page: Option<i64> = None;
                let mut skills_sync_message: Option<String> = None;
                let mut sync_skills_now = false;
                let mut preview_skill_sync = false;
                let mut skill_sync_preview = None;
                let mut clear_skill_activity = false;
                let mut skill_ops = Vec::new();
                let mut skills_notice: Option<SkillNotice> = None;
                let mut failed_writes = Vec::new();
                let poll_interval = if want.visible { Duration::from_millis(400) } else { Duration::from_secs(2) };
                match rx.recv_timeout(poll_interval) {
                    Ok(first) => {
                        for msg in std::iter::once(first).chain(rx.try_iter()) {
                            match msg {
                                Msg::Want(w) => want = w,
                                Msg::Search(q) => search_query = q,
                                Msg::Timeline(n) => timeline_limit = timeline_limit.max(n),
                                Msg::CuratorChat(run_id) => curator_chat = run_id,
                                Msg::SetBackends(next) => backends = next,
                                Msg::SyncSkills => sync_skills_now = true,
                                Msg::PreviewSkillSync => preview_skill_sync = true,
                                Msg::ClearSkillActivity => clear_skill_activity = true,
                                Msg::Skills(op) => skill_ops.push(op),
                                Msg::Rename(id, name) => writes.push(WriteOp::Rename { id, name }),
                                Msg::SetBrief(id, body) => writes.push(WriteOp::Brief { id, body }),
                                Msg::SetArchived(id, archived) => writes.push(WriteOp::Archived { id, archived }),
                                Msg::SetPinned(id, pinned) => writes.push(WriteOp::Pinned { id, pinned }),
                                Msg::MarkSeen(id) => writes.push(WriteOp::Seen(id)),
                                Msg::MarkAllSeen => writes.push(WriteOp::AllSeen),
                                Msg::SetAttentionDismissed(id, dismissed) => writes.push(WriteOp::Attention { id, dismissed }),
                                Msg::EditUpdate(id, body) => writes.push(WriteOp::Edit { id, body }),
                                Msg::DeleteUpdate(id) => writes.push(WriteOp::Delete(id)),
                                Msg::AddReply(update_id, body) => writes.push(WriteOp::Reply { update_id, body }),
                                Msg::Notebook(op) => writes.push(WriteOp::Notebook(op)),
                                Msg::Workspace(op) => writes.push(WriteOp::Workspace(op)),
                                Msg::SaveSettings(settings) => {
                                    if let Err(e) = settings.save(&feeder_core::data_dir()) {
                                        mutation_error = Some(format!("Couldn't save settings: {e}"));
                                    }
                                }
                            }
                        }
                        dirty = true;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                if store.is_none() {
                    match Store::open_default().and_then(|s| feeder_gardener::migrate(&s).map(|_| s)) {
                        Ok(s) => store = Some(s),
                        Err(e) => {
                            failed_writes.extend(writes.iter().filter_map(failed_write_of));
                            publish(
                                &slot,
                                &wake,
                                Snapshot {
                                    want,
                                    timeline_limit,
                                    search_query: search_query.clone(),
                                    error: Some(e.to_string()),
                                    mutation_error,
                                    created_page,
                                    failed_writes,
                                    ..Snapshot::default()
                                },
                            );
                            std::thread::sleep(Duration::from_secs(2));
                            continue;
                        }
                    }
                }
                let Some(s) = store.as_ref() else { continue };
                if sync_skills_now {
                    match run_skills_sync(s) {
                        Ok(summary) => skills_sync_message = Some(summary),
                        Err(e) => mutation_error = Some(format!("Skill sync failed: {e}")),
                    }
                    dirty = true;
                }
                if preview_skill_sync && !sync_skills_now {
                    skill_sync_preview = Some(s.preview_skill_sync().map_err(|e| e.to_string()));
                }
                if clear_skill_activity && let Err(e) = s.clear_skill_events() {
                    mutation_error = Some(format!("Couldn't clear the skill log: {e}"));
                }
                if sync_skills_now || !skill_ops.is_empty() {
                    installs_scanned_at = None;
                }
                for op in skill_ops {
                    match apply_skill_op(s, &op) {
                        Ok(notice) => skills_notice = Some(notice),
                        Err(e) => mutation_error = Some(e),
                    }
                }
                let mut notebook_write_failed = false;
                for op in writes {
                    let notebook = matches!(op, WriteOp::Notebook(_));
                    if let Some(error) = apply_write(s, op, &mut failed_writes, &mut created_page) {
                        mutation_error = Some(error);
                        notebook_write_failed |= notebook;
                    }
                }

                let version = s.data_version().ok();
                let pulse_expired = next_pulse_expiry.is_some_and(|exp| now_ms() >= exp);
                if snapshot_is_current(dirty, pulse_expired, mutation_error.is_some(), version, seen) {
                    continue;
                }
                let nb_stamp = s.notebook_stamp().ok();
                let need_pages = pages_need_reload(nb_stamp, last_notebook_stamp, notebook_write_failed);
                let loaded = s.projects().and_then(|projects| {
                    let feed = match (want.project, want.through_update) {
                        (Some(id), Some(target)) => s.feed_through_update(id, want.limit, target)?,
                        (Some(id), None) => s.feed(id, want.limit, None)?,
                        (None, _) => vec![],
                    };
                    let timeline = s.timeline(timeline_limit)?;
                    let search_hits =
                        if search_query.trim().is_empty() { vec![] } else { s.search_updates(&search_query, None, true, 50)? };
                    let mut ids: Vec<i64> = feed.iter().chain(&timeline).chain(&search_hits).map(|u| u.id).collect();
                    ids.sort_unstable();
                    ids.dedup();
                    let flat_replies = s.replies_for_updates(&ids)?;
                    let review_statuses = s.feed_review_statuses(&ids)?;
                    let mut replies: HashMap<i64, Vec<Reply>> = HashMap::new();
                    for r in flat_replies {
                        replies.entry(r.update_id).or_default().push(r);
                    }
                    let pages =
                        if need_pages { Some(s.pages(&PageFilter { include_archived: true, ..PageFilter::default() })?) } else { None };
                    let gardener = gardener_view(s, &backends, curator_chat)?;
                    let skills = s.skills()?;
                    let skill_activity = s.skill_events(SKILL_ACTIVITY_SHOWN)?;
                    let disabled_skills = s.disabled_skills()?;
                    let skill_suggestion = s.pending_skill_suggestion()?;
                    let skill_blocks = s.skill_blocks()?;
                    let workspace = workspace_data(s)?;
                    Ok(Loaded {
                        projects,
                        feed,
                        timeline,
                        replies,
                        review_statuses,
                        search_hits,
                        pages,
                        skills,
                        skill_activity,
                        disabled_skills,
                        skill_suggestion,
                        skill_blocks,
                        gardener,
                        workspace,
                    })
                });
                let skill_installs = if installs_scanned_at.is_none_or(|at| at.elapsed() >= INSTALL_RESCAN) {
                    installs_scanned_at = Some(Instant::now());
                    Some(feeder_core::skills::scan_skill_installs(&feeder_core::default_skill_roots()))
                } else {
                    None
                };
                remember_load(loaded.is_ok(), version, &mut seen, &mut dirty);
                let snapshot = match loaded {
                    Ok(loaded) => {
                        if loaded.pages.is_some() {
                            last_notebook_stamp = nb_stamp;
                        }
                        next_pulse_expiry = loaded.projects.iter().filter_map(|p| p.active_pulse.as_ref().map(|pu| pu.expires_at)).min();
                        let agents = loaded
                            .projects
                            .iter()
                            .filter_map(|p| p.last_agent.clone())
                            .chain(loaded.projects.iter().filter_map(|p| p.last_via.clone()))
                            .chain(loaded.feed.iter().chain(&loaded.timeline).chain(&loaded.search_hits).map(|u| u.agent.clone()))
                            .chain(loaded.feed.iter().chain(&loaded.timeline).chain(&loaded.search_hits).filter_map(|u| u.via.clone()))
                            .chain(loaded.pages.iter().flatten().map(|pg| pg.agent.clone()))
                            .chain(backends.iter().map(|b| b.label().to_string()));
                        for agent in agents {
                            apps.entry(agent.clone()).or_insert_with(|| {
                                if crate::agents::has_logo(&agent) {
                                    return None;
                                }
                                crate::agents::app_candidates(&agent).into_iter().find(|p| p.exists())
                            });
                        }
                        let agent_apps = apps.iter().filter_map(|(a, p)| Some((a.clone(), p.clone()?))).collect();
                        Snapshot {
                            projects: loaded.projects,
                            feed: loaded.feed,
                            timeline: loaded.timeline,
                            replies: loaded.replies,
                            review_statuses: loaded.review_statuses,
                            search_hits: loaded.search_hits,
                            pages: loaded.pages,
                            skills: Some(loaded.skills),
                            skill_activity: Some(loaded.skill_activity),
                            skill_installs,
                            disabled_skills: Some(loaded.disabled_skills),
                            skill_suggestion: Some(loaded.skill_suggestion),
                            skill_blocks: Some(loaded.skill_blocks),
                            skills_notice,
                            gardener: Some(loaded.gardener),
                            workspace: Some(loaded.workspace),
                            agent_apps,
                            want,
                            timeline_limit,
                            search_query: search_query.clone(),
                            mutation_error,
                            created_page,
                            skills_sync_message,
                            skill_sync_preview,
                            failed_writes,
                            ..Snapshot::default()
                        }
                    }
                    Err(e) => {
                        next_pulse_expiry = None;
                        Snapshot {
                            want,
                            timeline_limit,
                            search_query: search_query.clone(),
                            error: Some(e.to_string()),
                            mutation_error,
                            created_page,
                            skills_sync_message,
                            skill_sync_preview,
                            skills_notice,
                            failed_writes,
                            ..Snapshot::default()
                        }
                    }
                };
                publish(&slot, &wake, snapshot);
            }
        })?;
        Ok(Watcher { tx, latest })
    }

    pub fn want(&self, want: Want) {
        self.tx.send(Msg::Want(want)).ok();
    }

    pub fn search(&self, query: String) {
        self.tx.send(Msg::Search(query)).ok();
    }

    pub fn rename(&self, id: i64, name: String) {
        self.tx.send(Msg::Rename(id, name)).ok();
    }

    pub fn set_brief(&self, id: i64, brief: Option<String>) {
        self.tx.send(Msg::SetBrief(id, brief)).ok();
    }

    pub fn set_archived(&self, id: i64, archived: bool) {
        self.tx.send(Msg::SetArchived(id, archived)).ok();
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) {
        self.tx.send(Msg::SetPinned(id, pinned)).ok();
    }

    pub fn mark_seen(&self, id: i64) {
        self.tx.send(Msg::MarkSeen(id)).ok();
    }

    pub fn mark_all_seen(&self) {
        self.tx.send(Msg::MarkAllSeen).ok();
    }

    pub fn dismiss_attention(&self, update_id: i64) {
        self.tx.send(Msg::SetAttentionDismissed(update_id, true)).ok();
    }

    pub fn undismiss_attention(&self, update_id: i64) {
        self.tx.send(Msg::SetAttentionDismissed(update_id, false)).ok();
    }

    pub fn edit_update(&self, id: i64, body: String) {
        self.tx.send(Msg::EditUpdate(id, body)).ok();
    }

    pub fn delete_update(&self, id: i64) {
        self.tx.send(Msg::DeleteUpdate(id)).ok();
    }

    pub fn add_reply(&self, update_id: i64, body: String) {
        self.tx.send(Msg::AddReply(update_id, body)).ok();
    }

    pub fn timeline(&self, n: usize) {
        self.tx.send(Msg::Timeline(n)).ok();
    }

    pub fn curator_chat(&self, run_id: Option<i64>) {
        self.tx.send(Msg::CuratorChat(run_id)).ok();
    }

    pub fn set_backends(&self, backends: Vec<Backend>) {
        self.tx.send(Msg::SetBackends(backends)).ok();
    }

    pub fn sync_skills(&self) {
        self.tx.send(Msg::SyncSkills).ok();
    }

    pub fn preview_skill_sync(&self) {
        self.tx.send(Msg::PreviewSkillSync).ok();
    }

    pub fn clear_skill_activity(&self) {
        self.tx.send(Msg::ClearSkillActivity).ok();
    }

    pub fn skills(&self, op: SkillOp) {
        self.tx.send(Msg::Skills(op)).ok();
    }

    pub fn workspace(&self, op: WorkspaceOp) {
        self.tx.send(Msg::Workspace(op)).ok();
    }

    pub fn notebook(&self, op: NotebookOp) {
        self.tx.send(Msg::Notebook(op)).ok();
    }

    pub fn save_settings(&self, settings: Settings) {
        self.tx.send(Msg::SaveSettings(settings)).ok();
    }

    pub fn take(&self) -> Option<Snapshot> {
        self.latest.lock().ok()?.take()
    }
}

fn publish(slot: &Mutex<Option<Snapshot>>, wake: &rune::Waker, mut snapshot: Snapshot) {
    if let Ok(mut s) = slot.lock() {
        if let Some(prev) = s.take() {
            if snapshot.pages.is_none() {
                snapshot.pages = prev.pages;
            }
            if snapshot.skills.is_none() {
                snapshot.skills = prev.skills;
            }
            if snapshot.skill_activity.is_none() {
                snapshot.skill_activity = prev.skill_activity;
            }
            if snapshot.skill_installs.is_none() {
                snapshot.skill_installs = prev.skill_installs;
            }
            if snapshot.disabled_skills.is_none() {
                snapshot.disabled_skills = prev.disabled_skills;
            }
            if snapshot.skill_suggestion.is_none() {
                snapshot.skill_suggestion = prev.skill_suggestion;
            }
            if snapshot.skill_blocks.is_none() {
                snapshot.skill_blocks = prev.skill_blocks;
            }
            if snapshot.workspace.is_none() {
                snapshot.workspace = prev.workspace;
            }
            if snapshot.skills_notice.is_none() {
                snapshot.skills_notice = prev.skills_notice;
            }
            if snapshot.mutation_error.is_none() {
                snapshot.mutation_error = prev.mutation_error;
            }
            if snapshot.created_page.is_none() {
                snapshot.created_page = prev.created_page;
            }
            if snapshot.skills_sync_message.is_none() {
                snapshot.skills_sync_message = prev.skills_sync_message;
            }
            if snapshot.skill_sync_preview.is_none() {
                snapshot.skill_sync_preview = prev.skill_sync_preview;
            }
            if !prev.failed_writes.is_empty() {
                let mut merged = prev.failed_writes;
                merged.extend(snapshot.failed_writes);
                snapshot.failed_writes = merged;
            }
        }
        *s = Some(snapshot);
    }
    wake();
}

fn apply_skill_op(s: &Store, op: &SkillOp) -> Result<SkillNotice, String> {
    match op {
        SkillOp::SetShared { name, shared } => {
            s.set_skill_shared(name, *shared).map_err(|e| format!("Couldn't change skill sharing: {e}"))?;
            let title = if *shared { "Skill shared" } else { "Skill unshared" };
            let description = if *shared {
                format!("Feeder can now serve {name} over MCP.")
            } else {
                format!("{name} is now available under Installed on This Mac.")
            };
            Ok(SkillNotice { title: title.into(), description })
        }

        SkillOp::Disable(names) => {
            let disabled = s.disable_skills(names).map_err(|e| format!("Couldn't disable: {e}"))?;
            let title = match disabled.as_slice() {
                [one] => format!("Disabled {}", one.name),
                many => format!("Disabled {} skills", many.len()),
            };
            Ok(SkillNotice { title, description: "New agent sessions won't get it. Restore it from Removed.".into() })
        }
        SkillOp::ApplySuggestion { id, names } => {
            let disabled =
                if names.is_empty() { Vec::new() } else { s.disable_skills(names).map_err(|e| format!("Couldn't disable: {e}"))? };
            s.resolve_skill_suggestion(*id, true).map_err(|e| e.to_string())?;
            let title = match disabled.as_slice() {
                [] => "Suggestion closed".to_string(),
                [one] => format!("Disabled {}", one.name),
                many => format!("Disabled {} skills", many.len()),
            };
            Ok(SkillNotice { title, description: "Restore any of them from Removed.".into() })
        }
        SkillOp::DismissSuggestion(id) => {
            s.resolve_skill_suggestion(*id, false).map_err(|e| e.to_string())?;
            Ok(SkillNotice { title: "Suggestion dismissed".into(), description: "Nothing changed.".into() })
        }
        SkillOp::Restore(name) => {
            s.restore_skill(name).map_err(|e| format!("Couldn't restore: {e}"))?;
            Ok(SkillNotice { title: format!("Restored {name}"), description: "It's back where it was for every tool.".into() })
        }
        SkillOp::Delete(names) => {
            let deleted = s.delete_skills(names).map_err(|e| format!("Couldn't delete: {e}"))?;
            Ok(deleted_notice(&deleted))
        }
        SkillOp::DeletePackage { repo, names } => {
            let deleted = s.delete_package(repo, names).map_err(|e| format!("Couldn't delete: {e}"))?;
            let mut notice = deleted_notice(&deleted);
            notice.description = format!("Feeder won't import anything from {repo} again unless you allow it under Removed.");
            Ok(notice)
        }
        SkillOp::Allow(kind, value) => {
            s.allow_skill_again(*kind, value).map_err(|e| format!("Couldn't allow it: {e}"))?;
            Ok(SkillNotice { title: format!("{value} allowed"), description: "Sync Skills to bring it in again.".into() })
        }
    }
}

fn deleted_notice(deleted: &[String]) -> SkillNotice {
    let title = match deleted {
        [one] => format!("Deleted {one}"),
        many => format!("Deleted {} skills", many.len()),
    };
    SkillNotice { title, description: "Removed from Feeder and every tool. Feeder won't import it again.".into() }
}

fn run_skills_sync(s: &Store) -> feeder_core::Result<String> {
    let imported = s.import_default_skills(false)?;
    let synced = s.sync_skills(None, false)?;
    Ok(format_skills_sync(&imported, &synced))
}

fn format_skills_sync(imported: &feeder_core::skills::ImportReport, synced: &[feeder_core::skills::SyncReport]) -> String {
    let added = imported.imported.len();
    let updated = imported.updated.len() + synced.iter().filter(|r| matches!(r.outcome, feeder_core::skills::SyncOutcome::Updated)).count();
    let edited =
        imported.conflicts.len() + synced.iter().filter(|r| matches!(r.outcome, feeder_core::skills::SyncOutcome::Diverged)).count();
    if added == 0 && updated == 0 {
        return if edited > 0 { format!("Up to date · {edited} edited locally") } else { "All skills up to date".to_string() };
    }
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(format!("{added} added"));
    }
    if updated > 0 {
        parts.push(format!("{updated} updated"));
    }
    if edited > 0 {
        parts.push(format!("{edited} edited locally"));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_writes_keep_the_draft_that_could_not_be_saved() {
        let brief = failed_write_of(&WriteOp::Brief { id: 3, body: Some("keep me".into()) });
        assert!(matches!(brief, Some(FailedWrite::Brief { project_id: 3, body: Some(body) }) if body == "keep me"));
        let reply = failed_write_of(&WriteOp::Reply { update_id: 4, body: "keep this too".into() });
        assert!(matches!(reply, Some(FailedWrite::Reply { update_id: 4, body }) if body == "keep this too"));
        assert!(failed_write_of(&WriteOp::Seen(9)).is_none());
    }

    #[test]
    fn apply_write_reports_failures_and_queues_only_writes_with_drafts() {
        let dir = std::env::temp_dir().join(format!("feeder-watch-writes-{}-{}", std::process::id(), now_ms()));
        let store = Store::open(&dir).expect("store opens");
        let mut failed = Vec::new();
        let mut created = None;
        assert_eq!(apply_write(&store, WriteOp::AllSeen, &mut failed, &mut created), None);
        let edit = apply_write(&store, WriteOp::Edit { id: 999, body: "Done: missing".into() }, &mut failed, &mut created);
        assert!(edit.is_some_and(|e| e.starts_with("Edit failed:")));
        assert!(matches!(failed.as_slice(), [FailedWrite::EditUpdate { update_id: 999, .. }]));
        let rename = apply_write(&store, WriteOp::Rename { id: 999, name: "Nope".into() }, &mut failed, &mut created);
        assert!(rename.is_some_and(|e| e.starts_with("Rename failed:")));
        assert!(created.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn publish_merges_unconsumed_pages_errors_created_page_and_failed_writes() {
        let slot = Mutex::new(None);
        let wake: rune::Waker = Arc::new(|| {});
        let make = || Snapshot { timeline_limit: TIMELINE_PAGE, ..Snapshot::default() };
        let mut first = make();
        first.pages = Some(vec![]);
        first.mutation_error = Some("oops".into());
        first.created_page = Some(42);
        first.skills_sync_message = Some("2 added".into());
        first.failed_writes.push(FailedWrite::CreatePage(PageDraft::new("T", "B")));
        publish(&slot, &wake, first);

        let mut second = make();
        second.failed_writes.push(FailedWrite::Brief { project_id: 1, body: None });
        publish(&slot, &wake, second);

        let merged = slot.lock().unwrap().take().unwrap();
        assert!(merged.pages.is_some());
        assert_eq!(merged.mutation_error.as_deref(), Some("oops"));
        assert_eq!(merged.created_page, Some(42));
        assert_eq!(merged.skills_sync_message.as_deref(), Some("2 added"));
        assert_eq!(merged.failed_writes.len(), 2);
    }

    #[test]
    fn task_and_rename_writes_keep_their_text_when_they_fail() {
        let task = failed_write_of(&WriteOp::Workspace(WorkspaceOp::AddTask("Write the tests".into(), TaskStatus::Todo)));
        assert!(
            matches!(task, Some(FailedWrite::Task { ref title, status }) if title == "Write the tests" && status == TaskStatus::Todo),
            "{task:?}"
        );
        let rename = failed_write_of(&WriteOp::Rename { id: 3, name: "New Name".into() });
        assert!(matches!(rename, Some(FailedWrite::Rename { project_id: 3, ref name }) if name == "New Name"), "{rename:?}");
        assert!(failed_write_of(&WriteOp::AllSeen).is_none());
    }

    #[test]
    fn a_failed_load_is_retried_and_leaves_the_remembered_version_alone() {
        let mut seen = Some(4);
        let mut dirty = false;
        remember_load(false, Some(4), &mut seen, &mut dirty);
        assert_eq!(seen, Some(4));
        assert!(dirty);
        assert!(!snapshot_is_current(dirty, false, false, Some(4), seen));

        remember_load(true, Some(5), &mut seen, &mut dirty);
        assert_eq!(seen, Some(5));
        assert!(!dirty);
        assert!(snapshot_is_current(dirty, false, false, Some(5), seen));
        assert!(!snapshot_is_current(dirty, false, true, Some(5), seen));
        assert!(!snapshot_is_current(dirty, true, false, Some(5), seen));
        assert!(!snapshot_is_current(dirty, false, false, Some(6), seen));
    }

    #[test]
    fn a_failed_notebook_write_forces_the_pages_to_reload() {
        let stamp = NotebookStamp { pages: 2, updated_at: 10, helped: 0, archived: 0 };
        assert!(pages_need_reload(Some(stamp), Some(stamp), true));
        assert!(!pages_need_reload(Some(stamp), Some(stamp), false));
        assert!(pages_need_reload(None, Some(stamp), false));
        assert!(pages_need_reload(Some(NotebookStamp { updated_at: 11, ..stamp }), Some(stamp), false));
    }

    #[test]
    fn format_skills_sync_summarizes_counts() {
        use feeder_core::skills::{ImportReport, SkillConflict, SyncOutcome, SyncReport};
        assert_eq!(format_skills_sync(&ImportReport::default(), &[]), "All skills up to date");
        let imported = ImportReport {
            imported: vec!["a".into(), "b".into()],
            updated: vec!["c".into()],
            conflicts: vec![SkillConflict { name: "d".into(), existing: PathBuf::from("/tmp/a"), incoming: PathBuf::from("/tmp/b") }],
            ..ImportReport::default()
        };
        let synced = vec![SyncReport { name: "e".into(), outcome: SyncOutcome::Updated }];
        assert_eq!(format_skills_sync(&imported, &synced), "2 added · 2 updated · 1 edited locally");
    }
}
