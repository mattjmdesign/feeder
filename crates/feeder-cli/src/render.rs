use feeder_core::{FeedUpdate, PendingAttention, Reply, ago};
use serde_json::{Value, json};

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
