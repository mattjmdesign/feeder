use rusqlite::{Connection, params};

use crate::{Error, Result, Store, day_key, local_day_start, local_time};

pub const MAX_STANDUP_CHARS: usize = 4000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandupNote {
    pub id: i64,
    pub captured_at: i64,
    pub transcript: String,
}

fn clean_transcript(transcript: &str) -> Result<String> {
    let transcript = transcript.trim();
    if transcript.is_empty() {
        return Err(Error::Invalid("Enter a transcript before saving.".into()));
    }
    let chars = transcript.chars().count();
    if chars > MAX_STANDUP_CHARS {
        return Err(Error::Invalid(format!("This note is {chars} characters; keep it to {MAX_STANDUP_CHARS} or fewer.")));
    }
    crate::reject_control_chars("This note", transcript)?;
    if let Some(what) = crate::secret_in(transcript) {
        return Err(Error::Invalid(format!("This note looks like {what} — remove the secret before saving.")));
    }
    Ok(transcript.to_owned())
}

pub(crate) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS standup_notes (
            id INTEGER PRIMARY KEY,
            captured_at INTEGER NOT NULL,
            transcript TEXT NOT NULL
        );",
    )?;
    Ok(())
}

impl Store {
    pub fn save_standup_note(&self, captured_at: i64, transcript: &str) -> Result<()> {
        let transcript = clean_transcript(transcript)?;
        self.connection()
            .execute("INSERT INTO standup_notes (captured_at, transcript) VALUES (?1, ?2)", params![captured_at, transcript])?;
        Ok(())
    }

    pub fn update_standup_note(&self, id: i64, transcript: &str) -> Result<()> {
        let transcript = clean_transcript(transcript)?;
        let changed = self.connection().execute("UPDATE standup_notes SET transcript = ?2 WHERE id = ?1", params![id, transcript])?;
        if changed == 0 {
            return Err(Error::NotFound("That update is no longer here.".into()));
        }
        Ok(())
    }

