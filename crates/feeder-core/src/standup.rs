use rusqlite::{Connection, params};

use crate::{Error, Result, Store, day_key, local_day_start, local_time};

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
        let transcript = transcript.trim();
        if transcript.is_empty() {
            return Err(Error::Invalid("Enter a transcript before saving.".into()));
        }
        self.connection()
            .execute("INSERT INTO standup_notes (captured_at, transcript) VALUES (?1, ?2)", params![captured_at, transcript])?;
        Ok(())
    }

    pub fn standup_notes_for_week(&self, now: i64, week: StandupWeek) -> Result<Vec<(i64, String)>> {
        let this_monday = day_key(now) - (i64::from(local_time(now).weekday) + 6) % 7;
        let monday = match week {
            StandupWeek::Current => this_monday,
            StandupWeek::Previous => this_monday - 7,
        };
        let mut query = self.connection().prepare(
            "SELECT captured_at, transcript FROM standup_notes
             WHERE captured_at >= ?1 AND captured_at < ?2 ORDER BY captured_at, id",
        )?;
        let notes = query.query_map(params![local_day_start(monday), local_day_start(monday + 7)], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(notes.collect::<rusqlite::Result<_>>()?)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum StandupWeek {
    #[default]
    Current,
    Previous,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::SetupScratch;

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

        assert_eq!(store.standup_notes_for_week(boundary, StandupWeek::Previous).unwrap(), [(sunday, "Finished the rollout".into())]);
        assert_eq!(store.standup_notes_for_week(boundary, StandupWeek::Current).unwrap(), [(boundary, "Started the follow-up".into())]);
    }
}
