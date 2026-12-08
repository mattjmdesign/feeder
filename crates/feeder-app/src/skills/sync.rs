use feeder_core::skills::{SyncPreview, and_list};
use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

use super::model::{Skills, SyncCheck};
use crate::State;
use crate::style::{self, Palette};

const LISTED_NAMES: usize = 6;

impl State {
    pub fn skills_check_sync(&mut self) {
        if self.skills.syncing || self.skills.sync_check == Some(SyncCheck::Checking) {
            return;
        }
        self.skills.sync_check = Some(SyncCheck::Checking);
        if let Some(watcher) = &self.watcher {
            watcher.preview_skill_sync();
        }
    }

    pub fn skills_cancel_sync(&mut self) {
        self.skills.sync_check = None;
    }
}

pub(super) fn check_button(sk: &Skills, k: &Kit) -> El {
    let busy = sk.syncing || sk.sync_check == Some(SyncCheck::Checking);
    let label = if sk.syncing {
        "Syncing..."
    } else if sk.sync_check == Some(SyncCheck::Checking) {
        "Checking..."
    } else {
        "Check for Changes"
    };
    Button::new(label)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .disabled(busy || sk.sync_check.is_some())
        .on_press(|s: &mut State| s.skills_check_sync())
        .build(k)
        .key("skills-check-sync")
}

pub(super) fn check_card(sk: &Skills, p: &Palette, k: &Kit) -> Option<El> {
    let body = match sk.sync_check.as_ref()? {
        SyncCheck::Checking => return None,
        SyncCheck::Failed(error) => col()
            .gap(4.0)
            .child(text("Couldn't check your tools.").font(style::NAME).color(p.text))
            .child(text(error.clone()).font(style::META).color(p.text_2).wrap())
            .child(row().pt(8.0).child(dismiss_button("Close", k))),
        SyncCheck::Ready(preview) if !preview.has_changes() => col()
            .gap(4.0)
            .child(text("Everything is up to date.").font(style::NAME).color(p.text))
            .child(
                text(kept_line(preview).unwrap_or_else(|| "No new or changed skills in your tools.".to_string()))
                    .font(style::META)
                    .color(p.text_2)
                    .wrap(),
            )
            .child(row().pt(8.0).child(dismiss_button("Done", k))),
        SyncCheck::Ready(preview) => ready_body(preview, p, k),
    };
    Some(col().key("skills-sync-check").w_full().radius(12.0).fill(p.card).border(1.0, p.hairline).px(16.0).py(14.0).child(body))
}

fn ready_body(preview: &SyncPreview, p: &Palette, k: &Kit) -> El {
    let mut body = col().gap(4.0).child(text(headline(preview)).font(style::NAME).color(p.text));
    if !preview.new.is_empty() {
        body = body.child(text(format!("New: {}", names(&preview.new))).font(style::META).color(p.text_2).wrap());
    }
    if !preview.updates.is_empty() {
        body = body.child(text(format!("Updated: {}", names(&preview.updates))).font(style::META).color(p.text_2).wrap());
    }
    let mut promise = "Syncing copies these into Feeder. Nothing in your tool folders is changed or removed.".to_string();
    if let Some(kept) = kept_line(preview) {
        promise.push(' ');
        promise.push_str(&kept);
    }
    body.child(text(promise).font(style::META).color(p.text_3).wrap().pt(4.0)).child(
        row()
            .pt(8.0)
            .gap(8.0)
            .child(
                Button::new("Sync Skills")
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut State| s.sync_skills())
                    .build(k)
                    .key("skills-sync-confirm"),
            )
            .child(dismiss_button("Cancel", k)),
    )
}

fn dismiss_button(label: &str, k: &Kit) -> El {
    Button::new(label)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut State| s.skills_cancel_sync())
        .build(k)
        .key("skills-sync-dismiss")
}

fn headline(preview: &SyncPreview) -> String {
    let mut parts = Vec::new();
    if !preview.new.is_empty() {
        parts.push(count(preview.new.len(), "new skill", "new skills"));
    }
    if !preview.updates.is_empty() {
        parts.push(count(preview.updates.len(), "update", "updates"));
    }
    format!("Found {} in your tools.", parts.join(" and "))
}

fn kept_line(preview: &SyncPreview) -> Option<String> {
    let edited = preview.edited.len();
    match edited {
        0 => None,
        1 => Some("1 skill you edited in Feeder stays as you left it.".to_string()),
        _ => Some(format!("{edited} skills you edited in Feeder stay as you left them.")),
    }
}

fn names(list: &[String]) -> String {
    let more = list.len().saturating_sub(LISTED_NAMES);
    let more_label = format!("{more} more");
    let mut shown: Vec<&str> = list.iter().take(LISTED_NAMES).map(String::as_str).collect();
    if more > 0 {
        shown.push(&more_label);
    }
    and_list(&shown)
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(new: &[&str], updates: &[&str], edited: &[&str]) -> SyncPreview {
        let own = |list: &[&str]| list.iter().map(ToString::to_string).collect();
        SyncPreview { new: own(new), updates: own(updates), edited: own(edited) }
    }

    #[test]
    fn headline_counts_new_skills_and_updates() {
        assert_eq!(headline(&preview(&["a", "b"], &["c"], &[])), "Found 2 new skills and 1 update in your tools.");
        assert_eq!(headline(&preview(&["a"], &[], &[])), "Found 1 new skill in your tools.");
    }

    #[test]
    fn long_name_lists_are_shortened() {
        let list: Vec<String> = (0..9).map(|i| format!("s{i}")).collect();
        assert!(names(&list).ends_with("3 more"));
    }

    #[test]
    fn edited_skills_are_called_out_as_kept() {
        assert_eq!(kept_line(&preview(&[], &[], &["x"])).as_deref(), Some("1 skill you edited in Feeder stays as you left it."));
        assert_eq!(kept_line(&preview(&[], &[], &[])), None);
    }
}
