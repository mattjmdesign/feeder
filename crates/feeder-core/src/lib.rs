mod agent;
pub mod atomic;
pub mod backup;
mod detect;
pub mod gardener;
mod guide;
pub mod jsonc;
mod knowledge;
mod notebook;
mod orb;
pub mod path;
pub mod process;
mod settings;
pub mod setup;
pub mod skills;
pub mod standup;
mod store;
#[cfg(test)]
mod test_support;
mod time;
mod update;
mod workspace;

pub use agent::{agent_display_name, agent_from_env};
pub use detect::{
    DetectedProject, GitMeta, detect_branch, detect_git_meta, detect_project, format_shortstat, install_post_commit_hook,
    latest_commit_summary, remove_post_commit_hook, slugify,
};
pub use guide::{GUIDE, NOTEBOOK_GUIDE, notebook_skill_markdown, skill_markdown};
pub use knowledge::FeedReviewStatus;
pub use knowledge::{
    Change, ChangeAction, Curated, Curation, FLAG_NOTE_CHARS, FLAG_SUGGESTION_MAX_CHARS, Flag, FlagKind, FlagOutcome, FlagStatus, GARDENER,
    NewFlag, PageSnapshot, Proposal, ProposalStatus, Provenance, REASON_MAX_CHARS, normalize_flag_text,
};
pub use notebook::{
    BODY_CHARS, CANONICAL_TOPICS, HUMAN_AUTHOR, Kind, OnSimilar, Page, PageDraft, PageFilter, Standing, TAG_COUNT, TITLE_CHARS,
    TOPIC_MAX_CHARS, TagCount, TopicSpec, TopicSummary, compose_legacy_body, count_markdown_tasks, infer_topic, markdown_excerpt,
    normalize_tags, normalize_topic, secret_in, tag_counts, toggle_markdown_task, topic_counts, topic_label,
};
pub use orb::{Orb, Pattern};
pub use settings::{OrbSize, Order, Settings, Theme};
pub use skills::{
    DisablePlan, DisabledSkill, ImportReport, InstallKind, Moved, Skill, SkillAttachment, SkillCheck, SkillContent, SkillDirEntry,
    SkillDraft, SkillFile, SkillInstall, SkillManifest, SkillRoot, SkillState, SyncOutcome, SyncReport, UpdateState, default_skill_roots,
};
pub use store::{
    FeedUpdate, MAX_MEDIA_PER_UPDATE, MAX_PULSE_CHARS, MAX_TODO_CHARS, MediaAttachment, MediaKind, NewUpdate, NotebookStamp,
    PendingAttention, Project, ProjectSummary, Pulse, Reply, Store, TodoItem, data_dir, ensure_column, image_dimensions,
    media_kind_for_path, normalize_todo_title,
};
pub use time::{LocalTime, ago, day_key, day_label, local_day_start, local_time, now_ms, parse_timestamp, relative_time};
pub use update::{
    AttentionKind, MAX_CHARS, MAX_PARAGRAPHS, UpdateError, extract_block, parse_attention, reject_control_chars, terminal_text,
    update_blocks, validate_body,
};
pub use workspace::{
    CalendarEvent, EventOutcome, MAX_RELAY_SOURCE_CHARS, MAX_RELAY_TEXT_CHARS, MAX_RELAY_TITLE_CHARS, NewCalendarEvent, NewTask,
    ReplaceWindow, Task, TaskStatus, WindowReplaced,
};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Db(rusqlite::Error),
    Io(std::io::Error),
    Invalid(String),
    NotFound(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Db(e) => write!(f, "database error: {e}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Invalid(m) | Error::NotFound(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Db(e) => Some(e),
            Error::Io(e) => Some(e),
            Error::Invalid(_) | Error::NotFound(_) => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<UpdateError> for Error {
    fn from(e: UpdateError) -> Self {
        Error::Invalid(e.to_string())
    }
}
