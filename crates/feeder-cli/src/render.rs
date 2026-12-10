use std::collections::HashMap;

use feeder_core::{Error, FeedUpdate, Flag, PendingAttention, ProjectSummary, Reply, Store, ago};
use serde_json::{Value, json};
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyShape {
    Record,
    Web { now: i64 },
}

pub fn reply_json(reply: &Reply, shape: ReplyShape) -> Value {
    match shape {
        ReplyShape::Record => json!({
            "id": reply.id,
            "update_id": reply.update_id,
            "project_id": reply.project_id,
            "author": reply.author,
            "from_human": reply.from_human,
            "body": reply.body,
            "created_at": reply.created_at,
            "read_at": reply.read_at,
        }),
        ReplyShape::Web { now } => json!({
            "id": reply.id,
            "update_id": reply.update_id,
            "author": reply.author,
            "from_human": reply.from_human,
            "body": reply.body,
            "ago": ago(reply.created_at, now),
            "read": reply.read_at.is_some(),
        }),
    }
}

pub fn unread_reply_line(project: &str, reply: &Reply, now: i64) -> String {
    format!("- reply #{} ({project}, update #{}, {}): {}", reply.id, reply.update_id, ago(reply.created_at, now), reply.body)
}

pub fn pending_decision_line(project: &str, pending: &PendingAttention, last_at: Option<i64>, now: i64) -> String {
    let when = last_at.map_or_else(|| "recently".to_string(), |at| ago(at, now));
    format!("- {project} #{} ({when}): {}", pending.update_id, pending.body)
}

pub fn media_lines(update: &FeedUpdate) -> Vec<String> {
    if update.media.is_empty() {
        update.screenshot.iter().map(|shot| format!("[media: {}]", shot.display())).collect()
    } else {
        update.media.iter().map(|media| format!("[media: {}]", media.path.display())).collect()
    }
}

pub struct PendingSnapshot {
    pub unread: Vec<Reply>,
    pub needs_you: Vec<ProjectSummary>,
    pub names: HashMap<i64, String>,
}

impl PendingSnapshot {
    pub fn load(store: &Store, project_id: Option<i64>) -> Result<Self, Error> {
        let unread = store.unread_human_replies(project_id)?;
        let summaries = store.projects()?;
        let names = summaries.iter().map(|s| (s.project.id, s.project.name.clone())).collect();
        let needs_you = summaries.into_iter().filter(|s| s.needs_you && project_id.is_none_or(|id| s.project.id == id)).collect();
        Ok(Self { unread, needs_you, names })
    }

    pub fn is_empty(&self) -> bool {
        self.unread.is_empty() && self.needs_you.is_empty()
    }

    fn project_name(&self, project_id: i64) -> &str {
        self.names.get(&project_id).map_or("Unknown", String::as_str)
    }

    pub fn unread_block(&self, now: i64) -> Option<String> {
        if self.unread.is_empty() {
            return None;
        }
        let mut out = format!("Unread human replies ({}):", self.unread.len());
        for reply in &self.unread {
            let _ = write!(out, "\n{}", unread_reply_line(self.project_name(reply.project_id), reply, now));
        }
        Some(out)
    }

    pub fn needs_you_block(&self, now: i64) -> Option<String> {
        if self.needs_you.is_empty() {
            return None;
        }
        let mut out = format!("Open Decision/Blocked cards ({}):", self.needs_you.len());
        for summary in &self.needs_you {
            let Some(pending) = summary.pending.as_ref() else { continue };
            let _ = write!(out, "\n{}", pending_decision_line(&summary.project.name, pending, summary.last_at, now));
        }
        Some(out)
    }

    pub fn text(&self, now: i64) -> String {
        if self.is_empty() {
            return "No pending decisions or unread replies.".to_string();
        }
        [self.unread_block(now), self.needs_you_block(now)].into_iter().flatten().collect::<Vec<_>>().join("\n\n")
    }

    pub fn markdown(&self, now: i64) -> String {
        let mut md = String::from("# Pending decisions and unread replies\n");
        if self.is_empty() {
            md.push_str("\nNo pending decisions or unread human replies.\n");
        }
        if !self.unread.is_empty() {
            let _ = write!(md, "\n## Unread human replies ({})\n", self.unread.len());
            for reply in &self.unread {
                let _ = write!(md, "\n{}\n", unread_reply_line(self.project_name(reply.project_id), reply, now));
            }
        }
        if !self.needs_you.is_empty() {
            let _ = write!(md, "\n## Open Decision / Blocked cards ({})\n", self.needs_you.len());
            for summary in &self.needs_you {
                let Some(pending) = summary.pending.as_ref() else { continue };
                let _ = write!(md, "\n{}\n", pending_decision_line(&summary.project.name, pending, summary.last_at, now));
            }
        }
        md
    }

    pub fn unread_json(&self) -> Vec<Value> {
        self.unread
            .iter()
            .map(|reply| {
                let mut value = reply_json(reply, ReplyShape::Record);
                value["project"] = json!(self.names.get(&reply.project_id).cloned().unwrap_or_default());
                value
            })
            .collect()
    }

    pub fn needs_you_json(&self) -> Vec<Value> {
        self.needs_you
            .iter()
            .filter_map(|summary| {
                let pending = summary.pending.as_ref()?;
                Some(json!({
                    "id": pending.update_id,
                    "project_id": summary.project.id,
                    "project": summary.project.name,
                    "agent": summary.last_agent,
                    "body": pending.body,
                    "created_at": summary.last_at,
                }))
            })
            .collect()
    }
}

pub(crate) fn flag_json(flag: &Flag) -> Value {
    json!({
        "id": flag.id,
        "kind": flag.kind.as_str(),
        "page_id": flag.page_id,
        "project_id": flag.project_id,
        "agent": flag.agent,
        "note": flag.note,
        "suggestion": flag.suggestion,
        "status": flag.status.as_str(),
        "resolution": flag.resolution,
        "change_id": flag.change_id,
        "source_update_id": flag.source_update_id,
        "created_at": flag.created_at,
        "resolved_at": flag.resolved_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply() -> Reply {
        Reply {
            id: 3,
            update_id: 7,
            project_id: 1,
            author: "You".into(),
            from_human: true,
            body: "Ship it".into(),
            created_at: 1_000,
            read_at: None,
        }
    }

    #[test]
    fn reply_shapes_differ_only_in_the_web_fields() {
        let record = reply_json(&reply(), ReplyShape::Record);
        assert_eq!(record["project_id"], 1);
        assert_eq!(record["created_at"], 1_000);
        assert_eq!(record["read_at"], Value::Null);
        assert!(record.get("ago").is_none());

        let web = reply_json(&reply(), ReplyShape::Web { now: 61_000 });
        assert!(web.get("project_id").is_none());
        assert!(web.get("created_at").is_none());
        assert_eq!(web["read"], false);
        assert_eq!(web["ago"], "1m ago");
        assert_eq!(web["body"], record["body"]);
    }

    #[test]
    fn pending_lines_read_the_same_for_tools_and_resources() {
        let pending = PendingAttention { update_id: 12, body: "Decision needed: ship?".into() };
        assert_eq!(pending_decision_line("Orbit", &pending, Some(1_000), 1_000), "- Orbit #12 (just now): Decision needed: ship?");
        assert_eq!(pending_decision_line("Orbit", &pending, None, 1_000), "- Orbit #12 (recently): Decision needed: ship?");
        assert_eq!(unread_reply_line("Orbit", &reply(), 1_000), "- reply #3 (Orbit, update #7, just now): Ship it");
    }
}