    pub fn delete_standup_note(&self, id: i64) -> Result<()> {
        self.connection().execute("DELETE FROM standup_notes WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn standup_notes_for_week(&self, now: i64, week: StandupWeek) -> Result<Vec<StandupNote>> {
        let this_monday = day_key(now) - (i64::from(local_time(now).weekday) + 6) % 7;
        let monday = match week {
            StandupWeek::Current => this_monday,
            StandupWeek::Previous => this_monday - 7,
        };
        let mut query = self.connection().prepare(
            "SELECT id, captured_at, transcript FROM standup_notes
             WHERE captured_at >= ?1 AND captured_at < ?2 ORDER BY captured_at, id",
        )?;
        let notes = query.query_map(params![local_day_start(monday), local_day_start(monday + 7)], |row| {
            Ok(StandupNote { id: row.get(0)?, captured_at: row.get(1)?, transcript: row.get(2)? })
        })?;
        Ok(notes.collect::<rusqlite::Result<_>>()?)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StandupWeek {
    #[default]
    Current,
    Previous,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::SetupScratch;

    fn scratch_store() -> (SetupScratch, Store) {
        let scratch = SetupScratch::new();
        let store = Store::open(scratch.path()).unwrap();
        (scratch, store)
    }

    fn note_texts(store: &Store, now: i64) -> Vec<String> {
        store.standup_notes_for_week(now, StandupWeek::Current).unwrap().into_iter().map(|note| note.transcript).collect()
    }

    #[test]
    fn monday_drafts_exclude_notes_from_the_new_week() {
        let scratch = SetupScratch::new();
        let store = Store::open(scratch.path()).unwrap();
        let today = crate::now_ms();
        let monday = day_key(today) - (i64::from(local_time(today).weekday) + 6) % 7;
        let boundary = local_day_start(monday);
        let sunday = boundary - 1;
        store.save_standup_note(sunday, "Finished the rollout").unwrap();
        store.save_standup_note(boundary, "Started the follow-up").unwrap();

        let previous = store.standup_notes_for_week(boundary, StandupWeek::Previous).unwrap();
        assert_eq!(
            previous.iter().map(|note| (note.captured_at, note.transcript.as_str())).collect::<Vec<_>>(),
            [(sunday, "Finished the rollout")]
        );
        let current = store.standup_notes_for_week(boundary, StandupWeek::Current).unwrap();
        assert_eq!(
            current.iter().map(|note| (note.captured_at, note.transcript.as_str())).collect::<Vec<_>>(),
            [(boundary, "Started the follow-up")]
        );
    }

    #[test]
    fn notes_start_at_their_captured_time_and_keep_their_ids() {
        let (_scratch, store) = scratch_store();
        let now = crate::now_ms();
        store.save_standup_note(now, "Shipped the release").unwrap();
        store.save_standup_note(now + 1, "Wrote the notes").unwrap();

        let notes = store.standup_notes_for_week(now, StandupWeek::Current).unwrap();
        assert_eq!(note_texts(&store, now), ["Shipped the release", "Wrote the notes"]);
        assert_eq!(notes[0].id + 1, notes[1].id);
    }

    #[test]
    fn saving_rejects_empty_oversized_and_unsafe_notes() {
        let (_scratch, store) = scratch_store();
        let now = crate::now_ms();
        let long = "a".repeat(MAX_STANDUP_CHARS + 1);

        assert_eq!(store.save_standup_note(now, "   ").unwrap_err().to_string(), "Enter a transcript before saving.");
        assert_eq!(
            store.save_standup_note(now, &long).unwrap_err().to_string(),
            format!("This note is {} characters; keep it to 4000 or fewer.", MAX_STANDUP_CHARS + 1)
        );
        assert_eq!(store.save_standup_note(now, "Wrote it\x07").unwrap_err().to_string(), "This note contains control characters");
        assert_eq!(
            store.save_standup_note(now, "Key sk-abcdefghijklmnopqrstuvwxyz123456 leaked").unwrap_err().to_string(),
            "This note looks like an API key or token — remove the secret before saving."
        );
        assert!(note_texts(&store, now).is_empty());
    }

    #[test]
    fn saving_keeps_newlines_and_tabs() {
        let (_scratch, store) = scratch_store();
        let now = crate::now_ms();
        store.save_standup_note(now, "  Shipped it\n\tThen wrote notes  ").unwrap();
        assert_eq!(note_texts(&store, now), ["Shipped it\n\tThen wrote notes"]);
    }

    #[test]
    fn updating_rewrites_the_note_text() {
        let (_scratch, store) = scratch_store();
        let now = crate::now_ms();
        store.save_standup_note(now, "Shipped teh release").unwrap();
        let id = store.standup_notes_for_week(now, StandupWeek::Current).unwrap()[0].id;

        store.update_standup_note(id, "Shipped the release").unwrap();
        assert_eq!(note_texts(&store, now), ["Shipped the release"]);
    }

    #[test]
    fn updating_a_missing_note_is_not_found() {
        let (_scratch, store) = scratch_store();
        let now = crate::now_ms();
        store.save_standup_note(now, "Shipped the release").unwrap();
        let id = store.standup_notes_for_week(now, StandupWeek::Current).unwrap()[0].id;

        let error = store.update_standup_note(id + 1, "Shipped the release").unwrap_err();
        assert!(matches!(error, Error::NotFound(_)), "{error:?}");
        assert_eq!(store.update_standup_note(id + 1, "Shipped the release").unwrap_err().to_string(), "That update is no longer here.");
    }

    #[test]
    fn updating_validates_like_saving() {
        let (_scratch, store) = scratch_store();
        let now = crate::now_ms();
        store.save_standup_note(now, "Shipped the release").unwrap();
        let id = store.standup_notes_for_week(now, StandupWeek::Current).unwrap()[0].id;

        assert!(store.update_standup_note(id, "  ").is_err());
        assert_eq!(note_texts(&store, now), ["Shipped the release"]);
    }

    #[test]
    fn deleting_removes_the_note() {
        let (_scratch, store) = scratch_store();
        let now = crate::now_ms();
        store.save_standup_note(now, "Shipped the release").unwrap();
        store.save_standup_note(now + 1, "Wrote the notes").unwrap();
        let id = store.standup_notes_for_week(now, StandupWeek::Current).unwrap()[0].id;

        store.delete_standup_note(id).unwrap();
        assert_eq!(note_texts(&store, now), ["Wrote the notes"]);
        store.delete_standup_note(id).unwrap();
        assert_eq!(note_texts(&store, now), ["Wrote the notes"]);
    }
}
